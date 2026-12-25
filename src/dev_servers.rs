//! Web pages this computer serves on localhost, listed on the browser's start page so one press
//! opens them. `lsof` reads only this user's listening sockets (`netstat` on Windows); one HTTP
//! request to each confirms it serves a page and reads the page's title. System services, the
//! servers inside desktop apps, and Molly's own agent sessions stay out. Scans run off the UI
//! thread, every few seconds while the start page shows. Tests and headless runs never scan.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
#[cfg(any(not(windows), test))]
use std::path::Path;
use std::time::{Duration, Instant};

use crate::state::Molly;

const EVERY: Duration = Duration::from_secs(2);
/// How long what a socket answered is trusted before asking it again.
const PROBE_FOR: Duration = Duration::from_secs(30);
const CONNECT: Duration = Duration::from_millis(250);
const READ: Duration = Duration::from_millis(600);
/// A folder holding one of these is a project, named under the server's title.
#[cfg(any(not(windows), test))]
const MARKERS: &[&str] = &[
    "package.json",
    "Cargo.toml",
    "pyproject.toml",
    "requirements.txt",
    "manage.py",
    "go.mod",
    "Gemfile",
    "composer.json",
    "deno.json",
    "deno.jsonc",
    "index.html",
    "Trunk.toml",
    "mix.exs",
    "pom.xml",
    "build.gradle",
    ".git",
];
/// Words in a command line that name the tool serving the page.
#[cfg(any(not(windows), test))]
const TOOLS: &[(&str, &str)] = &[
    ("vite", "Vite"),
    ("next", "Next.js"),
    ("astro", "Astro"),
    ("nuxt", "Nuxt"),
    ("nuxi", "Nuxt"),
    ("remix", "Remix"),
    ("webpack", "webpack"),
    ("webpack-dev-server", "webpack"),
    ("parcel", "Parcel"),
    ("storybook", "Storybook"),
    ("svelte-kit", "SvelteKit"),
    ("react-scripts", "Create React App"),
    ("rails", "Rails"),
    ("manage.py", "Django"),
    ("flask", "Flask"),
    ("uvicorn", "Uvicorn"),
    ("http.server", "Python"),
    ("hugo", "Hugo"),
    ("jekyll", "Jekyll"),
    ("trunk", "Trunk"),
    ("wrangler", "Wrangler"),
    ("expo", "Expo"),
    ("eleventy", "Eleventy"),
    ("gatsby", "Gatsby"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct DevServer {
    pub port: u16,
    /// The page's own title, or the project folder's name.
    pub title: String,
    /// `localhost:5173 · Vite · site`, without what the title already says.
    pub detail: String,
}

impl DevServer {
    pub fn url(&self) -> String {
        format!("http://localhost:{}", self.port)
    }
}

#[derive(Default)]
pub struct DevServers {
    pub list: Vec<DevServer>,
    /// A scan has finished at least once, so an empty list means none are running.
    pub scanned: bool,
    running: bool,
    at: Option<Instant>,
    probes: Probes,
}

/// What each listening socket (process and port) answered, kept a while so a scan only waits
/// on new ones: a port that isn't a web page costs a timeout each time it's asked.
#[derive(Default)]
struct Probes(HashMap<(u32, u16), (Option<String>, Instant)>);

impl Probes {
    /// The page `port` serves (its title), from what it answered lately or by asking it now.
    /// `seen` collects the sockets still listening, so the closed ones are forgotten.
    fn page(&self, seen: &mut Probes, pid: u32, port: u16) -> Option<String> {
        let (page, at) = match self.0.get(&(pid, port)) {
            Some((page, at)) if at.elapsed() < PROBE_FOR => (page.clone(), *at),
            _ => (probe(port), Instant::now()),
        };
        seen.0.insert((pid, port), (page.clone(), at));
        page
    }
}

impl Molly {
    /// While the browser's start page shows, keeps its list of local servers fresh.
    pub fn sync_dev_servers(&mut self, tx: &mut rune::Tx) {
        if cfg!(test) || rune::is_headless() || !self.browser_shown() || self.browser.active.is_some() {
            return;
        }
        let d = &mut self.dev_servers;
        if d.running {
            return;
        }
        if let Some(left) = d.at.map(|at| EVERY.saturating_sub(at.elapsed())).filter(|l| !l.is_zero()) {
            tx.wake_after(left);
            return;
        }
        d.running = true;
        let probes = std::mem::take(&mut d.probes);
        let mut agents = self.agents.pids();
        self.spawn_job(move || {
            let mut seen = Probes::default();
            agents.extend(crate::agent::conn::probes());
            let list = scan(&agents, &probes, &mut seen);
            Box::new(move |s: &mut Molly| {
                s.dev_servers =
                    DevServers { list, scanned: true, running: false, at: Some(Instant::now()), probes: seen };
            })
        });
    }
}

#[cfg(windows)]
#[path = "dev_servers_windows.rs"]
pub(crate) mod windows;
#[cfg(windows)]
use windows::scan;

/// Whether `pid` is one of Molly's agents or something one started: those servers are Molly's.
/// A server started in Molly's own terminal tab is the person's.
fn agents_own(pid: u32, agents: &[u32], processes: &BTreeMap<u32, (u32, String)>) -> bool {
    agents.iter().any(|&a| pid == a || descends_from(pid, a, processes))
}

#[cfg(not(windows))]
fn scan(agents: &[u32], probes: &Probes, seen: &mut Probes) -> Vec<DevServer> {
    let Some(out) = run("lsof", &["-nP", "+c", "0", "-iTCP", "-sTCP:LISTEN", "-Fpcn"]) else { return Vec::new() };
    let mine = std::process::id();
    let listening: BTreeMap<u32, (String, Vec<u16>)> =
        listeners(&out).into_iter().filter(|(pid, _)| *pid != mine).collect();
    if listening.is_empty() {
        return Vec::new();
    }
    let processes = run("ps", &["-Ao", "pid=,ppid=,command="]).map(|o| processes(&o)).unwrap_or_default();
    let pids = listening.keys().map(u32::to_string).collect::<Vec<_>>().join(",");
    let cwds = run("lsof", &["-a", "-d", "cwd", "-Fpn", "-p", &pids]).map(|o| cwds(&o)).unwrap_or_default();
    let home = rune::dirs::home();
    let mut out: Vec<DevServer> = Vec::new();
    for (pid, (command, ports)) in listening {
        let line = processes.get(&pid).map_or(command.as_str(), |(_, l)| l.as_str());
        // Molly's own agents run their servers for Molly, not for the person.
        if built_in(line) || agents_own(pid, agents, &processes) {
            continue;
        }
        let folder = cwds
            .get(&pid)
            .filter(|cwd| project_folder(Path::new(cwd), home.as_deref()))
            .and_then(|cwd| Path::new(cwd).file_name())
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        let tool = tool(line).unwrap_or(command.trim_end_matches(".exe"));
        for port in ports {
            if out.iter().any(|s| s.port == port) {
                continue;
            }
            let Some(page) = probes.page(seen, pid, port) else { continue };
            out.push(server(port, page, tool, &folder));
        }
    }
    out.sort_by_key(|s| s.port);
    out
}

fn server(port: u16, page: String, tool: &str, folder: &str) -> DevServer {
    let title = [page.as_str(), folder, tool].into_iter().find(|t| !t.is_empty()).unwrap_or_default().to_owned();
    let mut parts = vec![format!("localhost:{port}")];
    for part in [tool, folder] {
        if !part.is_empty() && !title.eq_ignore_ascii_case(part) {
            parts.push(part.to_owned());
        }
    }
    DevServer { port, title, detail: parts.join(" · ") }
}

/// macOS's own services and the servers inside desktop apps (Discord, an editor's helper).
#[cfg(any(not(windows), test))]
fn built_in(line: &str) -> bool {
    if ["/System/", "/usr/libexec/", "/usr/sbin/", "/sbin/"].iter().any(|p| line.starts_with(p)) {
        return true;
    }
    // The executable is a bundle's when its `.app` comes before the first argument path. A
    // bundle inside a framework is a language runtime (Apple's Python), not a desktop app.
    let exe = &line[..[" /", " -"].iter().filter_map(|a| line.find(a)).min().unwrap_or(line.len())];
    exe.rfind(".app/Contents/").is_some_and(|app| !exe[..app].contains(".framework/"))
}

/// `netstat -ano` output: each process's loopback or wildcard TCP ports that listen. A listening
/// socket is the one with no remote end (`0.0.0.0:0`, `[::]:0`), which reads the same in every
/// language Windows speaks, unlike the state column.
#[cfg(any(windows, test))]
fn netstat_listeners(out: &str) -> BTreeMap<u32, Vec<u16>> {
    let mut map: BTreeMap<u32, Vec<u16>> = BTreeMap::new();
    for line in out.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let (Some(proto), Some(local), Some(remote), Some(pid)) =
            (words.first(), words.get(1), words.get(2), words.last())
        else {
            continue;
        };
        if !proto.eq_ignore_ascii_case("tcp") && !proto.eq_ignore_ascii_case("tcpv6")
            || !matches!(*remote, "0.0.0.0:0" | "[::]:0")
        {
            continue;
        }
        let Some((host, port)) = local.rsplit_once(':') else { continue };
        let local = matches!(host, "0.0.0.0" | "127.0.0.1" | "[::]" | "[::1]");
        if let (true, Ok(port), Ok(pid)) = (local, port.parse::<u16>(), pid.parse::<u32>()) {
            let ports = map.entry(pid).or_default();
            if !ports.contains(&port) {
                ports.push(port);
            }
        }
    }
    map
}

/// Whether a Windows program is a windowed (GUI) app rather than a console one, from its PE
/// header. Desktop apps (Discord, an editor) are windowed; dev servers run as console programs.
#[cfg(any(windows, test))]
fn windowed(exe: &[u8]) -> bool {
    let read = |at: usize, n: usize| exe.get(at..at + n);
    let Some(pe) = read(0x3C, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize) else { return false };
    if read(pe, 4) != Some(b"PE\0\0") {
        return false;
    }
    // The optional header follows the 4-byte signature and the 20-byte file header; its
    // subsystem field sits 68 bytes in, for 32- and 64-bit programs alike.
    read(pe + 24 + 68, 2).is_some_and(|b| u16::from_le_bytes([b[0], b[1]]) == 2)
}

fn descends_from(mut pid: u32, ancestor: u32, processes: &BTreeMap<u32, (u32, String)>) -> bool {
    for _ in 0..64 {
        match processes.get(&pid) {
            Some((parent, _)) if *parent == ancestor => return true,
            Some((parent, _)) if *parent > 1 => pid = *parent,
            _ => return false,
        }
    }
    false
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let out = crate::desktop::command(program).args(args).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `lsof -F pcn` output: each process's command and the loopback or wildcard ports it listens on.
#[cfg(any(not(windows), test))]
fn listeners(out: &str) -> BTreeMap<u32, (String, Vec<u16>)> {
    let mut map: BTreeMap<u32, (String, Vec<u16>)> = BTreeMap::new();
    let mut pid = None;
    for line in out.lines() {
        let (tag, value) = (line.get(..1).unwrap_or(""), line.get(1..).unwrap_or(""));
        match tag {
            "p" => pid = value.parse().ok(),
            "c" => {
                if let Some(p) = pid {
                    map.entry(p).or_default().0 = value.to_owned()
                }
            }
            "n" => {
                let Some(p) = pid else { continue };
                let Some((host, port)) = value.rsplit_once(':') else { continue };
                let local = matches!(host, "*" | "127.0.0.1" | "[::1]" | "localhost" | "[::]" | "0.0.0.0");
                if let (true, Ok(port)) = (local, port.parse::<u16>()) {
                    let ports = &mut map.entry(p).or_default().1;
                    if !ports.contains(&port) {
                        ports.push(port);
                    }
                }
            }
            _ => {}
        }
    }
    map.retain(|_, (_, ports)| !ports.is_empty());
    map
}

/// `lsof -d cwd -F pn` output: each process's working folder.
#[cfg(any(not(windows), test))]
fn cwds(out: &str) -> BTreeMap<u32, String> {
    let mut map = BTreeMap::new();
    let mut pid = None;
    for line in out.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.parse().ok();
        } else if let (Some(n), Some(p)) = (line.strip_prefix('n'), pid) {
            map.insert(p, n.to_owned());
        }
    }
    map
}

