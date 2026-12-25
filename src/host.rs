//! The host owns the checkout and the process. A socket only follows its event journal.

mod controls;
use controls::{Delivery, Requests};

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent::{
    self, AgentEvent, SpawnConfig, TurnConfig,
    conn::{Cmd, Conn, Wiring},
};
use crate::hosts::{Endpoint, HostAccess, HostId, answer, read_offer};
use crate::local_link;
use crate::thread::Prompt;

/// What a turn ends with when the host can't open the chat's session. The next one starts afresh.
pub const SESSION_LOST: &str =
    "The host couldn’t reopen this conversation. Send again to carry on from the messages here.";

pub const CODE_ENV: &str = "MOLLY_HOST_CODE";

pub fn random_id() -> String {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).expect("system randomness");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn valid_id(s: &str) -> bool {
    s.len() == 48 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Start {
    pub prompt: String,
    pub resume: Option<String>,
    pub plan: bool,
    pub provider: String,
    pub folder: String,
}

#[derive(Serialize, Deserialize)]
pub enum Control {
    Stop,
    Answer { request_id: String, option_id: String },
    Form { request_id: String, reply: Value },
}

#[derive(Serialize, Deserialize)]
pub struct Request {
    pub key: String,
    pub run: String,
    pub start: Option<Start>,
    pub control: Option<Control>,
    #[serde(default)]
    pub cursor: u64,
}

#[derive(Default)]
struct Progress {
    // One generation per append. None means the writer has closed.
    generation: Mutex<Option<u64>>,
    changed: Condvar,
}

impl Progress {
    fn publish(&self, next: Option<u64>) {
        *self.generation.lock().unwrap() = next;
        self.changed.notify_all();
    }
}

struct Live {
    controls: mpsc::Sender<Delivery>,
    progress: Arc<Progress>,
}

struct Server {
    root: PathBuf,
    id: HostId,
    folder: String,
    provider: &'static agent::ProviderSpec,
    bin: PathBuf,
    code: String,
    live: Mutex<HashMap<PathBuf, Live>>,
}

impl Server {
    fn open(address: &Path, code: &str, provider: Option<&str>) -> Result<Self, String> {
        if code.trim().is_empty() {
            return Err("Supply a pairing code with MOLLY_HOST_CODE or --code.".into());
        }
        let (provider, bin) = agent::PROVIDERS
            .iter()
            .filter(|p| provider.is_none_or(|id| p.id == id))
            .find_map(|p| agent::find_tool(p.binary).map(|bin| (p, bin)))
            .ok_or("No matching agent on this machine. Check --provider and PATH.")?;
        let folder = std::env::current_dir().map_err(|e| e.to_string())?.to_string_lossy().into_owned();
        let root = private_dir(
            &address.with_file_name(format!("{}.runs", address.file_name().unwrap_or_default().to_string_lossy())),
        )?;
        let identity = root.join("identity");
        let id = if identity.exists() {
            fs::read_to_string(&identity).map_err(|e| e.to_string())?
        } else {
            let id = random_id();
            File::create_new(&identity).and_then(|mut f| f.write_all(id.as_bytes())).map_err(|e| e.to_string())?;
            id
        };
        if !valid_id(&id) {
            return Err("Couldn't read the saved host identity.".into());
        }
        let mut who = HostId::this_mac();
        who.id = id;
        Ok(Self { root, id: who, folder, provider, bin, code: code.into(), live: Mutex::default() })
    }

    fn accept(self: &Arc<Self>, listener: &local_link::Listener) -> Result<(), String> {
        let mut conn = listener.accept().map_err(|e| e.to_string())?;
        let server = self.clone();
        std::thread::spawn(move || {
            if let Err(why) = server.handle(&mut conn) {
                let _ = conn.reply(&json!({"refused": why}).to_string());
            }
        });
        Ok(())
    }

    fn handle(self: &Arc<Self>, conn: &mut local_link::Conn) -> Result<(), String> {
        conn.set_read_timeout(Duration::from_secs(15)).map_err(|e| e.to_string())?;
        let line = conn.read_bounded(8 * 1024 * 1024).map_err(|e| e.to_string())?;
        let value: Value = serde_json::from_str(&line).map_err(|_| "Expected a Molly request.")?;
        if let Some((client, code)) = read_offer(&value) {
            if code != self.code {
                return Err("That code doesn't match.".into());
            }
            let path = self.root.join("clients.json");
            let _guard = self.live.lock().unwrap();
            let mut clients: HashMap<String, String> = if path.exists() {
                serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?)
                    .map_err(|_| "Couldn’t read paired machines.")?
            } else {
                HashMap::new()
            };
            let key = clients.entry(client.id).or_insert_with(random_id).clone();
            crate::store::write_atomic(&path, &serde_json::to_vec(&clients).unwrap()).map_err(|e| e.to_string())?;
            drop(_guard);
            let mut reply = answer(&self.id, HostAccess::Approval);
            reply["endpoint"] = json!(Endpoint { key, provider: self.provider.id.into(), folder: self.folder.clone() });
            return conn.reply(&reply.to_string()).map_err(|e| e.to_string());
        }
        let req: Request = serde_json::from_value(value).map_err(|_| "Pair again with this version of Molly.")?;
        let clients: HashMap<String, String> = fs::read(self.root.join("clients.json"))
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        if !valid_id(&req.key) || !clients.values().any(|k| k == &req.key) || !valid_id(&req.run) {
            return Err("Pair this machine again in Settings › Agents.".into());
        }
        let run = self.root.join(format!("{}-{}.jsonl", req.key, req.run));
        if req.start.is_some() && (req.control.is_some() || req.cursor != 0) {
            return Err("A new turn must start at the beginning of its journal.".into());
        }
        if let Some(control) = req.control {
            let (receipt, result) = mpsc::channel();
            self.live
                .lock()
                .unwrap()
                .get(&run)
                .ok_or("This turn has already ended.")?
                .controls
                .send(Delivery { control, receipt })
                .map_err(|_| "The turn ended before the answer arrived.")?;
            match result.recv_timeout(Duration::from_secs(10)) {
                Ok(true) => {}
                Ok(false) => {
                    return Err("That request is no longer available. Reconnect to see the latest response.".into());
                }
                Err(_) => return Err("The host couldn’t confirm your response. Reconnect to check the turn.".into()),
            }
            return conn.reply(r#"{"accepted":true}"#).map_err(|e| e.to_string());
        }
        if let Some(start) = req.start {
            if start.provider != self.provider.id || start.folder != self.folder {
                return Err("The host changed agent or folder. Pair it again in Settings › Agents.".into());
            }
            if start.prompt.trim().is_empty() {
                return Err("The message is empty.".into());
            }
            // Bind the id before spawning. Never put the original prompt into the journal.
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(serde_json::to_vec(&start).map_err(|e| e.to_string())?);
            let header = format!("{{\"request\":\"{digest:x}\"}}\n");
            let mut live = self.live.lock().unwrap();
            if run.try_exists().map_err(|e| e.to_string())? {
                let mut saved = vec![0; header.len()];
                File::open(&run)
                    .and_then(|mut file| file.read_exact(&mut saved))
                    .map_err(|_| "Couldn’t verify this turn. Reconnect without resending.")?;
                if saved != header.as_bytes() {
                    return Err("This turn ID belongs to another request. Reconnect to review it.".into());
                }
            } else {
                let mut file = File::create_new(&run).map_err(|e| e.to_string())?;
                file.write_all(header.as_bytes()).and_then(|_| file.sync_data()).map_err(|e| e.to_string())?;
                let (tx, rx) = mpsc::channel();
                let progress = Arc::new(Progress { generation: Mutex::new(Some(0)), ..Default::default() });
                live.insert(run.clone(), Live { controls: tx, progress: progress.clone() });
                let (server, path) = (self.clone(), run.clone());
                std::thread::spawn(move || {
                    server.execute(file, start, rx, &progress, req.run);
                    progress.publish(None);
                    server.live.lock().unwrap().remove(&path);
                });
            }
        }
        self.follow(&run, req.cursor, conn)
    }

    fn follow(&self, path: &Path, cursor: u64, conn: &mut local_link::Conn) -> Result<(), String> {
        let live = self.live.lock().unwrap();
        let progress = live.get(path).map(|run| run.progress.clone());
        let file = File::open(path);
        drop(live);
        let file = match file {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return conn.reply(r#"{"missing":true}"#).map_err(|e| e.to_string());
            }
            Err(e) => return Err(format!("Couldn’t read the turn on the host. Check the host’s data folder. {e}")),
        };
        let mut reader = BufReader::new(file);
        if cursor != 0 {
            reader.seek(SeekFrom::Start(cursor - 1)).map_err(|e| e.to_string())?;
            let mut last = [0];
            if reader.read_exact(&mut last).is_err() || last[0] != b'\n' {
                return Err("The host’s record of this turn changed. Reconnect to read it from the beginning.".into());
            }
        }
        conn.reply(&json!({"cursor":cursor}).to_string()).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        let mut ping = Instant::now();
        loop {
            // Sample before EOF. A write between read and wait changes the
            // generation, so the reader cannot sleep through a notification.
            let generation = progress.as_ref().and_then(|p| *p.generation.lock().unwrap());
            if let Some(line) = read_record(&mut reader, &mut bytes)? {
                // Older journals contain only events. The header advances the
                // byte cursor without exposing its digest to the viewer.
                if line.starts_with(r#"{"request":"#) {
                    conn.reply(&json!({"cursor":line.len()}).to_string()).map_err(|e| e.to_string())?;
                } else {
                    conn.reply(&line[..line.len() - 1]).map_err(|e| e.to_string())?;
                }
                bytes.clear();
                ping = Instant::now();
            } else if let (Some(p), Some(_)) = (&progress, generation) {
                if ping.elapsed() > Duration::from_secs(5) {
                    conn.reply("{}").map_err(|e| e.to_string())?;
                    ping = Instant::now();
                }
                let remaining = Duration::from_secs(5).saturating_sub(ping.elapsed());
                drop(
                    p.changed
                        .wait_timeout_while(p.generation.lock().unwrap(), remaining, |g| *g == generation)
                        .unwrap(),
                );
            } else {
                return conn.reply(r#"{"end":true}"#).map_err(|e| e.to_string());
            }
        }
    }

    fn execute(
        &self,
        mut file: File,
        start: Start,
        controls: mpsc::Receiver<Delivery>,
        progress: &Progress,
        run: String,
    ) {
        let mut generation = 0;
        let mut emit = |event: AgentEvent| -> bool {
            let Ok(mut bytes) = serde_json::to_vec(&json!({"event": event})) else {
                return false;
            };
            bytes.push(b'\n');
            if file.write_all(&bytes).is_err() {
                return false;
            }
            // A control receipt and a completed turn must survive host restart.
            let durable = event.ends_remote_run()
                || matches!(event, AgentEvent::ApprovalAnswered { .. } | AgentEvent::FormAnswered { .. });
            if durable && file.sync_data().is_err() {
                return false;
            }
            generation += 1;
            progress.publish(Some(generation));
            true
        };
        let cfg = SpawnConfig {
            turn: TurnConfig { plan: start.plan, ..Default::default() },
            cwd: self.folder.clone(),
            resume: start.resume,
            copy: false,
            mcp: Vec::new(),
            codex: Default::default(),
            saved_controls: Vec::new(),
        };
        let (tx, events) = mpsc::sync_channel(crate::agent::EVENT_QUEUE);
        let wiring = Wiring { events: tx, waker: None, thread_id: 1, generation: 1 };
        let (mut cmd, driver) = agent::harness(self.provider, &self.bin, &cfg, 1, &[]);
        cmd.env_remove(CODE_ENV);
        let conn = match Conn::spawn(cmd, driver, wiring, &crate::trust::Cleared::where_hosted(&self.folder)) {
            Ok(conn) => conn,
            Err(e) => {
                emit(AgentEvent::StartFailed {
                    why: format!("Couldn’t start {} on {}. {e}", self.provider.name, self.id.name),
                });
                return;
            }
        };
        conn.send(Cmd::Prompt { seq: 1, prompt: Prompt::new(start.prompt, vec![]), cfg: cfg.turn });
        let mut stopping = None;
        let mut requests = Requests::new(run);
        loop {
            for Delivery { control, receipt } in controls.try_iter().take(32) {
                if stopping.is_some() {
                    let _ = receipt.send(matches!(control, Control::Stop));
                    continue;
                }
                let Some((cmd, answer)) = requests.take(control) else {
                    let _ = receipt.send(false);
                    continue;
                };
                if matches!(cmd, Cmd::Cancel) {
                    stopping = Some(Instant::now());
                }
                if !conn.send(cmd) || !answer.is_none_or(&mut emit) {
                    conn.terminate();
                    return;
                }
                let _ = receipt.send(true);
            }
            if stopping.is_some_and(|at: Instant| at.elapsed() >= Duration::from_secs(8)) {
                conn.kill();
                emit(AgentEvent::TurnDone { error: None, stopped: true });
                emit(AgentEvent::Idle { through: 1 });
                return;
            }
            let msg = match events.recv_timeout(Duration::from_millis(30)) {
                Ok(msg) => msg,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            };
            let mut event = match msg.event {
                AgentEvent::Models { .. }
                | AgentEvent::Commands(_)
                | AgentEvent::Controls(_)
                | AgentEvent::ModelSelected(_)
                | AgentEvent::Context(_)
                | AgentEvent::Begun
                | AgentEvent::SignedIn => continue,
                AgentEvent::SignIn(_) => AgentEvent::StartFailed {
                    why: format!("Sign in to {} on {}, then send again.", self.provider.name, self.id.name),
                },
                AgentEvent::ResumeLost { .. } => AgentEvent::StartFailed { why: SESSION_LOST.into() },
                event => event,
            };
            if !requests.observe(&mut event) {
                continue;
            }
            let done = event.ends_remote_run();
            if !emit(event) || done {
                break;
            }
        }
        conn.terminate();
    }
}

// A concurrent write (or a crash) can leave EOF inside a UTF-8 scalar.
fn read_record<'a>(reader: &mut impl BufRead, bytes: &'a mut Vec<u8>) -> Result<Option<&'a str>, String> {
    reader.read_until(b'\n', bytes).map_err(|e| e.to_string())?;
    if !bytes.ends_with(b"\n") {
        return Ok(None);
    }
    std::str::from_utf8(bytes).map(Some).map_err(|_| "The host can’t read part of this turn.".into())
}

