//! One viewer per paired turn. Only unacknowledged submissions can resend their original prompt.

use super::*;
use crate::host::{Control, Request, Start};
use crate::hosts::{HostAccess, PairedHost};
use crate::local_link;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub boundary: usize,
    /// Held only until this run replays the original request.
    #[serde(skip)]
    pub(super) forms: forms::SavedForms,
}

// Stop and the first host acknowledgement race on separate threads. The
// follower owns Stop until the host can identify this run by its journal.
#[derive(Clone, Copy, PartialEq)]
enum Admission {
    Saving,
    Submitting,
    Cancelled,
    Live,
}

impl Admission {
    fn begin(&mut self) -> bool {
        if *self == Self::Cancelled {
            return false;
        }
        if *self == Self::Saving {
            *self = Self::Submitting;
        }
        true
    }

    fn stop_locally(&mut self) -> bool {
        if *self == Self::Live {
            return false;
        }
        *self = Self::Cancelled;
        true
    }

    fn admitted(&mut self) -> bool {
        std::mem::replace(self, Self::Live) == Self::Cancelled
    }
}

#[derive(Clone)]
pub(super) struct Link {
    address: String,
    key: String,
    run: String,
    admission: std::sync::Arc<std::sync::Mutex<Admission>>,
}

impl Link {
    fn open(&self) -> Result<local_link::Conn, String> {
        let conn = local_link::connect(Path::new(&self.address))
            .map_err(|_| "Check that molly host is running and the SSH tunnel is open.".to_owned())?;
        conn.set_read_timeout(Duration::from_secs(20)).map_err(|e| e.to_string())?;
        Ok(conn)
    }

