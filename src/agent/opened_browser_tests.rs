//! Whether a browser that an agent opened on Windows is still there once the agent is ended.
//!
//! It opens the computer's real browser and ends it again, so it only runs on GitHub's machines
//! (or with `MOLLY_TEST_BROWSER` set), and only while that browser isn't open. Which browser it is
//! shows from who asks for the page. The stand-in agent is this program run again.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};

use super::conn::jobs::{self, Job};
use crate::dev_servers::windows::processes;

/// Set, to the folder it works in, where this program plays the agent.
const PART: &str = "MOLLY_TEST_BROWSER_AGENT";
const URL: &str = "MOLLY_TEST_BROWSER_URL";
/// The browser to name, where the default one opened nothing.
const NAMED: &str = "MOLLY_TEST_BROWSER_NAMED";
const BASH: &str = "MOLLY_TEST_BROWSER_BASH";

/// Says it in the log of a passing run too, which leaves out what tests print.
fn say(text: &str) {
    let _ = writeln!(std::io::stderr(), "\nBrowser: {text}");
}

/// The agent's part: not a test by itself.
#[test]
#[ignore = "started by the test below"]
fn an_agent_that_opens_a_page() {
    let Some(dir) = std::env::var_os(PART).map(PathBuf::from) else { return };
    let until = Instant::now() + Duration::from_secs(30);
    while !dir.join("go").exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut open = match std::env::var_os(BASH) {
        Some(bash) => {
            let mut open = crate::desktop::command(bash);
            open.args(["-c", &format!("start ${NAMED} \"${URL}\"")]);
            open
        }
        None => {
            let mut open = crate::desktop::command("cmd");
            open.args(["/d", "/c", "start"]).args(std::env::var_os(NAMED)).arg(std::env::var_os(URL).unwrap());
            open
        }
    };
    let null = std::process::Stdio::null;
    let opened = open.stdin(null()).stdout(null()).stderr(null()).status();
    std::fs::write(dir.join("opened.txt"), format!("{opened:?}")).unwrap();
    std::thread::sleep(Duration::from_secs(180));
}

/// The process at the `from` end of a connection to the port `to` on this computer.
fn owner(from: u16, to: u16) -> Option<u32> {
    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetExtendedTcpTable(table: *mut u32, size: *mut u32, sorted: i32, family: u32, class: i32, zero: u32)
        -> u32;
    }
    const IPV4: u32 = 2;
    const ALL_WITH_OWNERS: i32 = 5;
    let mut table = vec![0u32; 1 << 18];
    let mut size = (table.len() * 4) as u32;
    // SAFETY: `size` is the room in `table`, and both outlive the call.
    if unsafe { GetExtendedTcpTable(table.as_mut_ptr(), &mut size, 0, IPV4, ALL_WITH_OWNERS, 0) } != 0 {
        return None;
    }
    // A count, then rows of: state, address, port, other address, other port, process.
    let port = |value: u32| u16::from_be(value as u16);
    let mut rows = table[1..].as_chunks::<6>().0.iter().take(table[0] as usize);
    rows.find(|row| port(row[2]) == from && port(row[4]) == to).map(|row| row[5])
}

/// Who asked for the page: the process, and what it calls itself.
fn asked(listener: &TcpListener) -> Option<(u32, String, TcpStream)> {
    listener.set_nonblocking(true).unwrap();
    let until = Instant::now() + Duration::from_secs(45);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
        let Ok((mut stream, from)) = listener.accept() else { continue };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut request = [0; 4096];
        // A browser may connect ahead of time and ask nothing.
        let Ok(read @ 1..) = stream.read(&mut request) else { continue };
        let request = String::from_utf8_lossy(&request[..read]).into_owned();
        let name = request.lines().find_map(|line| line.strip_prefix("User-Agent: ")).unwrap_or("no name").to_owned();
        let Some(pid) = owner(from.port(), listener.local_addr().unwrap().port()) else {
            say(&format!("SKIPPED: {name} asked for the page, but Windows doesn't say which program that is"));
            return None;
        };
        return Some((pid, name, stream));
    }
    None
}

/// The processes with a window that can be seen.
fn with_windows() -> BTreeSet<u32> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(each: unsafe extern "system" fn(isize, isize) -> i32, out: isize) -> i32;
        fn IsWindowVisible(window: isize) -> i32;
        fn GetWindowThreadProcessId(window: isize, pid: *mut u32) -> u32;
    }
    unsafe extern "system" fn each(window: isize, out: isize) -> i32 {
        // SAFETY: `out` is the set below, which outlives the enumeration and is used by nothing else.
        unsafe {
            let mut pid = 0;
            if IsWindowVisible(window) != 0 && GetWindowThreadProcessId(window, &mut pid) != 0 {
                (*(out as *mut BTreeSet<u32>)).insert(pid);
            }
        }
        1
    }
    let mut out = BTreeSet::new();
    // SAFETY: the callback only runs during the call.
    unsafe { EnumWindows(each, &raw mut out as isize) };
    out
}

/// The processes of `program` that weren't there `before`.
fn new_ones(program: &str, before: &BTreeMap<u32, (u32, String)>) -> BTreeMap<u32, (u32, String)> {
    processes().into_iter().filter(|(pid, (_, name))| name == program && !before.contains_key(pid)).collect()
}

