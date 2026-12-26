//! The channel on Windows, and which processes draw pages.

use std::ffi::OsStr;
use std::fs::File;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Once, mpsc};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND};
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};
use windows::core::PCWSTR;

/// What the engine reads. It's closed once this is gone.
pub type Channel = File;

pub fn start(mut command: Command) -> (Child, File, Channel) {
    let_the_sandbox_read(Path::new(command.get_program()).parent().unwrap());
    let ((hears, to), (says, from)) = (pipe(PIPE_ACCESS_OUTBOUND), pipe(PIPE_ACCESS_INBOUND));
    let engine = command.env("MOLLY_BROWSER_CHANNEL", format!("{hears},{says}")).spawn().unwrap();
    let (done, opened) = mpsc::channel();
    std::thread::spawn(move || {
        for end in [&to, &from] {
            // SAFETY: the pipe is open. It answers an error when the engine was there first.
            let _ = unsafe { ConnectNamedPipe(HANDLE(end.as_raw_handle()), None) };
        }
        let _ = done.send((from, to));
    });
    let (from, to) = opened.recv_timeout(super::PATIENCE).expect("the engine to open its channel");
    (engine, from, to)
}

fn pipe(direction: FILE_FLAGS_AND_ATTRIBUTES) -> (String, File) {
    static LAST: AtomicU32 = AtomicU32::new(0);
    let name = format!(r"\\.\pipe\molly-pages-{}-{}", std::process::id(), LAST.fetch_add(1, Ordering::Relaxed));
    let wide: Vec<u16> = OsStr::new(&name).encode_wide().chain([0]).collect();
    // SAFETY: the name ends in a zero, and what's made is this file's alone.
    let end = unsafe {
        CreateNamedPipeW(PCWSTR(wide.as_ptr()), direction, PIPE_TYPE_BYTE | PIPE_WAIT, 1, 1 << 20, 1 << 20, 0, None)
    };
    assert!(!end.is_invalid(), "{}", std::io::Error::last_os_error());
    // SAFETY: as above.
    (name, unsafe { File::from_raw_handle(end.0) })
}

/// As Molly does before it starts the engine: Chromium's own sandboxes may read its files.
fn let_the_sandbox_read(folder: &Path) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let done = Command::new("icacls")
            .arg(folder)
            .args(["/grant", "*S-1-15-2-1:(OI)(CI)(RX)", "*S-1-15-2-2:(OI)(CI)(RX)", "/Q"])
            .output()
            .unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stdout));
    });
}

/// What PowerShell answers, a line each.
fn ask(what: &str) -> Vec<u32> {
    let answer = Command::new("powershell").args(["-NoProfile", "-Command", what]).output().unwrap();
    String::from_utf8_lossy(&answer.stdout).lines().filter_map(|line| line.trim().parse().ok()).collect()
}

/// The processes of the engine that draw pages.
pub fn pages(engine: u32) -> Vec<u32> {
    ask(&format!(
        "Get-CimInstance Win32_Process -Filter 'ParentProcessId={engine}' | Where-Object CommandLine -Like '*--type=renderer*' | ForEach-Object ProcessId"
    ))
}

pub fn runs(process: u32) -> bool {
    !ask(&format!("(Get-Process -Id {process} -ErrorAction SilentlyContinue).Id")).is_empty()
}

/// Ends one of the engine's own processes without a word. It may just have ended by itself.
pub fn end(process: u32) {
    let _ = Command::new("taskkill").args(["/F", "/PID", &process.to_string()]).output().unwrap();
}

/// Windows writes nothing of its own.
pub fn crash(_: std::time::SystemTime) -> &'static str {
    ""
}
