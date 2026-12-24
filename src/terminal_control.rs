//! External control of Molly's terminal from the shell: `molly terminal list|new|send|read|close`
//! asks the running app over a local socket and prints what it answers. The socket lives in
//! Molly's data folder (0600), so only the person running Molly can use it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use serde_json::{Value, json};

use crate::state::Molly;

/// Where the app listens for the terminal CLI.
pub fn socket_path() -> Option<PathBuf> {
    rune::dirs::AppDirs::new(crate::store::APP_ID).map(|d| d.data().join("terminal.sock"))
}

/// One command from the CLI, waiting for the app's answer.
pub struct Ask {
    pub request: Value,
    reply: Sender<Value>,
}

impl Ask {
    /// Sends the answer back to the CLI.
    pub fn answer(self, answer: Value) {
        let _ = self.reply.send(answer);
    }
}

/// The app's end of the socket: terminal commands arrive here.
pub struct Control {
    asks: Receiver<Ask>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    path: PathBuf,
}

impl Control {
    /// Listens at `path`; `waker` wakes the UI when a command arrives.
    pub fn start(path: &Path, waker: Option<rune::Waker>) -> std::io::Result<Control> {
        let listener = crate::local_link::Listener::bind(path)?;
        let (tx, asks) = channel();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::Builder::new().name("molly-terminal-control".into()).spawn(move || {
            loop {
                if flag.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let Ok(mut conn) = listener.accept() else { continue };
                let (tx, waker) = (tx.clone(), waker.clone());
                std::thread::spawn(move || {
                    let Ok(line) = conn.read_line() else { return };
                    let Ok(request) = serde_json::from_str::<Value>(&line) else {
                        let _ = conn
                            .reply(&json!({ "ok": false, "error": "Molly couldn't read that command." }).to_string());
                        return;
                    };
                    let (ask, answers) = {
                        let (reply, answers) = channel();
                        (Ask { request, reply }, answers)
                    };
                    if tx.send(ask).is_err() {
                        return;
                    }
                    if let Some(wake) = &waker {
                        wake();
                    }
                    let answer = answers
                        .recv_timeout(std::time::Duration::from_secs(10))
                        .unwrap_or_else(|_| json!({ "ok": false, "error": "Molly didn't answer in time." }));
                    let _ = conn.reply(&answer.to_string());
                });
            }
        })?;
        Ok(Control { asks, stop, path: path.to_path_buf() })
    }

    /// The commands that arrived since the last poll.
    pub fn asks(&self) -> impl Iterator<Item = Ask> + '_ {
        self.asks.try_iter()
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        // Wakes the listener's accept so it sees the flag and ends.
        let _ = crate::local_link::connect(&self.path);
        let _ = std::fs::remove_file(&self.path);
    }
}

fn request(args: &[String]) -> Option<Value> {
    Some(match args.first().map(String::as_str) {
        Some("list") => json!({ "cmd": "list" }),
        Some("new") => json!({ "cmd": "new" }),
        Some("send") => json!({ "cmd": "send", "text": args[1..].join(" ") }),
        Some(cmd @ ("read" | "close")) => {
            let tab = args.get(1).map(|t| t.parse::<u64>()).transpose().ok()?;
            json!({ "cmd": cmd, "tab": tab })
        }
        _ => return None,
    })
}

