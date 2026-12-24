//! Agent control of Molly's browser. Molly runs a small MCP server (this same binary with
//! `--mcp-browser`) for each agent session; the server relays tool calls over a local socket to
//! the running app, which runs them as DevTools calls on the active tab. A chat allows it once,
//! in an approval card, and the Browser tab shows a bar while an agent has control, with
//! Take back control.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use serde_json::{Value, json};

use crate::browser_document::{self as document, Document};
use crate::state::Molly;
use crate::thread::{ApprovalOption, ApprovalState, Item, OptionKind};

/// Where the app listens for agents' browser tools, set for the MCP server it hands them.
pub const SOCKET_ENV: &str = "MOLLY_BROWSER_SOCKET";
/// The chat the agent runs, so a call can be shown in it and allowed once per chat.
pub const THREAD_ENV: &str = "MOLLY_BROWSER_THREAD";

/// What an agent hears when the chat refused Molly's tools.
const REFUSED: &str = "The user didn't allow Molly's tools in this chat.";

/// How long a tool call waits for the app (a person may be answering the consent card).
const ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(600);
/// An agent's control of the browser fades from the bar this long after its last call.
const CONTROL_FADES: u64 = 60;
/// The longest side, in pixels, and the most bytes of a picture handed to an agent. Models make
/// larger ones smaller themselves.
const PICTURE_SIDE: u32 = 1_400;
const PICTURE_BYTES: usize = 1_500_000;

/// The socket the app listens on (a run with its own data folder gets its own).
pub fn socket_path() -> Option<PathBuf> {
    rune::dirs::AppDirs::new(crate::store::APP_ID).map(|d| d.data().join("browser").join("agent.sock"))
}

/// The name Molly's tool server goes by in every agent.
pub const SERVER: &str = "molly";

/// One tool in MCP's shape.
pub(crate) fn tool(name: &str, description: &str, properties: Value, required: Value) -> Value {
    // Empty parts are left out: every agent pays for each byte of this list on every turn.
    let mut schema = json!({ "type": "object" });
    if properties.as_object().is_some_and(|p| !p.is_empty()) {
        schema["properties"] = properties;
    }
    if required.as_array().is_some_and(|r| !r.is_empty()) {
        schema["required"] = required;
    }
    json!({ "name": name, "description": description, "inputSchema": schema })
}

/// The tools an agent gets, in MCP's shape. Descriptions stay short: every agent reads them on
/// every turn.
pub fn tools() -> Value {
    let mut all = crate::workspace_agent::tools();
    all.extend([
        tool(
            "browser_navigate",
            "Open a page in the Browser tab and wait for it to load.",
            json!({ "url": { "type": "string", "description": "https://..." } }),
            json!(["url"])
        ),
        tool(
            "browser_snapshot",
            "Read the page: address, title and visible text (6000 characters by default).",
            json!({
                "selector": { "type": "string", "description": "Read only this element" },
                "max": { "type": "integer", "description": "Characters, up to 30000" }
            }),
            json!([])
        ),
        tool(
            "browser_elements",
            "The page's clickable and typeable elements, one line each with a CSS selector for browser_click and browser_type.",
            json!({}),
            json!([])
        ),
        tool(
            "browser_click",
            "Click the first element matching a CSS selector.",
            json!({ "selector": { "type": "string" } }),
            json!(["selector"])
        ),
        tool(
            "browser_type",
            "Put text into the input or textarea matching a CSS selector, as if typed.",
            json!({ "selector": { "type": "string" }, "text": { "type": "string" } }),
            json!(["selector", "text"])
        ),
        tool(
            "browser_eval",
            "Evaluate a JavaScript expression in the page and return its value as JSON, awaiting promises. Wrap statements as (() => { ... })().",
            json!({ "expression": { "type": "string" } }),
            json!(["expression"])
        ),
        tool("browser_screenshot", "A picture of the page, and the path of its PNG.", json!({}), json!([])),
        tool("browser_logs", "Console messages since the last read.", json!({}), json!([])),
        tool(
            "browser_network",
            "Requests the page made (fetch, XHR) and any resource that failed, since the last read.",
            json!({ "all": { "type": "boolean", "description": "Every resource: scripts, styles, images" } }),
            json!([])
        ),
        tool("list_agents", "Enabled coding agents with each model's id and reasoning levels. Read it before choosing a model or effort.", json!({}), json!([])),
        tool(
            "delegate_task",
            "Start a child chat and wait for its answer, or mode async and task_wait later. Wrong models or levels come back as errors that list the right ones.",
            json!({
                "mode": {"enum":["wait","async"]},
                "isolation": {"enum":["shared","worktree"],"description":"Shared folder, or a new checkout of this chat's committed HEAD. Worktree chats always need worktree. The answer says where its changes are; bringing them over is up to you."},
                "prompt": { "type": "string", "description": "The whole task" },
                "agent": { "type": "string", "description": "claude, codex, antigravity, opencode or copilot; default this agent" },
                "model": { "type": "string", "description": "An id from list_agents" },
                "effort": { "type": "string", "description": "A level that model takes" },
                "plan": { "type": "boolean", "description": "Plan mode: the child reads and answers without editing" },
                "files": { "type": "array", "items": { "type": "string" }, "description": "Paths for the child, such as pictures" }
            }),
            json!(["prompt"])
        ),
        tool("task_status", "A child task's status or saved result.", json!({"taskId":{"type":"integer"}}), json!(["taskId"])),
        tool("task_wait", "Wait for a child task's answer.", json!({"taskId":{"type":"integer"}}), json!(["taskId"])),
        tool("task_cancel", "Stop a child task.", json!({"taskId":{"type":"integer"}}), json!(["taskId"])),
    ]);
    Value::Array(all)
}

/// Runs the MCP server the agent starts: JSON-RPC over stdin/stdout, relayed to the app.
pub fn serve() -> i32 {
    let socket = std::env::var_os(SOCKET_ENV).map(PathBuf::from);
    let thread: usize = std::env::var(THREAD_ENV).ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    serve_on(std::io::stdin().lock(), std::io::stdout(), Server { socket, thread, beat: BEAT, patience: PATIENCE });
    0
}

/// How often an agent that listens for it hears that a call is still going. Many give up on a
/// call after a minute of silence.
const BEAT: std::time::Duration = std::time::Duration::from_secs(10);
/// How long an agent that doesn't listen waits for a child's answer before it's told to ask again.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(50);

#[derive(Clone)]
struct Server {
    socket: Option<PathBuf>,
    thread: usize,
    beat: std::time::Duration,
    patience: std::time::Duration,
}

/// Whether a call lasts as long as a child chat works. Those run beside each other and beside
/// everything else; the rest go one after another, in the order the agent sent them.
fn lasts(tool: &str) -> bool {
    matches!(tool, "delegate_task" | "task_wait")
}

fn serve_on(input: impl BufRead, out: impl Write + Send + 'static, server: Server) {
    let out = std::sync::Arc::new(std::sync::Mutex::new(out));
    let (queue, calls) = channel::<Value>();
    let in_turn = {
        let (out, server) = (out.clone(), server.clone());
        std::thread::spawn(move || calls.into_iter().for_each(|msg| server.respond(&msg, &out)))
    };
    for line in input.lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        if msg["method"] == "tools/call" && msg.get("id").is_some() {
            if lasts(msg["params"]["name"].as_str().unwrap_or("")) {
                let (out, server) = (out.clone(), server.clone());
                std::thread::spawn(move || server.respond(&msg, &out));
            } else if queue.send(msg).is_err() {
                break;
            }
            continue;
        }
        if answer(&msg).is_some_and(|reply| !say(&out, &reply)) {
            break;
        }
    }
    drop(queue);
    let _ = in_turn.join();
}

fn say(out: &std::sync::Mutex<impl Write>, line: &Value) -> bool {
    let Ok(mut out) = out.lock() else { return false };
    writeln!(out, "{line}").and_then(|()| out.flush()).is_ok()
}