    fn write(
        &self,
        conn: &mut local_link::Conn,
        start: Option<Start>,
        control: Option<Control>,
        cursor: u64,
    ) -> Result<(), String> {
        let req = Request { key: self.key.clone(), run: self.run.clone(), start, control, cursor };
        conn.reply(&serde_json::to_string(&req).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }

    pub(super) fn command(&self, cmd: Cmd, wiring: Wiring) -> bool {
        let control = match cmd {
            Cmd::Cancel | Cmd::Close => Control::Stop,
            Cmd::Answer { request_id, option_id } => Control::Answer { request_id, option_id },
            Cmd::Form { request_id, reply } => Control::Form { request_id, reply },
            _ => return false,
        };
        if matches!(control, Control::Stop) && self.admission.lock().unwrap().stop_locally() {
            return true;
        }
        let link = self.clone();
        std::thread::Builder::new()
            .name("molly-host-control".into())
            .spawn(move || {
                if let Err(why) = link.send_control(control) {
                    wiring.emit(AgentEvent::Offline(why));
                }
            })
            .is_ok()
    }

    fn send_control(&self, control: Control) -> Result<(), String> {
        let mut conn = self.open()?;
        self.write(&mut conn, None, Some(control), 0)?;
        if frame(&mut conn)?["accepted"] == true {
            return Ok(());
        }
        Err("Couldn’t confirm your response. Reconnect to check the turn.".into())
    }

    fn follow(&self, mut start: Option<Start>, wiring: &Wiring) -> Result<(), String> {
        let mut attempted = false;
        let mut cursor = 0;
        let mut following = false;
        let mut resumable = false;
        let mut failure = String::new();
        for delay in [0, 150, 600] {
            if delay != 0 {
                std::thread::sleep(Duration::from_millis(delay));
            }
            let mut conn = match self.open() {
                Ok(conn) => conn,
                Err(why) => {
                    failure = why;
                    continue;
                }
            };
            if !self.admission.lock().unwrap().begin() {
                if !attempted {
                    wiring.emit(AgentEvent::TurnDone { error: None, stopped: true });
                    wiring.emit(AgentEvent::Idle { through: 1 });
                    return Ok(());
                }
                // A write may have reached the host. Probe it without launching new work.
                start = None;
            }
            attempted = true;
            if let Err(why) = self.write(&mut conn, start.clone(), None, cursor) {
                failure = why;
                continue;
            }
            let mut handshake = true;
            loop {
                let line = match conn.read_bounded(32 * 1024 * 1024) {
                    Ok(line) => line,
                    Err(_) => {
                        failure = "Check the SSH tunnel and reconnect.".into();
                        if following && !resumable {
                            return Err(failure);
                        }
                        break;
                    }
                };
                let mut v = decode(&line)?;
                if v["missing"] == true {
                    wiring.emit(AgentEvent::StartFailed {
                        why: "The host has no record of this turn. Look over the folder on that machine before you send again.".into(),
                    });
                    return Ok(());
                }
                if handshake && following && v["cursor"].as_u64() != Some(cursor) {
                    return Err(
                        "The host couldn’t pick up where this left off. Reconnect to see the whole turn.".into()
                    );
                }
                handshake = false;
                if let Some(at) = v["cursor"].as_u64() {
                    if cursor != 0 && at != cursor {
                        return Err("The host lost its place. Reconnect to see the whole turn.".into());
                    }
                    cursor = at;
                    resumable = true;
                }
                if !following {
                    start = None;
                    let stop = self.admission.lock().unwrap().admitted();
                    if stop {
                        self.send_control(Control::Stop)?;
                    }
                    if !wiring.emit(AgentEvent::Following) {
                        return Ok(());
                    }
                    following = true;
                }
                if v["end"] == true {
                    wiring.emit(AgentEvent::Exited {
                        code: None,
                        stderr: "The host stopped before the turn finished. Look over the folder on that machine before you try again.".into(),
                    });
                    return Ok(());
                }
                if let Some(value) = v.get_mut("event") {
                    let event: AgentEvent =
                        serde_json::from_value(value.take()).map_err(|_| "Update Molly on both machines.")?;
                    let done = event.ends_remote_run();
                    if !wiring.emit(event) || done {
                        return Ok(());
                    }
                    cursor += line.len() as u64;
                }
            }
        }
        if !attempted && start.is_some() {
            if *self.admission.lock().unwrap() == Admission::Cancelled {
                wiring.emit(AgentEvent::TurnDone { error: None, stopped: true });
                wiring.emit(AgentEvent::Idle { through: 1 });
            } else {
                wiring.emit(AgentEvent::StartFailed { why: format!("Message not sent. {failure}") });
            }
            return Ok(());
        }
        Err(failure)
    }
}

fn frame(conn: &mut local_link::Conn) -> Result<Value, String> {
    decode(&conn.read_bounded(32 * 1024 * 1024).map_err(|_| "Check the SSH tunnel and reconnect.")?)
}

fn decode(line: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(line).map_err(|_| "Unexpected response from the host.")?;
    if let Some(reason) = v["refused"].as_str() {
        return Err(reason.to_owned());
    }
    Ok(v)
}

impl Molly {
    pub fn new_host_chat(&mut self, host: &PairedHost) {
        let Some(endpoint) = &host.endpoint else { return };
        if host.access == HostAccess::ReadOnly {
            return;
        }
        let id = self.allocate_chat_id();
        let mut t = Thread::new(id, format!("Chat on {}", host.name), None);
        t.provider = endpoint.provider.clone();
        t.host = Some(host.id.clone());
        t.asks = Some(self.permission);
        self.threads.insert(0, t);
        self.open_chat(id);
        self.sync_draft();
    }

    pub fn remote_blocked(&self, id: usize) -> bool {
        self.threads.iter().any(|t| t.id == id && t.remote.is_some()) && !self.turn_running(id)
    }

    pub(crate) fn host_send_blocked(&mut self) -> bool {
        let Some(t) = self.current_thread().filter(|t| t.host.is_some()) else {
            return false;
        };
        if self.remote_blocked(t.id) {
            self.reconnect(t.id);
        } else if !self.composer_files.is_empty() {
            self.notify_activity("Remove local attachments or paste their text. This chat runs on another machine.");
        } else {
            return false;
        }
        true
    }