/// The CLI side (`molly terminal ...`): sends one command and prints the answer.
/// 0 when Molly did it, 1 when it couldn't, 2 for a usage mistake.
pub fn cli(args: &[String]) -> i32 {
    let Some(request) = request(args) else {
        eprintln!("usage: molly terminal list|new|send <text>|read [tab]|close [tab]");
        return 2;
    };
    let Some(socket) = socket_path() else {
        eprintln!("Molly's data folder isn't known.");
        return 1;
    };
    match relay(&socket, &request) {
        Ok(reply) if reply["ok"].as_bool() == Some(true) => {
            print_answer(&reply);
            0
        }
        Ok(reply) => {
            eprintln!("{}", reply["error"].as_str().unwrap_or("Molly couldn't do that."));
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn print_answer(reply: &Value) {
    if let Some(text) = reply["text"].as_str() {
        print!("{text}");
        return;
    }
    if let Some(tabs) = reply["tabs"].as_array() {
        let active = reply["active"].as_u64();
        for tab in tabs {
            let id = tab["id"].as_u64().unwrap_or(0);
            println!("{}{id}  {}", if Some(id) == active { "*" } else { " " }, tab["label"].as_str().unwrap_or(""));
        }
        return;
    }
    if let Some(active) = reply["active"].as_u64() {
        println!("{active}");
    }
}

/// One request to the app over the socket, waiting for its answer.
fn relay(socket: &Path, request: &Value) -> Result<Value, String> {
    let mut conn = crate::local_link::connect(socket).map_err(|e| format!("Molly isn't running: {e}"))?;
    conn.reply(&request.to_string()).map_err(|e| e.to_string())?;
    let line = conn.read_line().map_err(|e| format!("Molly didn't answer: {e}"))?;
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

impl Molly {
    /// Runs the terminal commands a `molly terminal ...` CLI sent, and answers each.
    pub fn poll_terminal_control(&mut self) -> bool {
        if self.term_control.is_none()
            && !cfg!(test)
            && !rune::is_headless()
            && let Some(path) = socket_path()
        {
            let (_, waker) = self.jobs.sender();
            self.term_control = Control::start(&path, waker).ok();
        }
        let asks: Vec<Ask> = self.term_control.as_ref().map(|c| c.asks().collect()).unwrap_or_default();
        let mut changed = false;
        for ask in asks {
            changed = true;
            let answer = self.run_terminal(&ask.request);
            ask.answer(answer);
        }
        changed
    }

    /// One terminal command: list tabs, open one, send text, read the screen, close one.
    fn run_terminal(&mut self, request: &Value) -> Value {
        match request["cmd"].as_str().unwrap_or("") {
            "list" => json!({
                "ok": true,
                "tabs": self.terminal_labels().into_iter().map(|(id, label)| json!({ "id": id, "label": label })).collect::<Vec<_>>(),
                "active": self.visible_shell().map(|s| s.id),
            }),
            "new" => {
                let before = self.visible_shell().map(|s| s.id);
                self.new_terminal();
                match self.visible_shell().map(|s| s.id) {
                    Some(id) if Some(id) != before => json!({ "ok": true, "active": id }),
                    _ => {
                        json!({ "ok": false, "error": "Could not open a terminal. Check the tab limit and shell in Molly." })
                    }
                }
            }
            "send" => {
                let text = request["text"].as_str().unwrap_or_default();
                match self.visible_shell() {
                    Some(shell) if shell.exited => json!({ "ok": false, "error": "The shell has exited." }),
                    Some(shell) => {
                        shell.input(text.as_bytes().to_vec());
                        json!({ "ok": true })
                    }
                    None => json!({ "ok": false, "error": "No terminal is open." }),
                }
            }
            "read" => {
                let tab = request["tab"].as_u64();
                let shell = match tab {
                    Some(id) => self.shells.iter().find(|s| s.id == id),
                    None => self.visible_shell(),
                };
                match shell {
                    Some(shell) => json!({ "ok": true, "text": shell.text() }),
                    None => json!({ "ok": false, "error": "No terminal is open." }),
                }
            }
            "close" => {
                let id = request["tab"].as_u64().or_else(|| self.visible_shell().map(|s| s.id));
                match id.filter(|id| self.shells.iter().any(|s| s.id == *id)) {
                    Some(id) => {
                        self.close_terminal(id);
                        json!({ "ok": true })
                    }
                    None => json!({ "ok": false, "error": "No such terminal." }),
                }
            }
            other => json!({ "ok": false, "error": format!("Unknown terminal command {other}.") }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_terminal_tab_must_be_a_valid_id() {
        for cmd in ["read", "close"] {
            assert!(request(&[cmd.into(), "not-a-tab".into()]).is_none(), "{cmd} must reject a malformed tab");
            assert_eq!(request(&[cmd.into()]), Some(json!({ "cmd": cmd, "tab": null })));
            assert_eq!(request(&[cmd.into(), "42".into()]), Some(json!({ "cmd": cmd, "tab": 42 })));
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("molly-term-control-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_terminal_command_goes_over_the_socket_and_its_answer_comes_back() {
        let dir = scratch("bridge");
        let path = dir.join("terminal.sock");
        let control = Control::start(&path, None).expect("listening");
        let sock = path.clone();
        let cli = std::thread::spawn(move || relay(&sock, &json!({ "cmd": "list" })));
        let ask = loop {
            if let Some(ask) = control.asks().next() {
                break ask;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(ask.request, json!({ "cmd": "list" }));
        ask.answer(json!({ "ok": true, "active": 3, "tabs": [{ "id": 3, "label": "zsh" }] }));
        assert_eq!(
            cli.join().unwrap().unwrap(),
            json!({ "ok": true, "active": 3, "tabs": [{ "id": 3, "label": "zsh" }] })
        );
        drop(control);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_shutdown_removes_both_local_sockets() {
        let dir = scratch("shutdown");
        let terminal = dir.join("terminal.sock");
        let browser = dir.join("browser").join("agent.sock");
        let mut s = crate::tests::hermetic();
        s.term_control = Some(Control::start(&terminal, None).expect("terminal listening"));
        s.browser_agent.bridge =
            Some(crate::browser_agent::Bridge::start(&browser, None).expect("browser bridge listening"));

        s.shutdown();

        assert!(!terminal.exists(), "terminal socket survived shutdown");
        assert!(!browser.exists(), "browser agent socket survived shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_app_lists_reads_and_closes_its_terminals() {
        let mut s = crate::tests::hermetic();
        s.new_terminal();
        let list = s.run_terminal(&json!({ "cmd": "list" }));
        assert_eq!(list["ok"], true);
        let id = list["active"].as_u64().expect("a tab on screen");
        assert_eq!(list["tabs"].as_array().unwrap().len(), 1);
        let read = s.run_terminal(&json!({ "cmd": "read", "tab": id }));
        assert!(read["text"].as_str().unwrap().contains("molly"), "the screen's text comes back");
        assert_eq!(s.run_terminal(&json!({ "cmd": "send", "text": "echo hi\n" }))["ok"], true);
        assert_eq!(s.run_terminal(&json!({ "cmd": "close", "tab": id }))["ok"], true);
        assert!(s.visible_shell().is_none(), "the tab is gone");
        assert_eq!(s.run_terminal(&json!({ "cmd": "read" }))["ok"], false, "nothing open is an error");
        assert_eq!(s.run_terminal(&json!({ "cmd": "nope" }))["ok"], false);
        for _ in 0..crate::terminal::MAX_FOLDER_SHELLS {
            s.new_terminal();
        }
        assert_eq!(s.run_terminal(&json!({"cmd":"new"}))["ok"], false);
        s.shells.last_mut().unwrap().exited = true;
        assert_eq!(s.run_terminal(&json!({"cmd":"send", "text":"hello"}))["ok"], false);
    }
}