impl Server {
    /// Runs one tool call and sends its result, saying meanwhile that it's still going.
    fn respond(&self, msg: &Value, out: &std::sync::Mutex<impl Write>) {
        let (id, params) = (&msg["id"], &msg["params"]);
        let mut name = params["name"].as_str().unwrap_or("").to_owned();
        let mut args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let token = &params["_meta"]["progressToken"];
        let done = |result: Value| {
            say(out, &json!({ "jsonrpc": "2.0", "id": id, "result": result }));
        };
        // Told the child's id first, it can come back for the answer.
        if token.is_null() && name == "delegate_task" && args["mode"] != "async" {
            args["mode"] = json!("async");
            match self.call(&name, &args) {
                Ok(started) => (name, args) = ("task_wait".into(), json!({ "taskId": started["taskId"] })),
                Err(why) => return done(tool_error(&why)),
            }
        }
        let (tx, answers) = channel();
        let (server, tool, asked) = (self.clone(), name.clone(), args.clone());
        std::thread::spawn(move || tx.send(server.call(&tool, &asked)));
        let since = std::time::Instant::now();
        let mut beats = 0;
        let result = loop {
            let wait =
                if token.is_null() && lasts(&name) { self.patience.saturating_sub(since.elapsed()) } else { self.beat };
            match answers.recv_timeout(wait) {
                Ok(result) => break result,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break Err("Molly couldn't do that.".into()),
                Err(_) if !token.is_null() => {
                    beats += 1;
                    let still = json!({ "progressToken": token, "progress": beats, "message": "Still working" });
                    if !say(out, &json!({ "jsonrpc": "2.0", "method": "notifications/progress", "params": still })) {
                        return;
                    }
                }
                Err(_) if lasts(&name) => {
                    break Ok(
                        json!({ "taskId": args["taskId"], "status": "running", "next": "Call task_wait with this taskId to go on waiting. Don't start the task again." }),
                    );
                }
                Err(_) => {}
            }
        };
        done(match result {
            Ok(result) => {
                let text = said(&result);
                let content: Vec<Value> =
                    std::iter::once(json!({ "type": "text", "text": text })).chain(picture(&result["image"])).collect();
                json!({ "content": content, "isError": false })
            }
            Err(why) => tool_error(&why),
        });
    }

    fn call(&self, tool: &str, args: &Value) -> Result<Value, String> {
        let socket = self.socket.as_deref().ok_or("Molly's browser isn't connected (no socket was given).")?;
        relay(socket, self.thread, tool, args)
    }
}

/// The reply to a JSON-RPC message that isn't a tool call, if it gets one (notifications don't).
fn answer(msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let result = match msg["method"].as_str()? {
        "initialize" => json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") },
            "instructions": crate::workspace_agent::INSTRUCTIONS,
        }),
        "tools/list" => json!({ "tools": tools() }),
        "ping" => json!({}),
        _ => {
            return Some(
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Method not found" } }),
            );
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// An answer of the app's as the agent reads it: its text, then anything else it holds.
fn said(result: &Value) -> String {
    let Some(text) = result.get("text").and_then(Value::as_str) else { return result.to_string() };
    let more: serde_json::Map<String, Value> = result
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| !matches!(key.as_str(), "text" | "image"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if more.is_empty() { text.to_owned() } else { format!("{text}\n\n{}", Value::Object(more)) }
}

/// The picture an answer of the app's names, as the agent sees it.
fn picture(image: &Value) -> Option<Value> {
    let (png, _) = fitted(std::fs::read(image["path"].as_str()?).ok()?)?;
    let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, png);
    Some(json!({ "type": "image", "data": data, "mimeType": image["mime"] }))
}

/// `png` made small enough for an agent, and its size in pixels.
pub(crate) fn fitted(png: Vec<u8>) -> Option<(Vec<u8>, [u32; 2])> {
    let (w, h) =
        image::ImageReader::new(std::io::Cursor::new(&png)).with_guessed_format().ok()?.into_dimensions().ok()?;
    if w.max(h) <= PICTURE_SIDE && png.len() <= PICTURE_BYTES {
        return Some((png, [w, h]));
    }
    let whole = image::load_from_memory(&png).ok()?;
    let mut side = w.max(h).min(PICTURE_SIDE);
    loop {
        let small = whole.resize(side, side, image::imageops::FilterType::Lanczos3);
        let mut out = std::io::Cursor::new(Vec::new());
        small.write_to(&mut out, image::ImageFormat::Png).ok()?;
        if out.get_ref().len() <= PICTURE_BYTES {
            return Some((out.into_inner(), [small.width(), small.height()]));
        }
        side = side * 4 / 5;
    }
}

fn tool_error(why: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": why }], "isError": true })
}

/// One request to the app over the socket, waiting for its answer.
fn relay(socket: &Path, thread: usize, tool: &str, args: &Value) -> Result<Value, String> {
    let mut conn = crate::local_link::connect(socket).map_err(|e| format!("Molly isn't running: {e}"))?;
    let request = json!({ "thread": thread, "tool": tool, "args": args });
    conn.reply(&request.to_string()).map_err(|e| e.to_string())?;
    let line = conn.read_line().map_err(|e| format!("Molly didn't answer: {e}"))?;
    let reply: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if reply["ok"].as_bool() == Some(true) {
        Ok(reply["result"].clone())
    } else {
        Err(reply["error"].as_str().unwrap_or("Molly couldn't do that.").to_owned())
    }
}

/// One tool call an agent made, waiting for the app's answer.
#[derive(Clone)]
pub struct Call {
    pub thread: usize,
    pub tool: String,
    pub args: Value,
    reply: Sender<Result<Value, String>>,
    /// The person has been asked, and their yes still does it after the agent stopped waiting.
    asked: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Call {
    /// A call and the end that waits for its answer (the bridge uses it; tests too).
    pub fn new(thread: usize, tool: &str, args: Value) -> (Call, Receiver<Result<Value, String>>) {
        let (reply, answers) = channel();
        (Call { thread, tool: tool.to_owned(), args, reply, asked: Default::default() }, answers)
    }

    /// Sends the answer back to the agent.
    pub fn answer(self, result: Result<Value, String>) {
        self.heard(result);
    }

    /// Sends the answer back to the agent. `false`: it had stopped waiting for one.
    pub fn heard(self, result: Result<Value, String>) -> bool {
        self.reply.send(result).is_ok()
    }

    /// The call now waits for the person.
    pub fn asks(&self) {
        self.asked.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(test)]
    pub fn is_asked(&self) -> bool {
        self.asked.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// What an agent hears that has waited long enough.
    fn unanswered(asked: &std::sync::atomic::AtomicBool) -> &'static str {
        if asked.load(std::sync::atomic::Ordering::Relaxed) {
            "The user hasn't answered yet. The question is still in the chat, and if they say yes later it's done then. Don't send this again: go on with something else, or stop here."
        } else {
            "Molly didn't answer in time."
        }
    }
}

/// The app's end of the socket: agents' calls arrive here.
pub struct Bridge {
    calls: Receiver<Call>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    path: PathBuf,
}

impl Bridge {
    /// Listens at `path`; `waker` wakes the UI when a call arrives.
    pub fn start(path: &Path, waker: Option<rune::Waker>) -> std::io::Result<Bridge> {
        let listener = crate::local_link::Listener::bind(path)?;
        let (tx, calls) = channel();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::Builder::new().name("molly-browser-bridge".into()).spawn(move || {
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
                            .reply(&json!({ "ok": false, "error": "Molly couldn't read that request." }).to_string());
                        return;
                    };
                    let thread = request["thread"].as_u64().unwrap_or(0) as usize;
                    let tool = request["tool"].as_str().unwrap_or_default();
                    let (call, answers) = Call::new(thread, tool, request["args"].clone());
                    let asked = call.asked.clone();
                    if tx.send(call).is_err() {
                        return;
                    }
                    if let Some(wake) = &waker {
                        wake();
                    }
                    // A child's answer comes when it comes.
                    let answer = if lasts(tool) { answers.recv().ok() } else { answers.recv_timeout(ANSWER_WAIT).ok() };
                    let reply = match answer {
                        Some(Ok(result)) => json!({ "ok": true, "result": result }),
                        Some(Err(why)) => json!({ "ok": false, "error": why }),
                        None => json!({ "ok": false, "error": Call::unanswered(&asked) }),
                    };
                    let _ = conn.reply(&reply.to_string());
                });
            }
        })?;
        Ok(Bridge { calls, stop, path: path.to_path_buf() })
    }

    /// The calls that arrived since the last poll.
    pub fn calls(&self) -> impl Iterator<Item = Call> + '_ {
        self.calls.try_iter()
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        // Wakes the listener's accept so it sees the flag and ends.
        let _ = crate::local_link::connect(&self.path);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// What is running in the browser right now, for the take-back bar.