/// Ends the browser this test opened, and nothing that was there `before`.
fn close(program: &str, before: &BTreeMap<u32, (u32, String)>) {
    let until = Instant::now() + Duration::from_secs(15);
    let mut quiet = 0;
    while quiet < 4 && Instant::now() < until {
        let left = new_ones(program, before);
        quiet = if left.is_empty() { quiet + 1 } else { 0 };
        for pid in left.into_keys() {
            // SAFETY: the handle is checked and closed; the process is one this test had opened.
            unsafe {
                let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
                if !process.is_null() {
                    TerminateProcess(process, 1);
                    CloseHandle(process);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Opens the page from an agent's job, ends the agent, and tells whether the browser stayed.
/// `None` when that couldn't be seen.
fn stays(
    what: &str,
    named: Option<&str>,
    bash: Option<&PathBuf>,
    job_of: fn(&std::process::Child) -> Job,
) -> Option<bool> {
    let dir = std::env::temp_dir().join(format!("molly-browser-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir(&dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let before = processes();
    let mut agent = crate::desktop::command(std::env::current_exe().unwrap());
    agent
        .args(["--exact", "agent::opened_browser_tests::an_agent_that_opens_a_page", "--ignored"])
        .env(PART, &dir)
        .env(URL, format!("http://{}/", listener.local_addr().unwrap()))
        .stdout(std::process::Stdio::null());
    if let Some(bash) = bash {
        agent.env(BASH, bash);
    }
    if let Some(named) = named {
        agent.env(NAMED, named);
    }
    let mut agent = agent.spawn().unwrap();
    let job = job_of(&agent);
    std::fs::write(dir.join("go"), "").unwrap();

    let asked = asked(&listener);
    let end = |agent: &mut std::process::Child| {
        job.end();
        let _ = agent.kill();
        let _ = agent.wait();
    };
    let Some((pid, name, mut page)) = asked else {
        let new: BTreeSet<String> =
            processes().into_iter().filter(|(pid, _)| !before.contains_key(pid)).map(|(_, (_, name))| name).collect();
        let opened = std::fs::read_to_string(dir.join("opened.txt")).unwrap_or_else(|_| "never came back".into());
        say(&format!("{what}: SKIPPED, no page was opened. The command: {opened}. New programs since: {new:?}"));
        end(&mut agent);
        let _ = std::fs::remove_dir_all(&dir);
        return None;
    };
    let _ = page.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 17\r\nConnection: close\r\n\r\n<h1>A page.</h1>\n");
    drop(page);
    let program = processes().get(&pid).map(|(_, name)| name.clone()).unwrap_or_default();
    if program.is_empty() || before.values().any(|(_, name)| *name == program) {
        say(&format!("{what}: SKIPPED, {program:?} was open already. Nothing of it was ended"));
        end(&mut agent);
        let _ = std::fs::remove_dir_all(&dir);
        return None;
    }
    // Until it has its window and all its processes.
    std::thread::sleep(Duration::from_secs(8));
    let open = new_ones(&program, &before);
    let windows = with_windows();
    let is_main = |pid: &u32| open.get(pid).is_some_and(|(parent, _)| !open.contains_key(parent));
    let tell = |pid: &u32| {
        format!(
            "{pid} {}{}{}",
            if is_main(pid) { "main" } else { "child" },
            match job.holds(*pid) {
                Some(true) => ", in the agent's job",
                Some(false) => ", outside the job",
                None => ", job unknown",
            },
            if windows.contains(pid) { ", has a window" } else { "" },
        )
    };
    say(&format!("{what}: opened {program} ({name}). Before: {:?}", open.keys().map(tell).collect::<Vec<_>>()));

    end(&mut agent);
    std::thread::sleep(Duration::from_secs(5));

    let now = new_ones(&program, &before);
    let left: Vec<u32> = open.keys().copied().filter(|pid| now.contains_key(pid)).collect();
    let stayed = open.keys().any(is_main) && open.keys().filter(|pid| is_main(pid)).all(|pid| left.contains(pid));
    say(&format!(
        "{what}: after ending the agent the browser is {}. Left: {} of {}, {left:?}. Started since: {}",
        if stayed { "STILL THERE" } else { "GONE" },
        left.len(),
        open.len(),
        now.keys().filter(|pid| !open.contains_key(pid)).count(),
    ));
    close(&program, &before);
    let _ = std::fs::remove_dir_all(&dir);
    Some(stayed)
}

#[test]
fn a_browser_an_agent_opened_stays_when_the_agent_is_ended() {
    let asked_for = std::env::var_os("MOLLY_TEST_BROWSER").is_some();
    if !asked_for && std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true") {
        say("SKIPPED: it opens and ends the computer's own browser, so it only runs on GitHub's machines");
        return;
    }
    let programs = std::env::var_os("ProgramFiles").map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from);
    let bash = Some(programs.join(r"Git\bin\bash.exe")).filter(|bash| bash.is_file());
    let mut closed = Vec::new();
    for (job, job_of) in [("one job, as today", jobs::one as fn(&_) -> _), ("two jobs, as in 3ef868c", jobs::two)] {
        for (way, through) in [("cmd /c start", None), ("Git Bash", bash.as_ref())] {
            let what = format!("[{job}; {way}]");
            if way == "Git Bash" && through.is_none() {
                say(&format!("{what}: SKIPPED, Git Bash isn't here"));
                continue;
            }
            // Where Windows has no default browser yet, it asks which one to use and opens none.
            let stayed = stays(&what, None, through, job_of)
                .or_else(|| stays(&format!("{what} naming Edge"), Some("msedge"), through, job_of));
            if stayed == Some(false) {
                closed.push(what);
            }
        }
    }
    assert!(closed.is_empty(), "the browser closed with the agent: {closed:?}");
}