#[cfg(test)]
proptest::proptest! {
    #[test]
    fn replay_waits_for_a_complete_record(value in ".{0,32}") {
        let line = format!("{}\n", json!({"event":{"Text":format!("🌱{value}")}}));
        let mut bytes = vec![];
        for cut in 0..line.len() {
            let (mut prefix, mut rest) = line.as_bytes().split_at(cut);
            bytes.clear();
            assert_eq!(read_record(&mut prefix, &mut bytes).unwrap(), None);
            assert_eq!(read_record(&mut rest, &mut bytes).unwrap(), Some(line.as_str()));
        }
        assert!(read_record(&mut &b"\xff\n"[..], &mut vec![]).is_err());
    }
}

fn private_dir(path: &Path) -> Result<PathBuf, String> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(|e| e.to_string())?;
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_dir() {
        return Err("The host storage path isn't a directory.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err("The host storage directory must be private to your account.".into());
        }
    }
    Ok(path.to_path_buf())
}

pub fn serve(address: &Path, code: &str, provider: Option<&str>) -> Result<(), String> {
    let server = Arc::new(Server::open(address, code, provider)?);
    let lock = File::create(server.root.join("lock")).map_err(|e| e.to_string())?;
    lock.try_lock().map_err(|_| "This host is already running.")?;
    if address.is_file() && !cfg!(windows) {
        return Err("Choose an unused socket path.".into());
    }
    let listener = local_link::Listener::bind_host(address).map_err(|e| e.to_string())?;
    eprintln!("{} in {} · {}", server.provider.name, server.folder, address.display());
    loop {
        server.accept(&listener)?;
    }
}

#[cfg(all(test, unix))]
pub fn test_listener(dir: &Path, bin: PathBuf, requests: usize) -> PathBuf {
    let path = dir.join("host.sock");
    let listener = local_link::Listener::bind(&path).unwrap();
    let server = Arc::new(Server {
        root: private_dir(&dir.join("runs")).unwrap(),
        id: HostId::this_mac(),
        folder: dir.to_string_lossy().into_owned(),
        provider: agent::spec("claude").unwrap(),
        bin,
        code: "pair".into(),
        live: Mutex::default(),
    });
    std::thread::spawn(move || {
        for _ in 0..requests {
            server.accept(&listener).unwrap();
        }
    });
    path
}