pub struct Controlling {
    pub thread: usize,
    pub since: std::time::Instant,
}

/// The app's side of agent browser control: the bridge, the chat consents, the calls waiting
/// or running, and the one DevTools request in flight.
#[derive(Default)]
pub struct AgentBrowser {
    pub bridge: Option<Bridge>,
    /// Whether each chat allowed it (`true`) or refused it (`false`); absent is unasked.
    pub allowed: std::collections::HashMap<usize, bool>,
    /// Chats allowed only because they never ask, for as long as they don't.
    lent: std::collections::HashSet<usize>,
    #[cfg(test)]
    arrived: Vec<Call>,
    /// Chats someone asked for work on their own board, such as a design: that's a yes to it.
    pub asked_of_board: std::collections::HashSet<usize>,
    pending: std::collections::VecDeque<Call>,
    /// Workspace calls (`workspace_agent.rs`) waiting on the chat's consent.
    waiting: Vec<Call>,
    /// `terminal_send` calls waiting on their own card.
    pub sends: Vec<crate::workspace_agent::PendingSend>,
    pub send_seq: u64,
    running: Option<Running>,
    pub(crate) looks: crate::board::look::Looks,
    /// The chat an agent is driving the browser for, until it's taken back or fades.
    pub controlling: Option<Controlling>,
}

/// A call stays bound to the tab where it started.
struct Running {
    call: Call,
    tab: u64,
    phase: Phase,
}

enum Phase {
    Opening {
        doc: Document,
        expression: String,
        doing: Doing,
    },
    /// Waiting on one DevTools request.
    Request {
        req: u64,
        doing: Doing,
    },
    /// The page is loading; wait until it stops (or ten seconds pass).
    Loading {
        url: String,
        since: std::time::Instant,
    },
}

impl Phase {
    fn discard(&self, devtools: &mut impl Devtools) {
        match self {
            Self::Opening { doc, .. } => devtools.discard(doc.req),
            Self::Request { req, .. } => devtools.discard(*req),
            Self::Loading { .. } => {}
        }
    }
}

#[derive(Clone, Debug)]
enum Doing {
    Navigate,
    Snapshot,
    Click(String),
    Type(String),
    Screenshot,
    Logs,
    Elements,
    Eval,
    Network,
}

/// Characters a snapshot returns unless asked for more, and the most it will.
const SNAPSHOT_DEFAULT: usize = 6_000;
const SNAPSHOT_MAX: usize = 30_000;
/// The most characters `browser_eval` returns.
const EVAL_MAX: usize = 4_000;

/// The JS that reads the page, or one element of it, in one call.
fn snapshot_js(selector: &str, max: usize) -> String {
    format!(
        r#"function() {{
  var root = {sel} ? document.querySelector({sel}) : document.body;
  if (!root) return {{ missing: true }};
  var text = (root.innerText || '').replace(/\n{{3,}}/g, '\n\n');
  return {{ url: location.href, title: document.title, text: text.slice(0, {max}), total: text.length }};
}}"#,
        sel = quote(selector),
    )
}

/// The page's interactive elements, one short line each with a selector that finds only it.
const ELEMENTS_JS: &str = r#"function() {
  var query = 'a[href],button,input:not([type=hidden]),select,textarea,summary,[role=button],[role=link],[role=tab],[role=menuitem],[role=checkbox],[role=switch],[role=option],[contenteditable=true],[onclick]';
  function unique(sel) { try { return document.querySelectorAll(sel).length === 1; } catch (_) { return false; } }
  function css(el) {
    if (el.id && unique('#' + CSS.escape(el.id))) return '#' + CSS.escape(el.id);
    var parts = [], n = el;
    while (n && n.nodeType === 1 && parts.length < 5) {
      var part = n.tagName.toLowerCase();
      if (n.id) { parts.unshift('#' + CSS.escape(n.id)); break; }
      var p = n.parentElement;
      if (p) {
        var same = Array.prototype.filter.call(p.children, function(c) { return c.tagName === n.tagName; });
        if (same.length > 1) part += ':nth-of-type(' + (same.indexOf(n) + 1) + ')';
      }
      parts.unshift(part);
      if (unique(parts.join('>'))) break;
      n = p;
    }
    return parts.join('>');
  }
  var lines = [], total = 0;
  Array.prototype.forEach.call(document.querySelectorAll(query), function(el) {
    var r = el.getBoundingClientRect(), cs = getComputedStyle(el);
    if (r.width < 2 || r.height < 2 || cs.visibility === 'hidden' || cs.display === 'none' || el.disabled) return;
    total++;
    if (lines.length >= 60) return;
    var tag = el.tagName.toLowerCase();
    var role = el.getAttribute('role') || (tag === 'input' ? (el.type || 'text') : tag);
    var name = el.getAttribute('aria-label') || (el.innerText || '').trim() || el.value || el.placeholder || el.title || el.alt || '';
    name = name.replace(/\s+/g, ' ').slice(0, 50);
    lines.push(role + ' "' + name + '" ' + css(el));
  });
  return { lines: lines, total: total };
}"#;

/// The requests the page made since the last read: fetch, XHR and beacons, and any resource that
/// failed. With `all`, every resource.
fn network_js(all: bool) -> String {
    format!(
        r#"function() {{
  var seen = window.__mollyNetSeen || 0, newest = seen, lines = [];
  performance.getEntriesByType('resource').forEach(function(e) {{
    if (e.startTime <= seen) return;
    newest = Math.max(newest, e.startTime);
    var failed = e.responseStatus === 0 || e.responseStatus >= 400;
    var api = e.initiatorType === 'fetch' || e.initiatorType === 'xmlhttprequest' || e.initiatorType === 'beacon';
    if (!({all} || api || failed) || e.name.indexOf('data:') === 0) return;
    lines.push((e.responseStatus || 'failed') + ' ' + Math.round(e.duration) + 'ms ' + e.initiatorType + ' ' + e.name.slice(0, 160));
  }});
  window.__mollyNetSeen = newest;
  return lines.slice(-60);
}}"#
    )
}

/// Installs (once) a console buffer and returns what was logged since the last read.
const LOGS_JS: &str = r#"function() {
  if (!window.__mollyLogs) {
    window.__mollyLogs = [];
    ['log', 'info', 'warn', 'error'].forEach(function(kind) {
      var original = console[kind];
      console[kind] = function() {
        try {
          var parts = Array.prototype.map.call(arguments, function(a) {
            try { return typeof a === 'string' ? a : JSON.stringify(a); } catch (_) { return String(a); }
          });
          window.__mollyLogs.push(kind + ': ' + parts.join(' '));
          if (window.__mollyLogs.length > 200) window.__mollyLogs.shift();
        } catch (_) {}
        return original.apply(console, arguments);
      };
    });
  }
  var logs = window.__mollyLogs;
  window.__mollyLogs = [];
  return logs;
}"#;

fn click_js(selector: &str) -> String {
    format!(
        r#"function() {{
  var el = document.querySelector({sel});
  if (!el) return {{ clicked: false }};
  el.scrollIntoView({{ block: 'center' }});
  el.click();
  return {{ clicked: true, tag: el.tagName.toLowerCase(), text: (el.innerText || el.textContent || '').trim().slice(0, 160) }};
}}"#,
        sel = serde_json::to_string(selector).unwrap_or_else(|_| "\"\"".into())
    )
}

fn type_js(selector: &str, text: &str) -> String {
    format!(
        r#"function() {{
  var el = document.querySelector({sel});
  if (!el) return {{ typed: false }};
  el.focus();
  var proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  var setter = Object.getOwnPropertyDescriptor(proto, 'value') && Object.getOwnPropertyDescriptor(proto, 'value').set;
  if (setter) setter.call(el, {text}); else el.value = {text};
  el.dispatchEvent(new Event('input', {{ bubbles: true }}));
  el.dispatchEvent(new Event('change', {{ bubbles: true }}));
  return {{ typed: true }};
}}"#,
        sel = serde_json::to_string(selector).unwrap_or_else(|_| "\"\"".into()),
        text = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
    )
}