/// `ps -o pid=,ppid=,command=` output: each process's parent and full command line.
#[cfg(any(not(windows), test))]
fn processes(out: &str) -> BTreeMap<u32, (u32, String)> {
    let word = |l: &str| -> Option<(String, String)> {
        let l = l.trim_start();
        let end = l.find(char::is_whitespace).unwrap_or(l.len());
        Some((l[..end].to_owned(), l[end..].to_owned()))
    };
    out.lines()
        .filter_map(|l| {
            let (pid, rest) = word(l)?;
            let (ppid, command) = word(&rest)?;
            Some((pid.parse().ok()?, (ppid.parse().ok()?, command.trim().to_owned())))
        })
        .collect()
}

#[cfg(any(not(windows), test))]
fn project_folder(dir: &Path, home: Option<&Path>) -> bool {
    let system = ["/Applications", "/System", "/Library", "/usr", "/opt", "/private"];
    if dir == Path::new("/") || Some(dir) == home || system.iter().any(|s| dir.starts_with(s)) {
        return false;
    }
    if home.is_some_and(|h| dir.starts_with(h.join("Library")))
        || dir.ancestors().any(|a| a.extension().is_some_and(|e| e == "app"))
    {
        return false;
    }
    MARKERS.iter().any(|m| dir.join(m).exists())
}

