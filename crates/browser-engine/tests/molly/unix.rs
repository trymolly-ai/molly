//! The channel on macOS and Linux, and which processes draw pages.

use std::io::{self, Write};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};

/// What the engine reads. It's closed once this is gone.
pub struct Channel(UnixStream);

impl Write for Channel {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

pub fn start(mut command: Command) -> (Child, UnixStream, Channel) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let engine = command.stdin(Stdio::from(OwnedFd::from(theirs))).spawn().unwrap();
    (engine, ours.try_clone().unwrap(), Channel(ours))
}

/// Every process with the one that started it and how it was started.
fn processes() -> Vec<(u32, u32, String)> {
    let all = Command::new("ps").args(["-axo", "pid=,ppid=,state=,command="]).output().unwrap();
    String::from_utf8_lossy(&all.stdout)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (pid, parent) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
            // One that ended is still listed until someone asks how.
            if words.next()?.starts_with('Z') {
                return None;
            }
            Some((pid, parent, words.collect::<Vec<_>>().join(" ")))
        })
        .collect()
}

/// The processes of the engine that draw pages. On Linux each is a copy of one that Chromium keeps
/// ready, whose name it still has. With the sandbox there's one more between. Those two have a single
/// thread, and without them no page ever gets a process again.
pub fn pages(engine: u32) -> Vec<u32> {
    let all = processes();
    let children = |of: u32| all.iter().filter(move |(_, parent, _)| *parent == of);
    if cfg!(target_os = "macos") {
        return children(engine)
            .filter(|(_, _, line)| line.contains("--type=renderer"))
            .map(|(pid, ..)| *pid)
            .collect();
    }
    let ready =
        children(engine).filter(|(_, _, line)| line.contains("--type=zygote") && !line.contains("--no-zygote-sandbox"));
    let mut look: Vec<u32> = ready.flat_map(|(pid, ..)| children(*pid)).map(|(pid, ..)| *pid).collect();
    let threads = |of: u32| std::fs::read_dir(format!("/proc/{of}/task")).map_or(0, Iterator::count);
    let mut found = Vec::new();
    while let Some(pid) = look.pop() {
        let more: Vec<u32> = children(pid).map(|(pid, ..)| *pid).collect();
        if more.is_empty() && threads(pid) > 1 {
            found.push(pid);
        }
        look.extend(more);
    }
    found
}

pub fn runs(process: u32) -> bool {
    processes().iter().any(|(pid, ..)| *pid == process)
}

/// Ends one of the engine's own processes without a word. It may just have ended by itself.
pub fn end(process: u32) {
    let _ = Command::new("kill").args(["-9", &process.to_string()]).stderr(Stdio::null()).status().unwrap();
}

/// What macOS writes about a program that broke down, which it does a little later: the reason and where each
/// thread was, the one that did it first.
#[cfg(target_os = "macos")]
pub fn crash(since: std::time::SystemTime) -> String {
    let folder = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let folder = folder.join("Library/Logs/DiagnosticReports");
    let ours = |file: std::fs::DirEntry| {
        let name = file.file_name().to_string_lossy().to_lowercase().replace(' ', "-");
        let new = file.metadata().ok()?.modified().ok()? >= since;
        (new && name.contains("molly-browser-engine") && !name.contains("helper")).then(|| file.path())
    };
    for _ in 0..20 {
        let found = std::fs::read_dir(&folder).into_iter().flatten().flatten().find_map(ours);
        if let Some(report) = found.and_then(|path| std::fs::read(path).ok()) {
            let report = String::from_utf8_lossy(&report);
            return in_short(&report).unwrap_or_else(|| report.chars().take(12_000).collect());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    "macOS wrote no report.".into()
}

/// The parts of such a report that say something. It has a line about the program, and then the rest.
#[cfg(target_os = "macos")]
fn in_short(report: &str) -> Option<String> {
    use serde_json::Value;
    let report: Value = serde_json::from_str(report.split_once('\n')?.1).ok()?;
    let images = report["usedImages"].as_array()?;
    let name = |image: &Value| image["name"].as_str().unwrap_or("?").to_string();
    let place = |frame: &Value| {
        let image = frame["imageIndex"].as_u64().and_then(|i| images.get(i as usize)).map(name).unwrap_or_default();
        format!("\n    {image} + {} {}", frame["imageOffset"], frame["symbol"].as_str().unwrap_or_default())
    };
    let mut threads: Vec<_> = report["threads"].as_array()?.iter().enumerate().collect();
    threads.sort_by_key(|(_, thread)| thread["triggered"] != true);
    let threads = threads.into_iter().map(|(n, thread)| {
        let named = [&thread["name"], &thread["queue"]].map(|name| name.as_str().unwrap_or_default());
        let frames: String = thread["frames"].as_array().into_iter().flatten().take(40).map(place).collect();
        format!("\n  thread {n} {}{frames}", named.join(" "))
    });
    let threads: String = threads.collect();
    let images: String =
        images.iter().map(|image| format!("\n  {} {} {}", name(image), image["base"], image["uuid"])).collect();
    let why = ["exception", "termination", "asi", "procLaunch", "captureTime"].map(|part| report[part].to_string());
    Some(format!("{}{threads}\nLoaded:{images}\n", why.join(" ")))
}

#[cfg(not(target_os = "macos"))]
pub fn crash(_: std::time::SystemTime) -> &'static str {
    ""
}