/// The `value` of a page function reply, when it returned one.
fn evaluated(reply: Result<Value, Value>) -> Result<Value, String> {
    let v = reply.map_err(|e| e["message"].as_str().unwrap_or("The page refused that.").to_owned())?;
    match v.get("result").and_then(|r| r.get("value")) {
        Some(value) => Ok(value.clone()),
        None => match v.get("exceptionDetails") {
            Some(e) => Err(e["text"].as_str().unwrap_or("The page raised an error.").to_owned()),
            None => Ok(Value::Null),
        },
    }
}

fn quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// The active page as the bridge sees it.
#[derive(Clone, Debug)]
pub struct Page {
    pub tab: u64,
    pub loading: bool,
    pub url: String,
}

/// The browser as the agent bridge sees it: DevTools calls in, their answers out.
pub trait Devtools {
    fn discard(&mut self, req: u64);
    fn send(&mut self, tab: u64, method: &str, params: Value) -> Result<u64, String>;
    fn take(&mut self, req: u64) -> Option<Result<Value, Value>>;
}

impl Devtools for browser_pane::BrowserHost {
    fn discard(&mut self, req: u64) {
        self.cancel_cdp(req);
    }

    fn send(&mut self, tab: u64, method: &str, params: Value) -> Result<u64, String> {
        self.send_typed_cdp(tab, method, params, None)
    }

    fn take(&mut self, req: u64) -> Option<Result<Value, Value>> {
        self.take_cdp_response(req)
    }
}

impl AgentBrowser {
    /// Takes the next calls in, decides consent, and moves the running one along. `page` is the
    /// active tab and whether it's loading. Returns whether anything changed.
    pub fn poll(
        &mut self,
        page: Option<Page>,
        devtools: &mut impl Devtools,
        threads: &mut [crate::thread::Thread],
        free: &[usize],
    ) -> (bool, Vec<Call>) {
        #[allow(unused_mut)]
        let mut calls: Vec<Call> = self.bridge.as_ref().map(|b| b.calls().collect()).unwrap_or_default();
        #[cfg(test)]
        calls.append(&mut self.arrived);
        let mut changed = false;
        let mut delegated = Vec::new();
        for id in self.lent.extract_if(|id| !free.contains(id)).collect::<Vec<_>>() {
            self.allowed.remove(&id);
            if self.waiting.iter().chain(&self.pending).any(|call| call.thread == id) {
                ask_once(threads, id);
            }
            changed = true;
        }
        for call in calls {
            changed = true;
            if free.contains(&call.thread) && !self.allowed.contains_key(&call.thread) {
                self.allowed.insert(call.thread, true);
                self.lent.insert(call.thread);
            }
            // Starting other chats is Molly's to allow, like everything else here.
            if crate::workspace_agent::is_workspace(&call.tool)
                || matches!(
                    call.tool.as_str(),
                    "list_agents" | "delegate_task" | "task_status" | "task_wait" | "task_cancel"
                )
            {
                self.take_workspace(call, threads);
            } else {
                self.take_call(call, threads);
            }
        }
        // Workspace calls run once their chat has allowed Molly's tools.
        for call in std::mem::take(&mut self.waiting) {
            let allowed = if self.asked_for(&call) { Some(true) } else { self.allowed.get(&call.thread).copied() };
            match allowed {
                Some(true) => {
                    changed = true;
                    delegated.push(call);
                }
                Some(false) => call.answer(Err(REFUSED.into())),
                None => self.waiting.push(call),
            }
        }
        changed |= self.step(page, devtools);
        if self.controlling.as_ref().is_some_and(|c| c.since.elapsed().as_secs() >= CONTROL_FADES) {
            self.controlling = None;
            changed = true;
        }
        (changed, delegated)
    }

    /// A chat a chat started shares the answer its parent gave.
    pub(crate) fn inherit(&mut self, parent: usize, child: usize) {
        if self.allowed.get(&parent).copied() == Some(true) && !self.lent.contains(&parent) {
            self.allowed.insert(child, true);
        }
    }

    /// Whether someone already asked this chat for what the call does.
    fn asked_for(&self, call: &Call) -> bool {
        self.asked_of_board.contains(&call.thread) && crate::board::agent::own_board(&call.tool, &call.args)
    }

    /// A workspace call waits for the chat's consent like a browser call; the one card covers both.
    pub(crate) fn take_workspace(&mut self, call: Call, threads: &mut [crate::thread::Thread]) {
        if !threads.iter().any(|t| t.id == call.thread) {
            return call.answer(Err("That chat is gone.".into()));
        }
        if !self.allowed.contains_key(&call.thread) && !self.asked_for(&call) {
            ask_once(threads, call.thread);
        }
        self.waiting.push(call);
    }

    /// Takes one call in: runs it if the chat allowed it, refuses it if the chat took the
    /// browser back, and asks the chat once otherwise.
    pub fn take_call(&mut self, call: Call, threads: &mut [crate::thread::Thread]) {
        match self.allowed.get(&call.thread).copied() {
            Some(true) => self.pending.push_back(call),
            Some(false) => call.answer(Err(REFUSED.into())),
            None => {
                if !threads.iter().any(|t| t.id == call.thread) {
                    call.answer(Err("That chat is gone.".into()));
                    return;
                }
                ask_once(threads, call.thread);
                self.pending.push_back(call);
            }
        }
    }

    fn stop_calls(&mut self, thread: usize, reason: &str, devtools: &mut impl Devtools) {
        self.waiting.retain(|call| {
            if call.thread != thread {
                return true;
            }
            call.clone().answer(Err(reason.into()));
            false
        });
        self.pending.retain(|call| {
            if call.thread != thread {
                return true;
            }
            call.clone().answer(Err(reason.into()));
            false
        });
        if self.running.as_ref().is_some_and(|run| run.call.thread == thread) {
            let run = self.running.take().unwrap();
            run.phase.discard(devtools);
            run.call.answer(Err(reason.into()));
        }
    }

    /// Runs one call at a time against the browser.
    fn step(&mut self, page: Option<Page>, devtools: &mut impl Devtools) -> bool {
        let mut changed = false;
        if let Some(mut run) = self.running.take() {
            match self.advance(&mut run, page.clone(), devtools) {
                Some(()) => changed = true,
                None => {
                    self.running = Some(run);
                    return changed;
                }
            }
        }
        while self.running.is_none() {
            let Some(index) = self.pending.iter().position(|c| self.allowed.get(&c.thread) == Some(&true)) else {
                break;
            };
            let call = self.pending.remove(index).unwrap();
            changed = true;
            match page.as_ref().map(|p| p.tab) {
                Some(tab) => {
                    self.controlling = Some(Controlling { thread: call.thread, since: std::time::Instant::now() });
                    match Self::start(&call, tab, devtools) {
                        Ok(phase) => self.running = Some(Running { call, tab, phase }),
                        Err(e) => call.answer(Err(e)),
                    }
                }
                None => {
                    call.answer(Err("No page is open in Molly's browser. Open one in the Browser tab first.".into()))
                }
            }
        }
        changed
    }

    fn start(call: &Call, tab: u64, devtools: &mut impl Devtools) -> Result<Phase, String> {
        let tool = call.tool.strip_prefix("browser_").unwrap_or(&call.tool);
        let (expression, doing) = match tool {
            "navigate" => {
                let url = call.args["url"].as_str().filter(|u| !u.is_empty()).ok_or("Give the address to open.")?;
                (format!("window.location.assign({})", quote(url)), Doing::Navigate)
            }
            "snapshot" => {
                let selector = call.args["selector"].as_str().unwrap_or_default();
                let max = call.args["max"].as_u64().map_or(SNAPSHOT_DEFAULT, |n| (n as usize).clamp(200, SNAPSHOT_MAX));
                (format!("({})()", snapshot_js(selector, max)), Doing::Snapshot)
            }
            "elements" => (format!("({ELEMENTS_JS})()"), Doing::Elements),
            "eval" => {
                let code = call.args["expression"]
                    .as_str()
                    .filter(|c| !c.trim().is_empty())
                    .ok_or("Give the expression to evaluate.")?;
                (code.to_owned(), Doing::Eval)
            }
            "network" => (format!("({})()", network_js(call.args["all"].as_bool() == Some(true))), Doing::Network),
            "click" => {
                let selector = call.args["selector"].as_str().unwrap_or_default();
                (format!("({})()", click_js(selector)), Doing::Click(selector.to_owned()))
            }
            "type" => {
                let selector = call.args["selector"].as_str().unwrap_or_default();
                let text = call.args["text"].as_str().unwrap_or_default();
                (format!("({})()", type_js(selector, text)), Doing::Type(selector.to_owned()))
            }
            "screenshot" => {
                let req = devtools.send(tab, "Page.captureScreenshot", json!({ "format": "png" }))?;
                return Ok(Phase::Request { req, doing: Doing::Screenshot });
            }
            "logs" => (format!("({LOGS_JS})()"), Doing::Logs),
            other => return Err(format!("Molly doesn't have a browser tool named {other}.")),
        };
        Ok(Phase::Opening { doc: Document::start(devtools, tab)?, expression, doing })
    }

