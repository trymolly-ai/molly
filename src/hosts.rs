//! Pairing over a private socket, optionally forwarded by OpenSSH.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::state::{Gone, JustNow, Molly, Route, SettingsSection};

/// Who a machine says it is in a pairing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostId {
    pub id: String,
    pub name: String,
}

impl HostId {
    /// This Mac's identity: its name, and an id made once (from the time and process).
    pub fn this_mac() -> HostId {
        let name = hostname();
        HostId { id: fresh_id(), name }
    }
}

/// An id no other machine shares: the time, the process, and a counter.
fn fresh_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    format!("{:x}-{:x}-{:x}", stamp, std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

fn hostname() -> String {
    let full = gethostname::gethostname();
    let short = full.to_string_lossy();
    short.split('.').next().filter(|s| !s.is_empty()).unwrap_or("this computer").to_owned()
}

/// How much the person lets a paired machine do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostAccess {
    /// It can be read from only.
    ReadOnly,
    /// Its turns ask this Mac first.
    Approval,
    /// Its turns run freely.
    Full,
}

impl HostAccess {
    pub fn label(self) -> &'static str {
        match self {
            HostAccess::ReadOnly => "Read only",
            HostAccess::Approval => "Asks first",
            HostAccess::Full => "Never asks",
        }
    }
}

/// A machine paired with this one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedHost {
    pub id: String,
    pub name: String,
    /// Where its local transport listens, on that machine.
    pub address: String,
    pub access: HostAccess,
    #[serde(default)]
    pub endpoint: Option<Endpoint>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub key: String,
    pub provider: String,
    pub folder: String,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("provider", &self.provider)
            .field("folder", &self.folder)
            .finish_non_exhaustive()
    }
}

/// What Molly sends first: who she is and the code the person reads out.
pub fn offer(id: &HostId, code: &str) -> Value {
    json!({ "pair": { "id": id.id, "name": id.name, "code": code } })
}

/// What the host answers with: who it is and the access the person chose.
pub fn answer(id: &HostId, access: HostAccess) -> Value {
    json!({ "paired": { "id": id.id, "name": id.name, "access": access } })
}

/// The offer in a message, with its code.
pub fn read_offer(v: &Value) -> Option<(HostId, String)> {
    let p = &v["pair"];
    Some((
        HostId { id: p["id"].as_str()?.to_owned(), name: p["name"].as_str()?.to_owned() },
        p["code"].as_str()?.to_owned(),
    ))
}

/// The answer in a message, with the access given.
pub fn read_answer(v: &Value) -> Option<(HostId, HostAccess)> {
    let p = &v["paired"];
    let access = match p["access"].as_str()? {
        "read_only" => HostAccess::ReadOnly,
        "approval" => HostAccess::Approval,
        "full" => HostAccess::Full,
        _ => return None,
    };
    Some((HostId { id: p["id"].as_str()?.to_owned(), name: p["name"].as_str()?.to_owned() }, access))
}

/// Pairs with a host at `address`: sends this Mac's offer with `code`, and returns the host
/// when it answers. The fake host in the tests speaks exactly this.
pub fn pair(address: &Path, id: &HostId, code: &str) -> Result<PairedHost, String> {
    let mut conn = crate::local_link::connect(address).map_err(|e| format!("Couldn't reach that machine: {e}"))?;
    conn.set_read_timeout(std::time::Duration::from_secs(15)).map_err(|e| e.to_string())?;
    conn.reply(&offer(id, code).to_string()).map_err(|e| e.to_string())?;
    let line = conn.read_line().map_err(|e| match e.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
            "No answer after 15 seconds. Check that molly host is running.".to_owned()
        }
        _ => format!("The connection closed before pairing finished. {e}"),
    })?;
    if line.is_empty() {
        return Err("The host closed the connection. Restart molly host and try again.".into());
    }
    let reply: Value = serde_json::from_str(&line)
        .map_err(|_| "Unexpected response. Check that this is the address from molly host.")?;
    if let Some(reason) = reply["refused"].as_str() {
        return Err(reason.to_owned());
    }
    let (host, access) = read_answer(&reply).ok_or_else(|| "That machine's answer wasn't a pairing.".to_owned())?;
    let endpoint = reply
        .get("endpoint")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|_| "The host sent an incomplete agent configuration.")?;
    Ok(PairedHost { id: host.id, name: host.name, address: address.to_string_lossy().into_owned(), access, endpoint })
}

#[derive(Default)]
pub enum Pairing {
    #[default]
    Idle,
    Waiting,
    Failed {
        message: String,
        reveal: bool,
    },
}

impl Molly {
    pub fn reveal_pairing_failure(&mut self, tx: &mut rune::Tx) {
        if let Pairing::Failed { reveal, .. } = &mut self.pairing
            && std::mem::take(reveal)
            && self.route == Route::Settings(SettingsSection::Providers)
        {
            tx.scroll_into_view_in("settings-scroll-Agents", "host-error");
        }
    }

    fn fail_pairing(&mut self, message: String) {
        self.pairing = Pairing::Failed { message, reveal: true };
    }