/// The tool a command line runs (`node …/.bin/vite` is Vite), by whole words only.
#[cfg(any(not(windows), test))]
fn tool(line: &str) -> Option<&'static str> {
    line.split(|c: char| c.is_whitespace() || c == '/')
        .find_map(|word| TOOLS.iter().find(|(w, _)| *w == word).map(|(_, name)| *name))
}

/// Asks the server for its front page: `Some(title)` (empty without one) when it serves a page
/// (a success or redirect, or HTML even on an error). A redirect within the server is followed
/// once for its title.
fn probe(port: u16) -> Option<String> {
    let (status, html, body, location) = fetch(port, "/")?;
    if !(200..400).contains(&status) && !html {
        return None;
    }
    let page = title(&body);
    if page.is_empty()
        && let Some(next) = location.filter(|l| l.starts_with('/') && !l.starts_with("//"))
    {
        return Some(fetch(port, &next).map(|(_, _, body, _)| title(&body)).unwrap_or_default());
    }
    Some(page)
}

/// One `GET`: the status, whether it's HTML, the start of the body, and where a redirect points.
fn fetch(port: u16, path: &str) -> Option<(u16, bool, String, Option<String>)> {
    let mut stream = [SocketAddr::from(([127, 0, 0, 1], port)), SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], port))]
        .iter()
        .find_map(|addr| TcpStream::connect_timeout(addr, CONNECT).ok())?;
    stream.set_read_timeout(Some(READ)).ok()?;
    stream.set_write_timeout(Some(READ)).ok()?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\nAccept: text/html\r\nUser-Agent: Molly\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = Vec::new();
    let _ = stream.take(64 * 1024).read_to_end(&mut raw);
    response(&String::from_utf8_lossy(&raw))
}