    /// Moves a run along: `Some` when it's finished (answered), `None` when it still waits.
    fn advance(&mut self, run: &mut Running, page: Option<Page>, devtools: &mut impl Devtools) -> Option<()> {
        if page.as_ref().map(|p| p.tab) != Some(run.tab) {
            run.phase.discard(devtools);
            run.call.clone().answer(Err("The active browser tab changed.".into()));
            return Some(());
        }
        match &mut run.phase {
            Phase::Opening { doc, expression, doing } => {
                let req = doc.poll(devtools).and_then(|id| {
                    let Some(id) = id else { return Ok(None) };
                    let sent = document::call(devtools, run.tab, &id, expression);
                    document::release(devtools, run.tab, &id);
                    sent.map(Some)
                });
                match req {
                    Ok(Some(req)) => run.phase = Phase::Request { req, doing: doing.clone() },
                    Ok(None) => (),
                    Err(e) => {
                        run.call.clone().answer(Err(e));
                        return Some(());
                    }
                }
                None
            }
            Phase::Request { req, doing } => {
                let reply = devtools.take(*req)?;
                match doing {
                    Doing::Navigate => {
                        if let Err(e) = evaluated(reply) {
                            run.call.clone().answer(Err(e));
                            return Some(());
                        }
                        let url = page.as_ref().map(|p| p.url.clone()).unwrap_or_default();
                        run.phase = Phase::Loading { url, since: std::time::Instant::now() };
                        None
                    }
                    Doing::Snapshot => {
                        answer_eval(run.call.clone(), reply, |v| {
                            if v["missing"].as_bool() == Some(true) {
                                return Err("Nothing on the page matches that selector.".into());
                            }
                            let shown = v["text"].as_str().unwrap_or_default().chars().count();
                            let total = v["total"].as_u64().unwrap_or(0) as usize;
                            let more = if total > shown {
                                format!("\n…{} more characters; pass max or a selector", total - shown)
                            } else {
                                String::new()
                            };
                            Ok(
                                json!({ "text": format!("{}\n{}\n\n{}{more}", v["url"].as_str().unwrap_or_default(), v["title"].as_str().unwrap_or_default(), v["text"].as_str().unwrap_or_default()) }),
                            )
                        });
                        Some(())
                    }
                    Doing::Elements => {
                        answer_eval(run.call.clone(), reply, |v| {
                            let lines: Vec<&str> = v["lines"]
                                .as_array()
                                .map(|a| a.iter().filter_map(Value::as_str).collect())
                                .unwrap_or_default();
                            let total = v["total"].as_u64().unwrap_or(0) as usize;
                            if lines.is_empty() {
                                return Ok(json!({ "text": "No clickable elements are showing." }));
                            }
                            let more = if total > lines.len() {
                                format!("\n…{} more", total - lines.len())
                            } else {
                                String::new()
                            };
                            Ok(json!({ "text": format!("{}{more}", lines.join("\n")) }))
                        });
                        Some(())
                    }
                    Doing::Eval => {
                        answer_eval(run.call.clone(), reply, |v| {
                            let text = serde_json::to_string(v).unwrap_or_default();
                            let text = if text.chars().count() > EVAL_MAX {
                                text.chars().take(EVAL_MAX).collect::<String>() + "…cut"
                            } else {
                                text
                            };
                            Ok(json!({ "text": if v.is_null() { "null".to_owned() } else { text } }))
                        });
                        Some(())
                    }
                    Doing::Network => {
                        answer_eval(run.call.clone(), reply, |v| {
                            let lines: Vec<&str> =
                                v.as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
                            Ok(
                                json!({ "text": if lines.is_empty() { "(no new requests)".to_owned() } else { lines.join("\n") } }),
                            )
                        });
                        Some(())
                    }
                    Doing::Click(selector) => {
                        answer_eval(run.call.clone(), reply, move |v| {
                            if v["clicked"].as_bool() == Some(true) {
                                let what = v["text"]
                                    .as_str()
                                    .filter(|t| !t.is_empty())
                                    .map(|t| format!(" \"{t}\""))
                                    .unwrap_or_default();
                                Ok(
                                    json!({ "text": format!("Clicked {}{what}", v["tag"].as_str().unwrap_or("element")) }),
                                )
                            } else {
                                Err(format!("Nothing on the page matches {selector}."))
                            }
                        });
                        Some(())
                    }
                    Doing::Type(selector) => {
                        answer_eval(run.call.clone(), reply, move |v| {
                            if v["typed"].as_bool() == Some(true) {
                                Ok(json!({ "text": "Typed it." }))
                            } else {
                                Err(format!("Nothing on the page matches {selector}."))
                            }
                        });
                        Some(())
                    }
                    Doing::Logs => {
                        answer_eval(run.call.clone(), reply, |v| {
                            let logs: Vec<&str> =
                                v.as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
                            Ok(
                                json!({ "text": if logs.is_empty() { "(no new messages)".to_owned() } else { logs.join("\n") } }),
                            )
                        });
                        Some(())
                    }
                    Doing::Screenshot => {
                        let png = reply.ok().and_then(|v| {
                            let data = v.get("data")?.as_str()?;
                            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, data).ok()
                        });
                        match png.and_then(save_shot) {
                            Some(path) => run.call.clone().answer(Ok(json!({
                                "text": format!("Saved the screenshot to {}", path.display()),
                                "image": { "path": path, "mime": "image/png" },
                            }))),
                            None => run.call.clone().answer(Err("Molly couldn't save the screenshot.".into())),
                        }
                        Some(())
                    }
                }
            }
            Phase::Loading { url, since } => {
                let loading = page.as_ref().is_some_and(|p| p.loading);
                if loading && since.elapsed().as_secs() < 10 {
                    return None;
                }
                let shown = page.map(|p| p.url).unwrap_or_else(|| url.clone());
                run.call
                    .clone()
                    .answer(Ok(json!({ "text": if loading { format!("Opened {shown} (still loading)") } else { format!("Opened {shown}") } })));
                Some(())
            }
        }
    }
}

/// Answers a call from a page function reply, mapping its value to the tool's result.
fn answer_eval(call: Call, reply: Result<Value, Value>, map: impl FnOnce(&Value) -> Result<Value, String>) {
    let result = evaluated(reply).and_then(|v| map(&v));
    call.answer(result);
}

/// Saves a screenshot where the agent can read it, and returns its path.
fn save_shot(png: Vec<u8>) -> Option<PathBuf> {
    let path = shot_path("shot")?;
    std::fs::write(&path, png).ok()?;
    Some(path)
}

/// Where a new picture for an agent goes, in the folder they can read.
pub(crate) fn shot_path(name: &str) -> Option<PathBuf> {
    let dir = rune::dirs::AppDirs::new(crate::store::APP_ID)?.data().join("agent-shots");
    std::fs::create_dir_all(&dir).ok()?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
    Some(dir.join(format!("{name}-{stamp}.png")))
}