    pub fn reconnect(&mut self, id: usize) {
        if self.agents.is_running(id) {
            return;
        }
        if self.threads.iter().any(|t| t.id == id && t.remote.is_some()) {
            self.connect_host(id, None);
        }
    }

    pub(super) fn connect_host(&mut self, id: usize, prompt: Option<Prompt>) {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id) else {
            return;
        };
        let Some(host) = self.hosts.iter().find(|h| Some(&h.id) == t.host.as_ref()) else {
            self.push_notice(
                id,
                "Pair this chat’s machine again in Settings › Agents.".into(),
                Some(NoticeAction::OpenProviders),
            );
            return;
        };
        let Some(endpoint) =
            host.endpoint.as_ref().filter(|ep| ep.provider == t.provider && host.access != HostAccess::ReadOnly)
        else {
            self.push_notice(
                id,
                format!("{} can’t run this chat. Check its agent and pair again in Settings › Agents.", host.name),
                Some(NoticeAction::OpenProviders),
            );
            return;
        };
        let start = if let Some(prompt) = prompt {
            if t.remote.is_some() {
                return;
            }
            if !prompt.files.is_empty() {
                self.push_notice(
                    id,
                    "Local files can’t be opened on the paired machine. Paste text instead.".into(),
                    None,
                );
                return;
            }
            if t.items.len() == 1 {
                t.title = title_from_prompt(&prompt.text);
            }
            t.remote = Some(Run { id: crate::host::random_id(), boundary: t.items.len(), forms: Default::default() });
            let mut text = prompt.text;
            if let Some(from) = t.handoff_from.take() {
                text = format!("{}\n\n{text}", crate::handoff::seed(t, &from, false));
            }
            Some(Start {
                prompt: text,
                resume: t.session_id.clone(),
                plan: prompt.access.is_some_and(|(_, plan)| plan),
                provider: endpoint.provider.clone(),
                folder: endpoint.folder.clone(),
            })
        } else {
            None
        };
        let Some(run) = t.remote.as_ref() else { return };
        let name = host.name.clone();
        let link = Link {
            address: host.address.clone(),
            key: endpoint.key.clone(),
            run: run.id.clone(),
            admission: std::sync::Arc::new(std::sync::Mutex::new(if start.is_some() {
                Admission::Saving
            } else {
                Admission::Live
            })),
        };
        let wiring = self.agents.wiring(id);
        let mut session = Session::new(&t.provider);
        session.remote = Some(link.clone());
        session.generation = wiring.generation;
        session.tool_start = run.boundary;
        session.sent = 1;
        session.busy = true;
        self.agents.sessions.insert(id, session);
        t.agent_status = Some(format!("Connecting to {name}"));
        self.refresh_thread_status(id);
        self.persist_now();
        let barrier = self.store.as_ref().map(|store| store.barrier());
        let result = std::thread::Builder::new().name("molly-host-follow".into()).spawn(move || {
            if let Some(saved) = barrier
                && !matches!(saved.recv_timeout(Duration::from_secs(10)), Ok(true))
            {
                wiring.emit(AgentEvent::Offline(
                    "Couldn’t save the turn. Check available disk space and reconnect.".into(),
                ));
                return;
            }
            if let Err(why) = link.follow(start, &wiring) {
                wiring.emit(AgentEvent::Offline(format!("Couldn’t confirm the turn on {name}. {why}")));
            }
        });
        if result.is_err() {
            self.agents.close(id);
            self.push_notice(id, "Couldn’t connect to the host.".into(), Some(NoticeAction::Reconnect));
            self.refresh_thread_status(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_has_one_owner_on_either_side_of_admission() {
        let mut gate = Admission::Saving;
        assert!(gate.stop_locally());
        assert!(!gate.begin(), "cancelled before submission");

        let mut gate = Admission::Saving;
        assert!(gate.begin());
        assert!(gate.stop_locally());
        assert!(gate.admitted(), "follower owes the host a Stop");
        assert!(!gate.admitted());

        let mut gate = Admission::Saving;
        assert!(gate.begin());
        assert!(!gate.admitted());
        assert!(!gate.stop_locally(), "send directly to the registered turn");
    }
}