fn response(text: &str) -> Option<(u16, bool, String, Option<String>)> {
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text, ""));
    let mut lines = head.lines();
    let status = lines.next()?.strip_prefix("HTTP/")?.split_whitespace().nth(1)?.parse().ok()?;
    let (mut html, mut location) = (false, None);
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        match name.trim().to_ascii_lowercase().as_str() {
            "content-type" => html = value.to_ascii_lowercase().contains("text/html"),
            "location" => location = Some(value.trim().to_owned()),
            _ => {}
        }
    }
    Some((status, html, body.to_owned(), location))
}

fn title(html: &str) -> String {
    // A comment can mention `<title>` before the real one (OpenCode's does).
    let mut text = html.to_owned();
    while let Some(open) = text.find("<!--") {
        let close = text[open..].find("-->").map_or(text.len(), |i| open + i + 3);
        text.replace_range(open..close, "");
    }
    let lower = text.to_ascii_lowercase();
    let Some(open) = lower.find("<title") else { return String::new() };
    let Some(start) = lower[open..].find('>').map(|i| open + i + 1) else { return String::new() };
    let Some(end) = lower[start..].find("</title").map(|i| start + i) else { return String::new() };
    let raw = text[start..end]
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_listening_ports_folders_and_command_lines() {
        let out = "p10\ncnode\nf20\nn127.0.0.1:5173\nf21\nn[::1]:5173\np11\ncControlCenter\nf3\nn*:7000\np12\ncpostgres\nf4\nn192.168.1.4:5432\n";
        let map = listeners(out);
        assert_eq!(map[&10], ("node".to_owned(), vec![5173]), "IPv4 and IPv6 are one server");
        assert_eq!(map[&11].1, [7000]);
        assert!(!map.contains_key(&12), "an address on the network isn't localhost");
        assert_eq!(cwds("p10\nfcwd\nn/Users/me/site\n")[&10], "/Users/me/site");
        let ps =
            processes("   10     1 node /Users/me/site/node_modules/.bin/vite --port 5173\n  522   10 opencode acp\n");
        assert_eq!(ps[&10], (1, "node /Users/me/site/node_modules/.bin/vite --port 5173".to_owned()));
        assert!(descends_from(522, 10, &ps) && !descends_from(10, 522, &ps));
    }

    #[test]
    fn only_molly_s_agents_servers_are_molly_s() {
        // Molly (1) runs an agent (10), whose node (11) serves a page (12); Molly's terminal
        // shell (20) runs a server the person started (21).
        let ps: BTreeMap<u32, (u32, String)> = [(10, 1), (11, 10), (12, 11), (20, 1), (21, 20)]
            .into_iter()
            .map(|(pid, parent)| (pid, (parent, String::new())))
            .collect();
        assert!(agents_own(10, &[10], &ps) && agents_own(12, &[10], &ps), "the agent and what it started");
        assert!(!agents_own(21, &[10], &ps), "a server typed into Molly's terminal is the person's");
        assert!(!agents_own(12, &[], &ps), "with no agents running, nothing is theirs");
    }

    #[test]
    fn windows_listening_ports_and_windowed_apps() {
        let out = "\r\nActive Connections\r\n\r\n  Proto  Local Address          Foreign Address        State           PID\r\n\
            \x20 TCP    0.0.0.0:8000           0.0.0.0:0              LISTENING       4321\r\n\
            \x20 TCP    [::]:8000              [::]:0                 LISTENING       4321\r\n\
            \x20 TCP    127.0.0.1:5173         0.0.0.0:0              ABHÖREN         77\r\n\
            \x20 TCP    127.0.0.1:5173         127.0.0.1:50012        ESTABLISHED     77\r\n\
            \x20 TCP    192.168.1.4:3389       0.0.0.0:0              LISTENING       900\r\n\
            \x20 UDP    0.0.0.0:5353           *:*                                    1200\r\n";
        let map = netstat_listeners(out);
        assert_eq!(map[&4321], [8000], "IPv4 and IPv6 are one server");
        assert_eq!(map[&77], [5173], "the state column may be in any language");
        assert!(!map.contains_key(&900) && !map.contains_key(&1200), "a network address or UDP isn't a local server");
        // A PE header: the offset at 0x3C, `PE\0\0`, then the subsystem 92 bytes on.
        let exe = |subsystem: u16| {
            let mut b = vec![0u8; 0x200];
            b[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
            b[0x80..0x84].copy_from_slice(b"PE\0\0");
            b[0x80 + 92..0x80 + 94].copy_from_slice(&subsystem.to_le_bytes());
            b
        };
        assert!(windowed(&exe(2)), "a windowed app");
        assert!(!windowed(&exe(3)), "a console program, like node or python");
        assert!(!windowed(b"#!/bin/sh\n"), "not a program at all");
    }

    #[test]
    fn system_services_and_app_internals_stay_out() {
        assert!(built_in("/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter"));
        assert!(built_in("/usr/libexec/rapportd"));
        assert!(built_in(
            "/Applications/Some Editor (Nightly).app/Contents/MacOS/Some Editor (Nightly) --require /Applications/x.js"
        ));
        assert!(!built_in("/opt/homebrew/bin/opencode serve --service"));
        assert!(
            !built_in(
                "/Applications/Xcode.app/Contents/Developer/Library/Frameworks/Python3.framework/Versions/3.9/Resources/Python.app/Contents/MacOS/Python -m http.server"
            ),
            "Python's runtime bundle"
        );
        assert!(
            !built_in("node /Users/me/app/node_modules/.bin/electron /Users/me/app/dist/Thing.app/Contents/x"),
            "an argument isn't the executable"
        );
    }

    #[test]
    fn only_pages_count_and_titles_skip_comments() {
        let page =
            response("HTTP/1.1 302 Found\r\nContent-Type: text/html\r\nLocation: /web/index.html\r\n\r\nRedirecting")
                .unwrap();
        assert_eq!((page.0, page.1, page.3.as_deref()), (302, true, Some("/web/index.html")));
        let api = response("HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\n\r\n{}").unwrap();
        assert!(!(200..400).contains(&api.0) && !api.1, "a JSON 404 is an API, not a page");
        assert!(response("SSH-2.0-OpenSSH").is_none());
        assert_eq!(title("<!-- the app's <Title> tags. --><title data-sm>OpenCode</title>"), "OpenCode");
    }

    #[test]
    fn names_the_tool_by_whole_words() {
        assert_eq!(tool("node /x/node_modules/.bin/vite --host"), Some("Vite"));
        assert_eq!(tool("node /x/node_modules/next/dist/bin/next dev"), Some("Next.js"));
        assert_eq!(tool("python3 manage.py runserver"), Some("Django"));
        assert_eq!(tool("node /Users/me/nextcloud-sync/server.js"), None, "not a word inside another");
    }

    #[test]
    fn only_project_folders_count() {
        let dir = std::env::temp_dir().join(format!("molly-dev-server-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let home = Path::new("/Users/someone");
        assert!(!project_folder(&dir, Some(home)), "no project file");
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        assert!(project_folder(&dir, Some(home)));
        assert!(!project_folder(Path::new("/"), Some(home)));
        assert!(!project_folder(home, Some(home)));
        assert!(!project_folder(Path::new("/Applications/Thing.app/Contents"), Some(home)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_live_server_is_found_with_its_title() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0; 512];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<html><head><TITLE> Molly &amp;\n Site </TITLE></head></html>");
            }
        });
        let page = probe(port).expect("answers HTTP");
        assert_eq!(page, "Molly & Site");
        let s = server(port, page, "Vite", "site");
        assert_eq!((s.title.as_str(), s.url()), ("Molly & Site", format!("http://localhost:{port}")));
        assert_eq!(s.detail, format!("localhost:{port} · Vite · site"));
        assert_eq!(
            server(port, String::new(), "node", "site").detail,
            format!("localhost:{port} · node"),
            "the folder titles it once"
        );
        let named = server(8080, String::new(), "model-proxy", "");
        assert_eq!(
            (named.title.as_str(), named.detail.as_str()),
            ("model-proxy", "localhost:8080"),
            "outside a project the program names it"
        );
    }

    #[test]
    fn the_start_page_lists_the_pages_made_in_the_chat() {
        use crate::thread::{FileDiff, Item, ToolState};
        let dir = std::env::temp_dir().join(format!("molly-chat-pages-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wrote = |name: &str, state| Item::Tool {
            id: name.into(),
            name: "Write".into(),
            summary: name.into(),
            state,
            output: String::new(),
            steps: Vec::new(),
            diffs: vec![FileDiff { path: name.into(), patch: "@@ -0,0 +1 @@\n+<h1>Tea</h1>\n".into() }],
        };
        let mut s = crate::tests::hermetic();
        let mut chat = crate::thread::Thread::new(1, "Tea".into(), None);
        chat.cwd = Some(dir.to_string_lossy().into_owned());
        chat.push(Item::User {
            text: "A page about tea".into(),
            attachments: Vec::new(),
            context: Vec::new(),
            checkpoint: None,
        });
        for (name, state) in [
            ("tea.html", ToolState::Done),
            ("notes.md", ToolState::Done),
            ("menu.html", ToolState::Done),
            ("tea.html", ToolState::Done),
            ("lost.html", ToolState::Failed),
        ] {
            chat.push(wrote(name, state));
        }
        s.threads.push(chat);
        s.active_thread = Some(1);
        s.rail.toggle();
        s.rail_tab = crate::state::RailTab::Browser;
        s.dev_servers.scanned = true;
        s.browser.host.set_mock_status(browser_pane::EngineStatus::Ready);
        assert_eq!(
            s.chat_pages(),
            ["tea.html", "menu.html"].map(|name| dir.join(name).to_string_lossy().into_owned()),
            "each once, the last one first"
        );
        std::fs::write(dir.join("menu.html"), "<h1>Menu</h1>").unwrap();
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(
            rt.find("chat-page-0").is_some() && rt.find("chat-page-2").is_none() && rt.find("browser-empty").is_none()
        );
        crate::tests::snap_window(&mut rt, "chat-pages");
        rt.click("chat-page-1");
        assert_eq!(
            rt.take_path_requests().into_iter().map(|r| r.path).collect::<Vec<_>>(),
            [dir.join("menu.html")],
            "with no browser set up that's in the computer's own"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_start_page_lists_running_servers_and_opens_one() {
        use rune::{Env, Runtime};
        for dark in [false, true] {
            let mut s = crate::tests::hermetic();
            s.rail.toggle();
            s.rail_tab = crate::state::RailTab::Browser;
            s.browser.host.set_mock_status(browser_pane::EngineStatus::Ready);
            let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(dark, 1.0));
            rt.frame(0.0);
            assert!(rt.find("browser-empty").is_none(), "nothing it might take back while it looks");
            rt.update(|s, _| s.dev_servers.scanned = true);
            rt.frame(0.0);
            let said =
                |rt: &Runtime<Molly>, words: &str| rt.elements().iter().any(|e| e.text.as_deref() == Some(words));
            assert!(
                rt.find("browser-empty").is_some() && !said(&rt, "Local servers"),
                "nobody without one has to know what a server is"
            );
            crate::tests::snap_window(&mut rt, &format!("dev-servers-none-{dark}"));
            rt.update(|s, _| {
                s.dev_servers.scanned = true;
                s.dev_servers.list = vec![
                    server(5173, "Molly site".into(), "Vite", "site"),
                    server(3000, String::new(), "Next.js", "dashboard"),
                ];
            });
            rt.frame(0.0);
            assert!(rt.find("dev-server-5173").is_some() && rt.find("dev-server-3000").is_some());
            assert!(rt.find("browser-detect-server").is_none(), "no search button");
            let [_, first_top, _, _] =
                rt.elements().into_iter().find(|e| e.key.as_deref() == Some("dev-server-5173")).unwrap().rect;
            let [_, address_top, _, address_h] =
                rt.elements().into_iter().find(|e| e.key.as_deref() == Some(crate::browser::ADDRESS_KEY)).unwrap().rect;
            assert!(rt.find("browser-empty").is_none() && said(&rt, "Local servers"));
            assert!(
                first_top - (address_top + address_h) < 80.0,
                "it sits under the address bar, not mid-pane: {first_top}"
            );
            crate::tests::snap_window(&mut rt, &format!("dev-servers-{dark}"));
            let (x, y) = rt.find("dev-server-5173").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
            assert!(
                rt.state.browser.address.text.starts_with("http://localhost:5173"),
                "{}",
                rt.state.browser.address.text
            );
            assert!(rt.state.browser.active.is_some(), "it opens in a tab");
        }
    }

    #[test]
    fn with_no_browser_engine_the_servers_open_in_the_default_browser() {
        use rune::{Env, Runtime};
        for dark in [false, true] {
            let mut s = crate::tests::hermetic();
            s.rail.toggle();
            s.rail_tab = crate::state::RailTab::Browser;
            s.browser.host.set_mock_status(browser_pane::EngineStatus::NotInstalled);
            s.dev_servers.scanned = true;
            s.dev_servers.list = vec![server(5173, "Molly site".into(), "Vite", "site")];
            let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(dark, 1.0));
            rt.frame(0.0);
            assert!(rt.find("browser-setup").is_none(), "the list shows instead of a dead end");
            assert!(
                rt.find("browser-no-engine").is_some() && rt.find("browser-retry").is_some(),
                "it says why, with a next step"
            );
            crate::tests::snap_window(&mut rt, &format!("dev-servers-no-engine-{dark}"));
            let (x, y) = rt.find("dev-server-5173").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
            assert_eq!(rt.take_url_requests(), ["http://localhost:5173"]);
            assert!(rt.state.browser.active.is_none(), "no tab opens without an engine");
            // An address typed in the bar is a request for that page: the setup line answers it.
            rt.update(|s, _| s.browser.address = rune::TextEdit::new("example.com"));
            rt.frame(0.0);
            assert!(rt.find("browser-setup").is_some() && rt.find("dev-servers").is_none());
        }
    }

    #[test]
    #[ignore = "reads this Mac's processes; run by hand"]
    fn finds_a_server_started_in_a_project_folder() {
        let dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("molly-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        std::fs::write(dir.join("index.html"), "<title>Scan check</title>").unwrap();
        let mut child = crate::desktop::command("python3")
            .args(["-m", "http.server", "47123", "--bind", "127.0.0.1"])
            .current_dir(&dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let found = scan(&[], &Probes::default(), &mut Probes::default());
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        let mine = found.iter().find(|s| s.port == 47123).unwrap_or_else(|| panic!("{found:?}"));
        assert_eq!(mine.title, "Scan check");
        assert!(mine.detail.contains("Python"), "{}", mine.detail);
        println!("found: {found:#?}");
    }
}