/// Puts the one consent card in a chat, if it isn't showing already.
pub(crate) fn ask_once(threads: &mut [crate::thread::Thread], thread: usize) {
    let Some(t) = threads.iter_mut().find(|t| t.id == thread) else { return };
    let request_id = format!("browser-{thread}");
    if t.items.iter().any(
        |i| matches!(i, Item::Approval { request_id: rid, state: ApprovalState::Pending, .. } if *rid == request_id),
    ) {
        return;
    }
    t.push(Item::Approval {
        request_id,
        tool: "Molly".into(),
        summary: "Use Molly in this chat".into(),
        // Kept in memory only, so a chat opened again after a restart asks again.
        detail: "Until you close Molly, it can see this folder's changes, the open file, your terminal and your list of chats. It can also use this chat's board and browser, and start chats of its own.\n\nIt still asks before typing in your terminal, and before changing or deleting what you put on the board.".into(),
        state: ApprovalState::Pending,
        options: vec![
            ApprovalOption::new("allow", "Allow in this chat", OptionKind::AllowAlways),
            ApprovalOption::new("deny", "Don't allow", OptionKind::RejectOnce),
        ],
        diffs: Vec::new(),
        choice: None,
    });
}

impl Molly {
    /// The agent browser bridge, its calls and the running DevTools request, once per frame.
    pub fn poll_browser_agent(&mut self) -> bool {
        if self.browser_agent.bridge.is_none()
            && !cfg!(test)
            && !rune::is_headless()
            && let Some(path) = socket_path()
        {
            let (_, waker) = self.jobs.sender();
            self.browser_agent.bridge = Bridge::start(&path, waker).ok();
        }
        let page = self.browser.active.map(|tab| Page {
            tab,
            loading: self.browser.active_tab().is_some_and(|t| t.loading),
            url: self.browser.active_tab().map(|t| t.url.clone()).unwrap_or_default(),
        });
        let free: Vec<usize> = self.threads.iter().map(|t| t.id).filter(|&id| self.never_asks(id)).collect();
        let (mut changed, delegated) = self.browser_agent.poll(page, &mut self.browser.host, &mut self.threads, &free);
        changed |= self.drop_lost_sends() | self.step_looks();
        for call in delegated {
            if crate::workspace_agent::is_workspace(&call.tool) {
                self.run_workspace(call);
            } else {
                self.start_delegate(call);
            }
        }
        changed
    }

    /// The person answered the consent card.
    pub fn answer_browser_consent(&mut self, thread_id: usize, option_id: &str) {
        let allow = option_id == "allow";
        self.browser_agent.allowed.insert(thread_id, allow);
        self.browser_agent.lent.remove(&thread_id);
        self.settle_card(thread_id, &format!("browser-{thread_id}"), option_id, allow);
        if !allow {
            // Whatever waited for the answer won't run.
            self.browser_agent.stop_calls(thread_id, REFUSED, &mut self.browser.host);
        }
    }

    /// Marks a pending approval card in a chat as answered.
    pub fn settle_card(&mut self, thread_id: usize, request_id: &str, option_id: &str, allow: bool) {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else { return };
        for item in t.items.iter_mut().rev() {
            if let Item::Approval { request_id: rid, state, choice, options, .. } = item {
                if rid != request_id || *state != ApprovalState::Pending {
                    continue;
                }
                *choice = options.iter().find(|o| o.id == option_id).map(|o| o.label.clone());
                *state = if allow { ApprovalState::Allowed } else { ApprovalState::Denied };
                break;
            }
        }
        self.refresh_thread_status(thread_id);
    }

    /// Take back control: the agent's calls stop and none run until it's allowed again.
    pub fn take_back_browser(&mut self) {
        let Some(control) = self.browser_agent.controlling.take() else { return };
        self.browser_agent.allowed.insert(control.thread, false);
        self.browser_agent.lent.remove(&control.thread);
        self.browser_agent.stop_calls(control.thread, "The user took the browser back.", &mut self.browser.host);
    }