    pub fn pair_host(&mut self) {
        if matches!(self.pairing, Pairing::Waiting) {
            return;
        }
        let address = self.host_address.text.trim().to_owned();
        let code = self.host_code.text.trim().to_owned();
        if address.is_empty() || code.is_empty() {
            self.fail_pairing("Enter the address and pairing code from molly host.".into());
            return;
        }
        self.pairing = Pairing::Waiting;
        self.host_code = rune::TextEdit::default();
        let me = self.host_id.clone();
        self.spawn_job(move || {
            let result = pair(std::path::Path::new(&address), &me, &code);
            Box::new(move |s: &mut Molly| {
                match result {
                    Ok(host) => {
                        s.hosts.retain(|h| h.id != host.id);
                        s.forget_gone(|gone| matches!(gone, Gone::Machine(h) if h.id == host.id));
                        let paired = format!("Paired with {}", host.name);
                        // Its row is right there, unless you went elsewhere while it paired.
                        if s.route == crate::state::Route::Settings(crate::state::SettingsSection::Providers) {
                            s.say(paired);
                        } else {
                            s.notify_activity(paired);
                        }
                        let waiting: Vec<_> = s
                            .threads
                            .iter()
                            .filter(|t| !t.archived && t.host.as_ref() == Some(&host.id) && t.remote.is_some())
                            .map(|t| t.id)
                            .collect();
                        s.hosts.push(host);
                        for id in waiting {
                            s.reconnect(id);
                        }
                        s.host_address = rune::TextEdit::default();
                        s.pairing = Pairing::Idle;
                        s.show_pairing = false;
                    }
                    Err(why) => s.fail_pairing(format!("Couldn’t pair. {why}")),
                }
            })
        });
    }

    /// A chat is at work on this machine, so it can't be forgotten yet.
    pub fn host_at_work(&self, id: &str) -> bool {
        self.threads.iter().any(|t| t.host.as_deref() == Some(id) && t.remote.is_some())
    }

    /// The paired machines, with those just forgotten still in their places and marked.
    pub fn listed_hosts(&self) -> Vec<(&PairedHost, bool)> {
        self.with_gone(&self.hosts, |gone| match gone {
            Gone::Machine(host) => Some(host),
            _ => None,
        })
    }

    /// Drops a paired machine.
    pub fn forget_host(&mut self, id: &str) {
        if self.host_at_work(id) {
            return;
        }
        let Some(at) = self.listed_hosts().iter().position(|(h, gone)| !gone && h.id == id) else { return };
        let Some(i) = self.hosts.iter().position(|h| h.id == id) else { return };
        let host = self.hosts.remove(i);
        self.say(format!("Forgot {}.", host.name));
        self.next_focus = Some(format!("host-undo-{at}"));
        self.just_now.push(JustNow::Gone(at, Gone::Machine(host)));
    }

    /// Lists a machine that was just forgotten again. It's still paired: nothing told it otherwise.
    pub fn undo_forget_host(&mut self, id: &str) {
        let Some((at, Gone::Machine(host))) = self.take_gone(|gone| matches!(gone, Gone::Machine(h) if h.id == id))
        else {
            return;
        };
        self.hosts.insert(at.min(self.hosts.len()), host);
        let at = self.listed_hosts().iter().position(|(h, _)| h.id == id).unwrap_or(at);
        self.next_focus = Some(format!("host-forget-{at}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pairing_is_offered_and_answered() {
        let me = HostId { id: "a".into(), name: "Mac".into() };
        let (who, code) = read_offer(&offer(&me, "123456")).unwrap();
        assert_eq!((who, code.as_str()), (me.clone(), "123456"));
        let other = HostId { id: "b".into(), name: "VPS".into() };
        assert_eq!(read_answer(&answer(&other, HostAccess::Approval)), Some((other, HostAccess::Approval)));
        assert_eq!(read_answer(&json!({ "paired": { "id": "b", "name": "VPS", "access": "nope" } })), None);
        assert_eq!(HostAccess::Full.label(), "Never asks");
    }

    #[test]
    fn pairing_with_a_host_reads_its_answer() {
        let dir = std::env::temp_dir().join(format!("molly-pair-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("host.sock");
        let listener = crate::local_link::Listener::bind(&path).expect("the host listens");
        let host = std::thread::spawn(move || {
            let mut conn = listener.accept().expect("Molly connects");
            let line = conn.read_line().unwrap();
            let (who, code) = read_offer(&serde_json::from_str::<Value>(&line).unwrap()).unwrap();
            if code != "123456" {
                conn.reply(&json!({ "refused": "That code doesn't match." }).to_string()).unwrap();
                return who;
            }
            let me = HostId { id: "host-1".into(), name: "VPS".into() };
            conn.reply(&answer(&me, HostAccess::Approval).to_string()).unwrap();
            who
        });
        let me = HostId { id: "mac-1".into(), name: "Mac".into() };
        let paired = pair(&path, &me, "123456").expect("paired");
        assert_eq!((paired.id.as_str(), paired.name.as_str(), paired.access), ("host-1", "VPS", HostAccess::Approval));
        assert_eq!(host.join().unwrap(), me, "the host knew who asked");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wrong_code_is_refused() {
        let dir = std::env::temp_dir().join(format!("molly-pair-wrong-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("host.sock");
        let listener = crate::local_link::Listener::bind(&path).expect("the host listens");
        std::thread::spawn(move || {
            let mut conn = listener.accept().unwrap();
            let _ = conn.read_line();
            conn.reply(&json!({ "refused": "That code doesn't match." }).to_string()).unwrap();
        });
        let err = pair(&path, &HostId { id: "mac".into(), name: "Mac".into() }, "000000").unwrap_err();
        assert_eq!(err, "That code doesn't match.");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