    /// Whether an agent is using the browser right now (the bar shows).
    pub fn agent_uses_browser(&self) -> Option<&Controlling> {
        self.browser_agent.controlling.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("molly-browser-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A browser that records the DevTools calls and hands back prepared answers.
    #[derive(Default)]
    struct Fake {
        sent: Vec<(u64, String, Value)>,
        discarded: Vec<u64>,
        replies: std::collections::VecDeque<Result<Value, Value>>,
    }

    impl Devtools for Fake {
        fn discard(&mut self, req: u64) {
            self.discarded.push(req);
        }

        fn send(&mut self, tab: u64, method: &str, params: Value) -> Result<u64, String> {
            self.sent.push((tab, method.to_owned(), params));
            Ok(self.sent.len() as u64)
        }

        fn take(&mut self, _req: u64) -> Option<Result<Value, Value>> {
            self.replies.pop_front()
        }
    }

    #[test]
    fn a_call_runs_against_the_page_and_answers() {
        let mut s = crate::tests::hermetic();
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), None));
        s.browser_agent.allowed.insert(1, true);
        let mut dev = Fake::default();
        dev.replies.push_back(Ok(json!({"root": {"backendNodeId": 7}})));
        dev.replies.push_back(Ok(json!({"object": {"objectId": "doc"}})));
        dev.replies.push_back(Ok(json!({ "result": { "type": "object", "value": { "url": "https://x.test/", "title": "X", "text": "Hello" } } })));
        let (call, answers) = Call::new(1, "browser_snapshot", json!({}));
        s.browser_agent.take_call(call, &mut s.threads);
        let page = Some(Page { tab: 3, loading: false, url: "https://x.test/".into() });
        s.browser_agent.step(page.clone(), &mut dev);
        assert_eq!(dev.sent[0].0, 3, "the active tab");
        assert_eq!(dev.sent[0].1, "DOM.getDocument");
        s.browser_agent.step(page.clone(), &mut dev);
        assert_eq!(dev.sent[1].2["backendNodeId"], 7);
        s.browser_agent.step(page.clone(), &mut dev);
        assert_eq!(dev.sent[2].1, "Runtime.callFunctionOn");
        assert_eq!(dev.sent[2].2["objectId"], "doc");
        assert!(dev.sent[2].2["functionDeclaration"].as_str().unwrap().contains("document.body"));
        assert_eq!(dev.sent[3].1, "Runtime.releaseObject");
        // The next frame reads the page's answer.
        s.browser_agent.step(page, &mut dev);
        let got = answers.recv_timeout(std::time::Duration::from_secs(1)).unwrap().unwrap();
        assert_eq!(got["text"], "https://x.test/\nX\n\nHello");
    }

    #[test]
    fn changing_tabs_discards_the_abandoned_browser_request() {
        for tool in ["browser_snapshot", "browser_screenshot"] {
            let mut browser = AgentBrowser::default();
            let mut threads = vec![crate::thread::Thread::new(1, "Chat".into(), None)];
            browser.allowed.insert(1, true);
            let mut dev = Fake::default();
            let (call, answers) = Call::new(1, tool, json!({}));
            browser.take_call(call, &mut threads);
            let page = |tab| Some(Page { tab, loading: false, url: "https://x.test".into() });
            browser.step(page(1), &mut dev);
            browser.step(page(2), &mut dev);
            assert_eq!(answers.try_recv().unwrap().unwrap_err(), "The active browser tab changed.");
            assert_eq!(dev.discarded, [1], "{tool}");
        }
    }

    #[test]
    fn an_agent_that_waited_long_enough_hears_whether_the_person_is_still_asked() {
        let (call, _answer) = Call::new(1, "board_edit", json!({}));
        assert!(Call::unanswered(&call.asked).contains("didn't answer in time"));
        call.asks();
        assert!(Call::unanswered(&call.asked).contains("still in the chat"));
    }

    #[test]
    fn a_call_goes_over_the_socket_and_its_answer_comes_back() {
        let dir = scratch("bridge");
        let path = dir.join("agent.sock");
        let bridge = Bridge::start(&path, None).expect("listening");
        let sock = path.clone();
        let agent =
            std::thread::spawn(move || relay(&sock, 7, "browser_navigate", &json!({ "url": "https://example.com" })));
        let call = loop {
            if let Some(call) = bridge.calls().next() {
                break call;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(call.thread, 7);
        assert_eq!(call.tool, "browser_navigate");
        assert_eq!(call.args["url"], "https://example.com");
        call.answer(Ok(json!({ "text": "Opened it" })));
        assert_eq!(agent.join().unwrap().unwrap(), json!({ "text": "Opened it" }));
        drop(bridge);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_call_comes_back_as_an_error() {
        let dir = scratch("refused");
        let path = dir.join("agent.sock");
        let bridge = Bridge::start(&path, None).expect("listening");
        let sock = path.clone();
        let agent = std::thread::spawn(move || relay(&sock, 1, "browser_click", &json!({ "selector": "#go" })));
        let call = loop {
            if let Some(call) = bridge.calls().next() {
                break call;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        call.answer(Err(REFUSED.into()));
        let err = agent.join().unwrap().unwrap_err();
        assert!(err.contains("didn't allow"), "{err}");
        drop(bridge);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A picture nothing can press together much.
    fn noise(w: u32, h: u32) -> Vec<u8> {
        let mut seed = 7u32;
        let picture = image::RgbImage::from_fn(w, h, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [_, r, g, b] = seed.to_le_bytes();
            image::Rgb([r, g, b])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn an_agent_gets_the_picture_an_answer_names_small_enough_for_it() {
        let dir = scratch("picture");
        let (path, shot) = (dir.join("agent.sock"), dir.join("shot.png"));
        std::fs::write(&shot, noise(2_000, 500)).unwrap();
        let bridge = Bridge::start(&path, None).expect("listening");
        let ask = |answer: Value| {
            let sock = path.clone();
            let agent = std::thread::spawn(move || {
                told(
                    Some(sock),
                    &[json!({ "id": 1, "method": "tools/call", "params": { "name": "browser_screenshot" } })],
                )[0]["result"]
                    .clone()
            });
            let call = loop {
                if let Some(call) = bridge.calls().next() {
                    break call;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            };
            call.answer(Ok(answer));
            agent.join().unwrap()
        };
        let got = ask(json!({ "text": "Saved it", "image": { "path": shot, "mime": "image/png" } }));
        assert_eq!(
            (&got["isError"], &got["content"][0]),
            (&json!(false), &json!({ "type": "text", "text": "Saved it" }))
        );
        let sent = &got["content"][1];
        assert_eq!((&sent["type"], &sent["mimeType"]), (&json!("image"), &json!("image/png")));
        let png =
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, sent["data"].as_str().unwrap()).unwrap();
        let picture = image::load_from_memory(&png).unwrap();
        assert!(
            png.len() <= PICTURE_BYTES && picture.width() <= PICTURE_SIDE,
            "{} bytes, {} wide",
            png.len(),
            picture.width()
        );
        assert_eq!(picture.width().div_ceil(picture.height()), 4, "its shape stays");
        // One that's gone leaves the words, which say where it was.
        let got = ask(json!({ "text": "Saved it", "image": { "path": dir.join("gone.png"), "mime": "image/png" } }));
        assert_eq!(got["content"], json!([{ "type": "text", "text": "Saved it" }]));
        let small = noise(300, 200);
        assert_eq!(fitted(small.clone()), Some((small, [300, 200])), "a small one goes as it is");
        drop(bridge);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_mcp_server_lists_its_tools_and_answers_initialize() {
        let init = answer(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } })).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "molly");
        let words = init["result"]["instructions"].as_str().unwrap();
        // The first of them asks the user, so no agent is told to begin with one.
        assert!(
            words.contains("molly_context")
                && words.contains("only when the task needs it")
                && !words.contains("Call molly_context first")
        );
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        let list = answer(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap();
        let names: Vec<&str> =
            list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "molly_context",
                "chats",
                "chat_set",
                "show",
                "chat_send",
                "changes",
                "terminal_list",
                "terminal_read",
                "terminal_send",
                "board_read",
                "board_edit",
                "board_look",
                "browser_navigate",
                "browser_snapshot",
                "browser_elements",
                "browser_click",
                "browser_type",
                "browser_eval",
                "browser_screenshot",
                "browser_logs",
                "browser_network",
                "list_agents",
                "delegate_task",
                "task_status",
                "task_wait",
                "task_cancel"
            ]
        );
        // Every agent reads these on every turn: keep them short.
        let size: usize = list["result"]["tools"].to_string().len();
        assert!(size < 9_200, "the tool list is {size} bytes");
        assert!(
            answer(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none(),
            "notifications get no reply"
        );
        // A call with no app to reach says so as a tool error.
        let call = &told(
            None,
            &[
                json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "browser_snapshot", "arguments": {} } }),
            ],
        )[0];
        assert_eq!(call["result"]["isError"], true);
    }

    /// Everything the server says to `asked`, once it has said as much as `asked` has lines.
    fn told(socket: Option<PathBuf>, asked: &[Value]) -> Vec<Value> {
        #[derive(Clone, Default)]
        struct Out(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl Write for Out {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().write(bytes)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let ms = std::time::Duration::from_millis;
        let (out, lines) = (Out::default(), asked.iter().map(|m| format!("{m}\n")).collect::<String>());
        serve_on(
            std::io::Cursor::new(lines),
            out.clone(),
            Server { socket, thread: 1, beat: ms(20), patience: ms(60) },
        );
        let said = || {
            out.0
                .lock()
                .unwrap()
                .split(|b| *b == b'\n')
                .filter(|l| !l.is_empty())
                .map(|l| serde_json::from_slice(l).unwrap())
                .collect::<Vec<Value>>()
        };
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while said().iter().filter(|m| m.get("id").is_some()).count() < asked.len() {
            assert!(std::time::Instant::now() < end, "unanswered: {:?}", said());
            std::thread::sleep(ms(5));
        }
        said()
    }

    #[test]
    fn a_long_task_holds_nothing_up_and_its_answer_arrives() {
        let path = std::env::temp_dir().join(format!("molly-patient-{}", uuid::Uuid::now_v7()));
        let bridge = Bridge::start(&path, None).unwrap();
        // The app: a task's answer takes far longer than an agent waits in silence.
        let app = std::thread::spawn(move || {
            let (mut waiting, mut tools) = (Vec::new(), Vec::new());
            let start = std::time::Instant::now();
            while start.elapsed() < std::time::Duration::from_millis(1500) {
                for call in bridge.calls() {
                    tools.push((call.tool.clone(), call.args.clone()));
                    match call.tool.as_str() {
                        "delegate_task" if call.args["mode"] == "async" => {
                            call.answer(Ok(json!({ "taskId": 7, "status": "accepted" })))
                        }
                        "chats" => call.answer(Ok(json!({ "text": "none" }))),
                        _ => waiting.push(call),
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            for call in waiting {
                call.answer(Ok(json!({ "taskId": 7, "text": "All paid", "changes": "On a branch" })));
            }
            tools
        });
        let call = |id: u32, name: &str, token: Value| {
            json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": name, "arguments": { "prompt": "Check" }, "_meta": { "progressToken": token } } })
        };
        let said = told(
            Some(path),
            &[
                call(1, "delegate_task", json!("t")),
                call(2, "delegate_task", Value::Null),
                call(3, "chats", json!(3)),
                json!({ "id": 4, "method": "ping" }),
            ],
        );
        let at = |id: u32| said.iter().position(|m| m["id"] == id).unwrap();
        let text = |id: u32| said[at(id)]["result"]["content"][0]["text"].as_str().unwrap().to_owned();
        assert_eq!(
            text(1),
            "All paid\n\n{\"taskId\":7,\"changes\":\"On a branch\"}",
            "the answer first, then all that came with it"
        );
        assert!(at(3) < at(2) && at(4) < at(2) && at(2) < at(1), "{said:?}");
        let beats: Vec<_> = said[..at(1)]
            .iter()
            .filter(|m| m["method"] == "notifications/progress" && m["params"]["progressToken"] == "t")
            .map(|m| m["params"]["progress"].as_u64().unwrap())
            .collect();
        assert!(beats.len() > 3 && beats.is_sorted_by(|a, b| a < b), "{beats:?}");
        // This one doesn't listen for that, so it hears in time what to ask again with.
        assert!(text(2).contains("\"taskId\":7") && text(2).contains("Call task_wait"), "{}", text(2));
        let tools = app.join().unwrap();
        assert!(tools.contains(&("task_wait".into(), json!({ "taskId": 7 }))) && tools.len() == 4, "{tools:?}");
    }

    #[test]
    fn a_pending_browser_decision_does_not_block_or_drop_another_chat() {
        let mut s = crate::tests::hermetic();
        for id in [1, 2] {
            s.threads.push(crate::thread::Thread::new(id, "Chat".into(), None));
            let (call, _) = Call::new(id, "browser_snapshot", json!({}));
            s.browser_agent.take_call(call, &mut s.threads);
        }
        s.answer_browser_consent(2, "allow");
        let mut dev = Fake::default();
        let page = Some(Page { tab: 3, loading: false, url: "https://x.test".into() });
        s.browser_agent.step(page.clone(), &mut dev);
        assert_eq!(s.browser_agent.running.as_ref().unwrap().call.thread, 2);
        s.take_back_browser();
        assert!(s.browser_agent.running.is_none());
        assert_eq!(s.browser_agent.pending.front().unwrap().thread, 1);
        s.browser_agent.step(page, &mut dev);
        assert_eq!(dev.sent.len(), 1);
    }

    #[test]
    fn full_access_auto_allows_molly_workspace_calls_without_an_approval_card() {
        let mut s = crate::tests::hermetic();
        s.permission = crate::state::Permission::FullAccess;
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), None));
        let (call, _rx) = Call::new(1, "changes", json!({}));
        // Only the chat that never asks, and only while it doesn't.
        s.threads.push(crate::thread::Thread::new(2, "Other".into(), None));
        s.set_asks(Some(2), crate::state::Permission::Supervised);
        let (other, _other_rx) = Call::new(2, "changes", json!({}));
        let poll = |s: &mut Molly| {
            let free: Vec<usize> = s.threads.iter().map(|t| t.id).filter(|&id| s.never_asks(id)).collect();
            s.browser_agent.poll(None, &mut Fake::default(), &mut s.threads, &free).1.len()
        };
        s.browser_agent.arrived = vec![call, other];
        assert_eq!(poll(&mut s), 1);
        assert!(!s.threads[0].has_pending_approval(), "FullAccess must not create a Molly consent card");
        assert!(s.threads[1].has_pending_approval(), "the chat beside it still asks");
        s.set_asks(Some(1), crate::state::Permission::Supervised);
        let (again, _again_rx) = Call::new(1, "changes", json!({}));
        s.browser_agent.arrived = vec![again];
        assert_eq!(poll(&mut s), 0);
        assert!(s.threads[0].has_pending_approval(), "it asks again");
    }

    #[test]
    fn a_browser_call_waits_for_the_chats_consent_and_take_back_stops_it() {
        let mut s = crate::tests::hermetic();
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), None));
        let (call, answers) = Call::new(1, "browser_snapshot", json!({}));
        s.browser_agent.take_call(call, &mut s.threads);
        let mut dev = Fake::default();
        s.browser_agent.step(Some(Page { tab: 1, loading: false, url: "https://x.test".into() }), &mut dev);
        assert!(dev.sent.is_empty(), "nothing runs while the consent card is pending");
        // Unasked: a consent card shows and the agent waits.
        assert!(s.threads[0].items.iter().any(|i| matches!(i, Item::Approval { request_id, state: ApprovalState::Pending, .. } if request_id == "browser-1")));
        assert!(answers.recv_timeout(std::time::Duration::from_millis(50)).is_err(), "still waiting");
        // Denied: the waiting call is answered, and the refusal is remembered.
        s.answer_approval(1, "browser-1", "deny");
        assert!(answers.recv_timeout(std::time::Duration::from_secs(1)).unwrap().is_err());
        let (call, answers) = Call::new(1, "browser_snapshot", json!({}));
        s.browser_agent.take_call(call, &mut s.threads);
        assert!(answers.recv_timeout(std::time::Duration::from_secs(1)).unwrap().unwrap_err().contains("didn't allow"));
        // Allowed: it runs (no page is open here, which is answered, not hung).
        s.answer_approval(1, "browser-1", "allow");
        let (call, answers) = Call::new(1, "browser_snapshot", json!({}));
        s.browser_agent.take_call(call, &mut s.threads);
        s.browser_agent.step(None, &mut Fake::default());
        assert!(
            answers.recv_timeout(std::time::Duration::from_secs(1)).unwrap().unwrap_err().contains("No page is open")
        );
        // Taking it back stops the next call at once.
        s.browser_agent.controlling = Some(Controlling { thread: 1, since: std::time::Instant::now() });
        s.take_back_browser();
        let (call, answers) = Call::new(1, "browser_snapshot", json!({}));
        s.browser_agent.take_call(call, &mut s.threads);
        assert!(answers.recv_timeout(std::time::Duration::from_secs(1)).unwrap().unwrap_err().contains("didn't allow"));
    }

    #[test]
    fn molly_tools_wait_on_the_same_card_as_the_browser_and_run_once_it_is_allowed() {
        let mut s = crate::tests::hermetic();
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), None));
        let (ctx, ctx_answers) = Call::new(1, "molly_context", json!({}));
        s.browser_agent.take_workspace(ctx, &mut s.threads);
        let mut dev = Fake::default();
        let (_, ready) = s.browser_agent.poll(None, &mut dev, &mut s.threads, &[]);
        assert!(ready.is_empty(), "nothing runs before the chat answers");
        let cards = s.threads[0]
            .items
            .iter()
            .filter(|i| matches!(i, Item::Approval { state: ApprovalState::Pending, .. }))
            .count();
        assert_eq!(cards, 1);
        // A second call doesn't stack a second card.
        let (chats, chats_answers) = Call::new(1, "chats", json!({}));
        s.browser_agent.take_workspace(chats, &mut s.threads);
        assert_eq!(s.threads[0].items.iter().filter(|i| matches!(i, Item::Approval { .. })).count(), 1);
        s.answer_approval(1, "browser-1", "allow");
        let (_, ready) = s.browser_agent.poll(None, &mut dev, &mut s.threads, &[]);
        assert_eq!(ready.iter().map(|c| c.tool.as_str()).collect::<Vec<_>>(), ["molly_context", "chats"]);
        for call in ready {
            s.run_workspace(call);
        }
        let got = ctx_answers.recv_timeout(std::time::Duration::from_secs(1)).unwrap().unwrap();
        assert!(got["text"].as_str().unwrap().starts_with("chat 1 · "), "{got}");
        let got = chats_answers.recv_timeout(std::time::Duration::from_secs(1)).unwrap().unwrap();
        assert!(got["text"].as_str().unwrap().contains("1 Chat · idle"), "{got}");
        // Refused: the call is answered, never run.
        let mut s = crate::tests::hermetic();
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), None));
        let (call, answers) = Call::new(1, "terminal_read", json!({}));
        s.browser_agent.take_workspace(call, &mut s.threads);
        s.answer_approval(1, "browser-1", "deny");
        s.browser_agent.poll(None, &mut dev, &mut s.threads, &[]);
        assert!(answers.recv_timeout(std::time::Duration::from_secs(1)).unwrap().unwrap_err().contains("didn't allow"));
    }

    #[test]
    fn asking_for_a_design_allows_that_chats_own_board_and_nothing_else() {
        let mut s = crate::tests::hermetic();
        for id in [1, 2] {
            s.threads.push(crate::thread::Thread::new(id, "Chat".into(), None));
        }
        s.send_to_chat(1, "/design a checkout".into(), Vec::new(), Vec::new());
        assert!(s.settings.design, "asking for one adds it");
        let take = |s: &mut Molly, thread: usize, tool: &str, args: Value| {
            let (call, _answers) = Call::new(thread, tool, args);
            s.browser_agent.take_workspace(call, &mut s.threads);
            let (_, ready) = s.browser_agent.poll(None, &mut Fake::default(), &mut s.threads, &[]);
            s.browser_agent.waiting.clear();
            (
                ready.len(),
                std::mem::take(&mut s.threads[thread - 1].items).iter().any(|i| matches!(i, Item::Approval { .. })),
            )
        };
        let page = json!({ "edits": [{ "do": "design", "html": "<p>Hi" }] });
        assert_eq!(take(&mut s, 1, "board_edit", page.clone()), (1, false));
        assert_eq!(take(&mut s, 1, "board_read", json!({ "guide": "design" })), (1, false));
        assert_eq!(take(&mut s, 1, "terminal_read", json!({})), (0, true), "the terminal is another matter");
        for chat in [json!([{ "do": "chat", "chat": 2 }]), json!("[{\"do\":\"chat\",\"chat\":2}]")] {
            assert_eq!(take(&mut s, 1, "board_edit", json!({ "edits": chat })), (0, true), "so are other chats");
        }
        assert_eq!(take(&mut s, 2, "board_edit", page), (0, true), "and this one wasn't asked");
    }
}
