//! Where each agent stands: installed, on, signed in, and the one next step that Settings gives it
//! (install it, turn it on, or sign in with its own login in the Terminal tab). Sign-in status
//! comes from the agent's own command when one is available. Setup and the sheet a chat box opens
//! list them their own way (`onboarding/view.rs`).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::streamer::text;
use rune::El;
use rune_kit::Kit;

use crate::state::{Gone, JustNow, Molly, ProviderInfo};
use crate::{installer, theme};

type Args = &'static [&'static str];

/// The agent's own sign-in command, after the one that says whether it's signed in where it has
/// one (`probe_acp` asks the others).
pub(crate) fn auth_commands(id: &str) -> Option<(Option<Args>, Args)> {
    match id {
        "claude" => Some((Some(&["auth", "status"]), &["auth", "login"])),
        "codex" => Some((Some(&["login", "status"]), &["login"])),
        "antigravity" => Some((Some(&["login", "--status"]), &["login"])),
        "cursor" => Some((None, &["login"])),
        _ => None,
    }
}

/// The agent's own sign-out command, when its CLI has one Molly knows.
fn logout_command(id: &str) -> Option<&'static [&'static str]> {
    match id {
        // Checked against the installed CLI; other agents' sign-outs aren't wired yet.
        "antigravity" => Some(&["logout"]),
        _ => None,
    }
}

/// What an agent's status command last said. `signed_in` stays at its last answer while a new
/// check runs, so the landing doesn't flicker.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AgentAuth {
    pub signed_in: Option<bool>,
    pub checking: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentState {
    NotInstalled,
    Off,
    Checking,
    SignedOut,
    Ready,
}

/// Reads a status command's answer: `Some(false)` signed out, `Some(true)` signed in, `None`
/// when it can't tell (an older CLI without the command, an error).
pub(crate) fn parse_status(code: Option<i32>, stdout: &str, stderr: &str) -> Option<bool> {
    let all = format!("{stdout}\n{stderr}").to_lowercase();
    if ["unknown command", "unrecognized", "unexpected argument"].iter().any(|w| all.contains(w)) {
        return None;
    }
    if ["not logged in", "not signed in", "login required", "authentication required"].iter().any(|w| all.contains(w)) {
        return Some(false);
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(stdout.trim())
        && let Some(b) =
            ["loggedIn", "logged_in", "signedIn", "authenticated"].iter().find_map(|k| v.get(*k)?.as_bool())
    {
        return Some(b);
    }
    (code == Some(0)).then_some(true)
}

/// `PATH` for a status command: the agent's own folder first (npm and nvm keep `node` there).
pub(crate) fn probe_path(bin: &Path) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = bin.parent().map(Path::to_path_buf).into_iter().collect();
    if let Some(own) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&own));
    }
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    std::env::join_paths(dirs).unwrap_or_default()
}

/// The account a status command named ("Signed in as me@x"), for Settings.
pub(crate) fn account_name(stdout: &str, stderr: &str) -> Option<String> {
    if let Ok(status) = serde_json::from_str::<serde_json::Value>(stdout.trim()) {
        return status.get("email")?.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    }
    let all = format!("{stdout}\n{stderr}");
    let lower = all.to_ascii_lowercase();
    for lead in ["signed in as ", "logged in as ", "account: "] {
        if let Some(at) = lower.find(lead) {
            let rest = &all[at + lead.len()..];
            let word: String = rest.chars().take_while(|c| !c.is_whitespace() && *c != '(').collect();
            let word = word.trim_end_matches('.');
            if !word.is_empty() {
                return Some(word.to_owned());
            }
        }
    }
    None
}

/// Runs an agent's command (at most 15 seconds) and reads what it printed.
fn run_with(bin: &Path, args: &[&str], env: &[(&str, &str)]) -> Option<(Option<i32>, String, String)> {
    probe(bin, args, env, None)
}

pub(crate) fn probe(
    bin: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    input: Option<&str>,
) -> Option<(Option<i32>, String, String)> {
    probe_with_timeout(bin, args, env, input, Duration::from_secs(15))
}

fn probe_with_timeout(
    bin: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    input: Option<&str>,
    timeout: Duration,
) -> Option<(Option<i32>, String, String)> {
    let mut cmd = crate::desktop::command(bin);
    for (name, _) in env {
        match *name {
            "CODEX_HOME" => crate::accounts::isolate(&mut cmd, "codex"),
            "CLAUDE_CONFIG_DIR" => crate::accounts::isolate(&mut cmd, "claude"),
            "XDG_DATA_HOME" => crate::accounts::isolate(&mut cmd, "opencode"),
            _ => {}
        }
    }
    // From a neutral folder: an agent reads the project config where it starts (OpenCode's
    // model list failed from inside a checkout with config of its own).
    let neutral = crate::agent::conn::ProbeDir::new("check").ok()?;
    let deadline = Instant::now() + timeout;
    let mut child = crate::agent::conn::ProbeChild::spawn(
        cmd.args(args)
            .current_dir(neutral.path())
            .env("PATH", probe_path(bin))
            .envs(env.iter().map(|(k, v)| (*k, *v)))
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .ok()?;
    // Drain both pipes while the process runs. Model catalogs can exceed the pipe capacity.
    let drain = |mut pipe: Box<dyn Read + Send>| {
        let (send, recv) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .spawn(move || {
                let mut bytes = Vec::new();
                let result = pipe.read_to_end(&mut bytes).map(|_| String::from_utf8_lossy(&bytes).into_owned());
                let _ = send.send(result);
            })
            .ok()?;
        Some(recv)
    };
    let out = drain(Box::new(child.0.stdout.take()?))?;
    let err = drain(Box::new(child.0.stderr.take()?))?;
    if let Some(input) = input {
        let input = rune::SecretString::from(input);
        let mut stdin = child.0.stdin.take()?;
        std::thread::Builder::new()
            .spawn(move || {
                input.expose_secret(|value| {
                    let _ = stdin.write_all(value.as_bytes());
                });
            })
            .ok()?;
    }
    let status = loop {
        if let Some(status) = child.0.try_wait().ok()? {
            break status;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    };
    let read = |pipe: std::sync::mpsc::Receiver<std::io::Result<String>>| {
        pipe.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok()?.ok()
    };
    Some((status.code(), read(out)?, read(err)?))
}

/// Runs an agent's status command and reads its answer.
/// A path as one shell word.
#[cfg(any(not(windows), test))]
fn shell_word(path: &Path) -> String {
    let s = path.to_string_lossy();
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c)) {
        s.into_owned()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

#[cfg(windows)]
fn windows_agent_command(bin: &Path, args: &[&str], vars: &[(&str, String)]) -> (String, Vec<String>) {
    let set = vars.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect::<Vec<_>>();
    crate::accounts::login_command(&[], &set, bin, args, true)
}

/// Agents whose models and sign-in Molly reads by opening a scratch ACP session: the ACP
/// agents with no model command of their own.
pub(crate) fn probed_over_acp(id: &str) -> bool {
    crate::agent::spec(id).is_some_and(|s| s.protocol == crate::agent::Protocol::Acp)
        && !matches!(id, "antigravity" | "opencode" | "acp")
}

impl Molly {
    /// The models the picker lists: only agents that are installed, on and signed in, each
    /// with the models it already reported. An agent that is signed out, still being asked,
    /// or that couldn't be reached stays out (Providers in Settings says why); the chat's own
    /// agent always stays so its sign-in is one tap away.
    pub fn picker_models(&self) -> Vec<&crate::agent::models::ModelOption> {
        let own = self.composer_agent();
        self.models
            .iter()
            .filter(|m| {
                let Some(p) = self.providers.iter().find(|p| p.id == m.provider) else { return false };
                if own == Some(p.id) || p.path.is_some() && !self.accounts_of(p.id).is_empty() {
                    return p.enabled;
                }
                if self.agent_state(p) != AgentState::Ready {
                    return false;
                }
                let has_models = self.models.iter().any(|o| o.provider == p.id && !o.auto);
                if probed_over_acp(p.id) {
                    let proven = self.agent_auth.get(p.id).is_some_and(|a| a.signed_in == Some(true))
                        && !self.model_probe_failures.contains(p.id);
                    has_models || proven
                } else {
                    has_models || !self.model_probes.contains_key(p.id)
                }
            })
            .collect()
    }

    pub fn agent_state(&self, p: &ProviderInfo) -> AgentState {
        if p.path.is_none() {
            return AgentState::NotInstalled;
        }
        if !p.enabled {
            return AgentState::Off;
        }
        let auth = self.agent_auth.get(p.id).copied().unwrap_or_default();
        match (auth.signed_in, auth.checking) {
            (Some(true), _) => AgentState::Ready,
            (_, true) => AgentState::Checking,
            (Some(false), false) => AgentState::SignedOut,
            // Just installed, and asked again until it answers.
            (None, false) if self.agent_watch.waits_for(p.id) => AgentState::Checking,
            (None, false) => AgentState::Ready,
        }
    }

    /// Whether an agent is known to be signed out (its status command said so, or its sign-in
    /// card is showing).
    pub fn agent_signed_out(&self, id: &str) -> bool {
        self.providers.iter().find(|p| p.id == id).is_some_and(|p| self.agent_state(p) == AgentState::SignedOut)
    }

    /// The agent a chat - or a new chat's model - would send to.
    pub fn composer_agent(&self) -> Option<&'static str> {
        if let Some(p) = self.current_thread().map(|t| t.provider.as_str()).filter(|p| !p.is_empty()) {
            return crate::agent::spec(p).map(|s| s.id);
        }
        self.composer_model().map(|m| m.provider)
    }

    /// The agent is known to be signed out, so no model can run yet: the picker says "Start
    /// here" instead of listing models that would only fail.
    pub fn composer_signed_out(&self) -> bool {
        // Only the account new chats use is asked.
        self.composer_agent()
            .is_some_and(|id| self.agent_signed_out(id) && self.composer_account(id) == self.active_account(id))
    }

    /// The sign-in answers worth keeping for the next launch, by agent id.
    pub fn saved_sign_ins(&self) -> std::collections::BTreeMap<String, bool> {
        self.agent_auth.iter().filter_map(|(id, a)| Some(((*id).to_owned(), a.signed_in?))).collect()
    }

    /// Restores the sign-in answers an earlier launch saved, for agents Molly knows.
    pub fn restore_sign_ins(&mut self, saved: &std::collections::BTreeMap<String, bool>) {
        for p in &self.providers {
            if let Some(&signed_in) = saved.get(p.id) {
                self.agent_auth.insert(p.id, AgentAuth { signed_in: Some(signed_in), checking: false });
            }
        }
    }

    /// Adds the variable typed for an agent (its name and value fields).
    pub fn add_provider_env(&mut self, id: &'static str) {
        let Some((name, value)) = self.env_edits.get(id) else { return };
        let (name, value) = (name.text.trim().to_owned(), value.text.clone());
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            self.env_refused = Some(id);
            return;
        }
        self.env_refused = None;
        self.forget_gone(|gone| matches!(gone, Gone::Variable(agent, (k, _)) if *agent == id && *k == name));
        let list = self.settings.provider_env.entry(id.to_owned()).or_default();
        list.retain(|(k, _)| *k != name);
        list.push((name, value));
        self.env_edits.insert(id, (rune::TextEdit::new(""), rune::TextEdit::new("")));
    }

    /// An agent's variables, with those just removed still in their places and marked.
    pub fn listed_env(&self, id: &str) -> Vec<(&(String, String), bool)> {
        let vars = self.settings.provider_env.get(id).map(Vec::as_slice).unwrap_or_default();
        self.with_gone(vars, |gone| match gone {
            Gone::Variable(agent, pair) if *agent == id => Some(pair),
            _ => None,
        })
    }

    /// Removes one of an agent's variables.
    pub fn remove_provider_env(&mut self, id: &'static str, name: &str) {
        let Some(at) = self.listed_env(id).iter().position(|((k, _), gone)| !gone && k == name) else { return };
        let Some(list) = self.settings.provider_env.get_mut(id) else { return };
        let Some(i) = list.iter().position(|(k, _)| k == name) else { return };
        let pair = list.remove(i);
        if list.is_empty() {
            self.settings.provider_env.remove(id);
        }
        self.say(format!("Removed {name}."));
        self.next_focus = Some(format!("env-undo-{id}-{at}"));
        self.just_now.push(JustNow::Gone(at, Gone::Variable(id, pair)));
    }

    /// Puts a variable that was just removed back in its place.
    pub fn undo_remove_env(&mut self, id: &'static str, name: &str) {
        let Some((at, Gone::Variable(_, pair))) =
            self.take_gone(|gone| matches!(gone, Gone::Variable(agent, (k, _)) if *agent == id && k == name))
        else {
            return;
        };
        let list = self.settings.provider_env.entry(id.to_owned()).or_default();
        list.insert(at.min(list.len()), pair);
        let at = self.listed_env(id).iter().position(|((k, _), _)| k == name).unwrap_or(at);
        self.next_focus = Some(format!("env-remove-{id}-{at}"));
    }

    /// Saves the binary path typed for an agent and looks for it again.
    pub fn set_provider_path(&mut self, id: &'static str) {
        self.acp_probed.remove(id);
        if id == "claude" {
            self.context_asked.clear();
        }
        let typed = self.path_edits.get(id).map(|e| e.text.trim().to_owned()).unwrap_or_default();
        if typed.is_empty() {
            self.settings.provider_paths.remove(id);
        } else {
            self.settings.provider_paths.insert(id.to_owned(), typed);
        }
        self.look_for_agents(false);
    }

    /// Asks agents about their sign-in and models: all of them, or `only` these.
    pub(crate) fn ask_agents(&mut self, only: Option<&[&'static str]>) {
        self.probe_sign_ins(only);
        self.probe_models(only);
    }

    /// Asks agents that can list their models without a session (Antigravity's `agy models`,
    /// OpenCode's `opencode models`), off the UI thread, so the model menu lists them before a
    /// chat starts one.
    fn probe_models(&mut self, only: Option<&[&'static str]>) {
        let due: Vec<(&'static str, PathBuf)> = self
            .providers
            .iter()
            .filter(|p| p.enabled && only.is_none_or(|only| only.contains(&p.id)))
            .filter_map(|p| Some((p.id, p.path.clone()?)))
            .filter(|(id, _)| match *id {
                "claude" | "codex" | "opencode" | "muse" => {
                    !self.model_probes.contains_key(id)
                        && self.acp_probed.get(id).is_none_or(|at| at.elapsed() > Duration::from_secs(600))
                }
                "antigravity" | "pi" => true,
                _ => false,
            })
            .collect();
        self.probe_acp(only);
        for (id, bin) in due {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let probe_id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.model_probes.insert(id, probe_id);
            self.acp_probed.insert(id, Instant::now());
            let vars = self.provider_vars(id);
            let focus =
                (self.selected_model_provider.as_deref() == Some(id)).then(|| self.selected_model.clone()).flatten();
            self.spawn_job(move || {
                let configured: Vec<_> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                let read = |env: &[(&str, &str)]| {
                    run_with(&bin, &["models"], env)
                        .map(|(_, out, _)| crate::agent::models::parse_cli_models(&out, id))
                        .filter(|m| !m.is_empty())
                };
                let models = if matches!(id, "claude" | "codex" | "muse") {
                    let mut models = crate::agent::command_probe::catalog(id, &bin, &vars);
                    // Codex's session list leaves out how much context each model holds.
                    if let Some(models) = models.as_mut().filter(|_| id == "codex") {
                        let sizes = run_with(&bin, &["debug", "models"], &configured)
                            .map(|(_, out, _)| crate::agent::models::parse_codex_cache(out.as_bytes()))
                            .unwrap_or_default();
                        for m in models {
                            m.context_max = sizes.iter().find(|s| s.id == m.id).and_then(|s| s.context_max);
                        }
                    }
                    models
                } else if id == "opencode" {
                    match crate::agent::acp_probe::run_for_model(
                        id,
                        &bin,
                        &["acp"],
                        &vars,
                        probe_path(&bin),
                        crate::agent::acp_probe::TIMEOUT,
                        focus.as_deref(),
                    ) {
                        crate::agent::acp_probe::Probe::Ready(models) if !models.is_empty() => Some(models),
                        _ => read(&configured),
                    }
                } else if id == "pi" {
                    probe(
                        &bin,
                        &["--mode", "rpc", "--no-session", "--no-extensions", "--no-mcp"],
                        &configured,
                        Some("{\"type\":\"get_available_models\"}\n"),
                    )
                    .and_then(|(_, out, _)| {
                        out.lines()
                            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                            .find(|v| v["command"] == "get_available_models" && v["success"] == true)
                    })
                    .map(|v| crate::agent::pi::catalog(&v))
                } else {
                    read(&configured)
                }
                .or_else(|| {
                    // A newer OpenCode's data can't be read by an older CLI; what it offers by
                    // default (its free models) still lists from a clean folder.
                    if id != "opencode" {
                        return None;
                    }
                    let dir = std::env::temp_dir().join("molly-opencode-probe");
                    let owned = [
                        ("XDG_DATA_HOME", dir.join("data")),
                        ("XDG_CONFIG_HOME", dir.join("config")),
                        ("XDG_CACHE_HOME", dir.join("cache")),
                    ]
                    .map(|(k, v)| (k, v.to_string_lossy().into_owned()));
                    let env: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (*k, v.as_str())).collect();
                    read(&env)
                });
                Box::new(move |s: &mut Molly| {
                    if s.model_probes.get(id) != Some(&probe_id) {
                        return;
                    }
                    s.model_probes.remove(id);
                    if s.provider_bin(id).as_ref() != Some(&bin) || s.provider_vars(id) != vars {
                        return s.ask_moved_agent(id);
                    }
                    if let Some(models) = models {
                        s.set_agent_models(id, models);
                        if id == "claude" {
                            s.probe_context_sizes(bin, vars);
                        }
                    } else {
                        s.acp_probed.remove(id);
                        s.model_probe_failures.insert(id);
                    }
                })
            });
        }
    }

    /// The answer that came was another program's: the agent is somewhere else now, as when the
    /// login `PATH` is read while the one Molly started with is being asked. Asks the one it is.
    fn ask_moved_agent(&mut self, id: &'static str) {
        self.acp_probed.remove(id);
        self.probe_models(Some(&[id]));
    }

    /// Asks Claude Code how much context each model holds, once per launch or for a model not
    /// yet known, so the model menu offers only limits that work. It takes some seconds, so the
    /// list itself doesn't wait for it.
    fn probe_context_sizes(&mut self, bin: PathBuf, vars: Vec<(String, String)>) {
        let ids: Vec<String> = self
            .models
            .iter()
            .filter(|m| m.provider == "claude" && (m.context_max.is_none() || !self.context_asked.contains(&m.id)))
            .map(|m| m.id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        self.context_asked.extend(ids.iter().cloned());
        self.spawn_job(move || {
            let sizes = crate::agent::command_probe::claude_context_sizes(&bin, &vars, &ids);
            Box::new(move |s: &mut Molly| {
                if s.provider_bin("claude").as_ref() != Some(&bin) || s.provider_vars("claude") != vars {
                    return;
                }
                for m in s.models.iter_mut().filter(|m| m.provider == "claude") {
                    match &sizes {
                        Some(sizes) => {
                            if let Some((_, n)) = sizes.iter().find(|(id, _)| *id == m.id) {
                                m.context_max = Some(*n);
                            }
                        }
                        None => m.context_max = None,
                    }
                }
            })
        });
    }

    /// Asks ACP agents with no model command of their own (Grok Build, Kiro, Copilot, …) to open a
    /// scratch session, off the UI thread: that proves the sign-in and reads their models, so
    /// the model menu lists a ready agent with its models and leaves a signed-out one out.
    /// Each agent is asked again after ten minutes, or when it has nothing to show yet.
    fn probe_acp(&mut self, only: Option<&[&'static str]>) {
        const FRESH: std::time::Duration = std::time::Duration::from_secs(600);
        let due: Vec<(&'static str, PathBuf, &'static [&'static str])> = self
            .providers
            .iter()
            .filter(|p| p.enabled && probed_over_acp(p.id) && only.is_none_or(|only| only.contains(&p.id)))
            .filter_map(|p| Some((p.id, p.path.clone()?, crate::agent::spec(p.id)?.args_for(p.path.as_ref()?))))
            .filter(|(id, _, _)| !self.model_probes.contains_key(id))
            .filter(|(id, _, _)| {
                let nothing_yet = !self.models_reported.contains(id)
                    || self.agent_auth.get(id).is_none_or(|a| a.signed_in != Some(true));
                nothing_yet || self.acp_probed.get(id).is_none_or(|at| at.elapsed() > FRESH)
            })
            .collect();
        for (id, bin, args) in due {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1 << 40);
            let probe_id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.model_probes.insert(id, probe_id);
            self.acp_probed.insert(id, Instant::now());
            let mut env: Vec<(String, String)> = Vec::new();
            if let Some(account) = self.active_account(id) {
                env.extend(
                    crate::accounts::env_for(id, &account.dir).into_iter().map(|(k, v)| (k.to_string(), v.to_string())),
                );
            }
            let vars = self.settings.provider_env.get(id).cloned().unwrap_or_default();
            env.extend(vars.iter().cloned());
            let focus =
                (self.selected_model_provider.as_deref() == Some(id)).then(|| self.selected_model.clone()).flatten();
            self.spawn_job(move || {
                let outcome = crate::agent::acp_probe::run_for_model(
                    id,
                    &bin,
                    args,
                    &env,
                    probe_path(&bin),
                    crate::agent::acp_probe::TIMEOUT,
                    focus.as_deref(),
                );
                Box::new(move |s: &mut Molly| {
                    if s.model_probes.get(id) != Some(&probe_id) {
                        return;
                    }
                    s.model_probes.remove(id);
                    if s.provider_bin(id).as_ref() != Some(&bin) {
                        return s.ask_moved_agent(id);
                    }
                    use crate::agent::acp_probe::Probe;
                    match outcome {
                        Probe::Ready(models) => {
                            s.agent_auth.insert(id, AgentAuth { signed_in: Some(true), checking: false });
                            s.model_probe_failures.remove(id);
                            if !models.is_empty() {
                                s.set_agent_models(id, models);
                            }
                        }
                        Probe::SignedOut => {
                            s.agent_auth.insert(id, AgentAuth { signed_in: Some(false), checking: false });
                            s.model_probe_failures.remove(id);
                        }
                        Probe::Failed(_) => {
                            s.model_probe_failures.insert(id);
                        }
                    }
                })
            });
        }
    }

    /// Where an agent is installed now. A newly installed one starts turned on, and one that was
    /// turned off is still off when an upgrade puts it back.
    pub(crate) fn place_agent(&mut self, id: &str, path: Option<PathBuf>) {
        let Some(p) = self.providers.iter_mut().find(|p| p.id == id) else { return };
        if path.is_some() {
            if !p.installed && !p.off_when_found {
                p.enabled = true;
            }
            p.off_when_found = false;
        } else {
            p.off_when_found |= p.installed && !p.enabled;
            self.agent_auth.remove(p.id);
        }
        p.installed = path.is_some();
        p.path = path;
    }

    /// Looks for each agent with `find`, here and now.
    #[cfg(test)]
    pub(crate) fn rescan_agents(&mut self, find: impl Fn(&str) -> Option<PathBuf>) {
        let found: Vec<_> =
            self.providers.iter().map(|p| (p.id, self.custom_bin(p.id).or_else(|| find(p.binary)))).collect();
        for (id, path) in found {
            self.place_agent(id, path);
        }
    }

    /// Asks agents whether they're signed in, off the UI thread. Runs at launch, from "Check
    /// again" and whenever Providers is on screen, so Settings can say "Signed out" before a
    /// chat ever needs the agent. An agent already signed in is still rechecked: a sign-out in
    /// its own CLI should show.
    fn probe_sign_ins(&mut self, only: Option<&[&'static str]>) {
        let due: Vec<(&'static str, PathBuf, &'static [&'static str])> = self
            .providers
            .iter()
            .filter(|p| p.enabled && only.is_none_or(|only| only.contains(&p.id)))
            .filter_map(|p| Some((p.id, p.path.clone()?, auth_commands(p.id)?.0?)))
            .filter(|(id, _, _)| !self.agent_auth.get(id).is_some_and(|a| a.checking))
            .collect();
        for (id, bin, args) in due {
            self.agent_auth.entry(id).or_default().checking = true;
            let turn = self.sign_in_checks.entry(id).or_default();
            *turn += 1;
            let turn = *turn;
            let vars = self.provider_vars(id);
            let account_id = self.settings.active_account.get(id).cloned();
            self.spawn_job(move || {
                let env: Vec<_> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                let answer = run_with(&bin, args, &env);
                let (signed_in, account) = match answer {
                    Some((code, out, err)) => (parse_status(code, &out, &err), account_name(&out, &err)),
                    None => (None, None),
                };
                Box::new(move |s: &mut Molly| {
                    // A later check has the newer answer.
                    if s.settings.active_account.get(id) != account_id.as_ref()
                        || s.sign_in_checks.get(id) != Some(&turn)
                    {
                        return;
                    }
                    let a = s.agent_auth.entry(id).or_default();
                    a.checking = false;
                    a.signed_in = signed_in;
                    match account.filter(|_| signed_in == Some(true)) {
                        Some(name) => {
                            s.agent_accounts.insert(id, name);
                        }
                        None => {
                            s.agent_accounts.remove(id);
                        }
                    }
                })
            });
        }
    }

    /// Runs the agent's own sign-in in a new Terminal tab beside the landing.
    pub fn sign_in_agent(&mut self, id: &str) {
        if let Some((_, login)) = auth_commands(id) {
            if self.run_agent_command(id, login) {
                self.agent_signs_here(id, true);
            }
        } else if let Some(spec) = crate::agent::spec(id) {
            self.leave_settings();
            self.start_new_chat();
            self.choose_model(&format!("{}:default", spec.id));
            self.notify("Send a message to start sign-in with this agent.");
        }
    }

    /// Typing a command is not proof of sign-out. The next status probe owns the result.
    pub fn logout_agent(&mut self, id: &str) {
        let Some(logout) = logout_command(id) else { return };
        if self.run_agent_command(id, logout) {
            self.agent_signs_here(id, false);
        }
    }

    /// Runs `<agent binary> <args>` in a new Terminal tab.
    fn run_agent_command(&mut self, id: &str, args: &[&str]) -> bool {
        let Some(bin) = self.providers.iter().find(|p| p.id == id).and_then(|p| p.path.clone()) else {
            return false;
        };
        // The command runs as the account in use, so its sign-in lands in that folder.
        let vars = self.active_account(id).map_or_else(Vec::new, |account| crate::accounts::env_for(id, &account.dir));
        // Signing in has nothing to do with the folder in view, which may not be trusted yet.
        let elsewhere = self.terminal_cwd().is_some_and(|folder| !self.trust.covers(Path::new(&folder)));
        #[cfg(windows)]
        {
            let program = windows_agent_command(&bin, args, &vars);
            self.run_beside_chat(if elsewhere { crate::accounts::from_home(program, true) } else { program })
        }
        #[cfg(not(windows))]
        {
            let env: String = vars.iter().map(|(k, v)| format!("{k}={} ", shell_word(Path::new(v)))).collect();
            let home = if elsewhere { "cd; " } else { "" };
            self.run_in_new_terminal(format!("{home}{env}{} {}\r", shell_word(&bin), args.join(" ")))
        }
    }

    pub fn turn_on_agent(&mut self, id: &str) {
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == id) {
            p.enabled = true;
        }
        self.check_agents();
    }
}

fn action(key: String, label: &'static str, a11y: String, k: &Kit, mc: &theme::MollyColors) -> El {
    crate::overlays::dialogs::quiet_shell(key, a11y, mc)
        .hover(mc.hover)
        .press(mc.press)
        .child(text(label).font(k.ty.ui).color(k.c.text_base))
}

/// How an agent's state reads, here and in Settings › Agents (one word per state).
pub fn status_label(state: AgentState) -> &'static str {
    match state {
        AgentState::NotInstalled => "Not installed",
        AgentState::Off => "Turned off",
        AgentState::Checking => "Checking",
        AgentState::SignedOut => "Signed out",
        AgentState::Ready => "Ready",
    }
}

/// The first step for an agent that isn't here: installing it, or the guide that says how.
pub(super) struct Install {
    pub word: &'static str,
    pub said: String,
    pub help: String,
    /// It opens in the browser.
    pub outside: bool,
    /// It's on its way, or it failed.
    pub going: bool,
    pub press: Box<dyn Fn(&mut Molly, &mut rune::Tx)>,
}

/// None for an agent with nothing to install, which starts from a program of yours.
pub(super) fn install(s: &Molly, p: &ProviderInfo) -> Option<Install> {
    let id = p.id;
    let again = move |s: &mut Molly, _: &mut rune::Tx| s.install_agent(id);
    if let Some(going) = s.install_of(id) {
        return Some(match (&going.stage, going.terminal) {
            (crate::onboarding::Stage::Failed(why), _) => Install {
                word: "Try again",
                said: format!("Couldn’t install {}. {why} Try again", p.name),
                help: format!("Couldn’t install it. {why}"),
                outside: false,
                going: true,
                press: Box::new(again),
            },
            (_, terminal) => Install {
                word: "Installing",
                said: format!("Installing {}", p.name),
                help: if terminal.is_some() { "Show terminal".into() } else { String::new() },
                outside: false,
                going: true,
                press: Box::new(move |s, _| {
                    if let Some(terminal) = terminal {
                        s.show_shell_beside_chat(terminal)
                    }
                }),
            },
        });
    }
    let url = installer::guide(id)?;
    Some(match installer::command(id, cfg!(windows)) {
        Some(command) => Install {
            word: "Install",
            said: format!("Install {}", p.name),
            help: format!("Runs {command}"),
            outside: false,
            going: false,
            press: Box::new(again),
        },
        None => Install {
            word: "Open guide",
            said: format!("Open the {} installation guide", p.name),
            help: String::new(),
            outside: true,
            going: false,
            press: Box::new(move |s, tx| open_guide(s, tx, id, url)),
        },
    })
}

/// The one next step of an agent that's here (Turn on, Sign in or Sign out), keyed `{prefix}-{id}-…`.
pub fn next_step(prefix: &str, p: &ProviderInfo, state: AgentState, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let id = p.id;
    let step =
        |suffix: &str, label: &'static str, name: String| action(format!("{prefix}-{id}-{suffix}"), label, name, k, mc);
    match state {
        AgentState::Off => Some(
            step("turn-on", "Turn on", format!("Turn on {}", p.name))
                .on_press(move |s: &mut Molly| s.turn_on_agent(id)),
        ),
        AgentState::SignedOut => {
            let (label, name) = if auth_commands(id).is_some() {
                ("Sign in", format!("Sign in to {}", p.name))
            } else {
                ("Start chat", format!("Start chat with {} to sign in", p.name))
            };
            Some(step("sign-in", label, name).on_press(move |s: &mut Molly| s.sign_in_agent(id)))
        }
        AgentState::Ready => logout_command(id).map(|_| {
            action(format!("{prefix}-{id}-sign-out"), "Sign out", format!("Sign out of {}", p.name), k, mc)
                .on_press(move |s: &mut Molly| s.logout_agent(id))
        }),
        // One that isn't here starts with [`install`].
        AgentState::NotInstalled | AgentState::Checking => None,
    }
}

fn open_guide(s: &mut Molly, tx: &mut rune::Tx, id: &str, url: &str) {
    if tx.open_url(url).is_err() {
        s.notify(format!("Couldn’t open the {} guide. Open {url} in your browser.", crate::agent::provider_name(id)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::hermetic;

    #[cfg(unix)]
    #[test]
    fn a_probe_times_out_when_a_helper_keeps_its_pipes_open() {
        let result = probe_with_timeout(
            Path::new("/bin/sh"),
            &["-c", "sleep 1 & printf 'ready'"],
            &[],
            None,
            Duration::from_millis(250),
        );
        assert_eq!(result, None);
    }

    /// The model menu lists an agent only once it's on, installed and signed in, with the
    /// models it already reported; nothing waits on a first message.
    #[test]
    fn the_model_menu_lists_only_agents_that_are_signed_in_with_their_models() {
        use crate::agent::models::ModelOption;
        let mut s = hermetic();
        for id in ["claude", "cursor", "kiro"] {
            let p = s.providers.iter_mut().find(|p| p.id == id).unwrap();
            p.path = Some(PathBuf::from(format!("/nonexistent/{id}")));
            p.installed = true;
            p.enabled = true;
        }
        let listed = |s: &Molly| -> Vec<&'static str> {
            let mut out: Vec<&'static str> = Vec::new();
            for m in s.picker_models() {
                if !out.contains(&m.provider) {
                    out.push(m.provider);
                }
            }
            out
        };
        let real = |id: &str| ModelOption {
            id: format!("{id}-fast"),
            name: "Fast".into(),
            provider: crate::agent::spec(id).unwrap().id,
            ..Default::default()
        };

        // Nothing is known about Grok Build or Kiro yet: they stay out, not a dead-end "Default model".
        assert!(!listed(&s).contains(&"cursor") && !listed(&s).contains(&"kiro"));
        assert!(listed(&s).contains(&"claude"), "an agent with its own list is there from the first frame");

        // Grok Build answered signed in, with models.
        s.set_agent_models("cursor", vec![real("cursor")]);
        s.agent_auth.insert("cursor", AgentAuth { signed_in: Some(true), checking: false });
        assert!(listed(&s).contains(&"cursor"));
        assert!(s.picker_models().iter().any(|m| m.id == "cursor-fast"), "its models, already fetched");

        // Signed out: gone, models and all.
        s.agent_auth.insert("cursor", AgentAuth { signed_in: Some(false), checking: false });
        assert!(!listed(&s).contains(&"cursor"));

        // Kiro is signed in but has no model setting: it appears with its default model.
        s.agent_auth.insert("kiro", AgentAuth { signed_in: Some(true), checking: false });
        assert!(listed(&s).contains(&"kiro"));
        // ...unless asking it failed.
        s.model_probe_failures.insert("kiro");
        assert!(!listed(&s).contains(&"kiro"));
        // A chat already on a signed-out agent keeps it, so its sign-in is one tap away.
        s.threads.push(crate::thread::Thread::new(7, "On cursor".into(), None));
        s.threads[0].provider = "cursor".into();
        s.active_thread = Some(7);
        assert!(listed(&s).contains(&"cursor"));
    }

    /// OpenCode is asked with a command of its own, Kiro over ACP.
    #[cfg(unix)]
    #[test]
    fn an_agent_that_moves_while_its_asked_is_asked_again_where_it_is() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("molly-moved-agent-{}", std::process::id()));
        let program = |name: &str, model: &str| {
            let session = format!(
                r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s","models":{{"currentModelId":"{model}","availableModels":[{{"modelId":"{model}","name":"{model}"}}]}}}}}}"#
            );
            let path = dir.join(name);
            std::fs::write(&path, format!(
                "#!/bin/sh\nif [ \"$1\" = models ]; then echo {model}; exit; fi\n\
                 read -r line; echo '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":1,\"agentCapabilities\":{{}},\"authMethods\":[]}}}}'\n\
                 read -r line; echo '{session}'\n"
            )).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        std::fs::create_dir_all(&dir).unwrap();
        let (before, after) = (program("before", "test/before"), program("after", "test/after"));
        for id in ["opencode", "kiro"] {
            let mut s = hermetic();
            s.models.retain(|m| m.provider != id);
            s.place_agent(id, Some(before.clone()));
            s.defer_jobs();
            s.probe_models(Some(&[id]));
            s.place_agent(id, Some(after.clone()));
            s.finish_first_job();
            assert!(!s.models_reported.contains(id), "{id}: the old one's models aren't the new one's");
            s.finish_jobs();
            let listed: Vec<&str> =
                s.models.iter().filter(|m| m.provider == id && !m.auto).map(|m| m.id.as_str()).collect();
            assert_eq!(listed, ["test/after"], "{id}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rescan_finds_new_agents_and_keeps_choices() {
        let mut s = hermetic();
        s.agent_auth.insert("codex", AgentAuth { signed_in: Some(false), checking: false });
        s.rescan_agents(|bin| (bin == "claude").then(|| PathBuf::from("/x/claude")));
        let claude = s.providers.iter().find(|p| p.id == "claude").unwrap();
        assert!(claude.installed && claude.enabled, "a newly installed agent starts on");
        assert!(!s.agent_auth.contains_key("codex"), "a removed agent forgets its sign-in");
        assert_eq!(s.missing_agent(None), None);

        s.providers.iter_mut().find(|p| p.id == "claude").unwrap().enabled = false;
        s.rescan_agents(|bin| (bin == "claude").then(|| PathBuf::from("/x/claude")));
        assert!(!s.providers.iter().find(|p| p.id == "claude").unwrap().enabled, "turned off stays off");
        assert_eq!(s.missing_agent(None), Some(crate::onboarding::sheet::Missing::Any));

        // Turned off in an earlier run, and found only once the login shell's `PATH` is read.
        let codex = s.providers.iter_mut().find(|p| p.id == "codex").unwrap();
        (codex.enabled, codex.off_when_found) = (false, true);
        s.rescan_agents(|bin| matches!(bin, "claude" | "codex").then(|| PathBuf::from(format!("/x/{bin}"))));
        let codex = s.providers.iter().find(|p| p.id == "codex").unwrap();
        assert!(codex.installed && !codex.enabled && !codex.off_when_found, "turned off stays off once found");
    }

    /// Claude Code installed and turned on, its sign-in in `auth`.
    fn claude_installed(auth: AgentAuth) -> Molly {
        let mut s = hermetic();
        let p = s.providers.iter_mut().find(|p| p.id == "claude").unwrap();
        (p.path, p.installed, p.enabled) = (Some(PathBuf::from("/x/claude")), true, true);
        s.agent_auth.insert("claude", auth);
        s
    }

    #[test]
    fn sign_in_answers_carry_over_to_the_next_launch() {
        let root = std::env::temp_dir().join(format!("molly-sign-ins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut s = claude_installed(AgentAuth { signed_in: Some(false), checking: false });
        s.agent_auth.insert("codex", AgentAuth { signed_in: None, checking: true });
        let (store, _) = crate::store::Store::open_at(root.clone());
        s.store = Some(store);
        s.persist_now();
        s.store.take().unwrap().flush();

        let (_, loaded) = crate::store::Store::open_at(root.clone());
        let mut next = claude_installed(AgentAuth::default());
        next.agent_auth.clear();
        next.apply_workspace(loaded);
        assert_eq!(next.agent_auth.get("claude"), Some(&AgentAuth { signed_in: Some(false), checking: false }));
        assert!(!next.agent_auth.contains_key("codex"), "no answer, nothing kept");
        // The next launch's check starts from the saved answer, so the box asks for an agent at once.
        next.agent_auth.get_mut("claude").unwrap().checking = true;
        assert_eq!(next.missing_agent(None), Some(crate::onboarding::sheet::Missing::Any));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn signing_out_leaves_account_state_to_the_next_status_probe() {
        let mut s = crate::tests::hermetic();
        if let Some(p) = s.providers.iter_mut().find(|p| p.id == "antigravity") {
            p.path = Some(PathBuf::from("/usr/local/bin/agy"));
            p.installed = true;
            p.enabled = true;
        }
        s.agent_auth.insert("antigravity", AgentAuth { signed_in: Some(true), checking: false });
        s.logout_agent("antigravity");
        assert_eq!(s.agent_auth.get("antigravity").and_then(|a| a.signed_in), Some(true));
        assert!(
            s.rail.is_open() && s.rail_tab == crate::state::RailTab::Terminal && s.toast.is_none(),
            "the command runs in a terminal tab, which says how it went"
        );
        // An agent with no known sign-out command is left alone.
        s.logout_agent("claude");
        assert_eq!(s.agent_auth.get("claude").and_then(|a| a.signed_in), None);
    }

    #[test]
    fn a_status_command_names_the_account() {
        assert_eq!(
            account_name(r#"{"loggedIn":true,"email":"work@example.com"}"#, ""),
            Some("work@example.com".into())
        );
        assert_eq!(account_name("Signed in as me@example.com (Google OAuth)\n", ""), Some("me@example.com".to_owned()));
        assert_eq!(account_name("", "Logged in as chloe."), Some("chloe".to_owned()));
        assert_eq!(account_name("not signed in", ""), None);
    }

    #[test]
    fn status_commands_read_signed_in_and_out() {
        assert_eq!(parse_status(Some(0), r#"{"loggedIn": true, "authMethod": "claude.ai"}"#, ""), Some(true));
        assert_eq!(parse_status(Some(1), r#"{"loggedIn": false}"#, ""), Some(false));
        assert_eq!(parse_status(Some(0), "Logged in using ChatGPT", ""), Some(true));
        assert_eq!(parse_status(Some(1), "", "Not logged in"), Some(false));
        assert_eq!(parse_status(Some(2), "", "error: unrecognized subcommand 'status'"), None);
        assert_eq!(parse_status(Some(1), "", "boom"), None);
        assert_eq!(shell_word(Path::new("/Users/a b/.local/bin/claude")), "'/Users/a b/.local/bin/claude'");
    }

    #[cfg(windows)]
    #[test]
    fn setup_executes_the_agent_command_in_cmd_with_spaced_paths() {
        use std::os::windows::process::CommandExt;
        let dir = std::env::temp_dir().join(format!("molly-setup-command-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("agent login.cmd");
        std::fs::write(&bin, "@echo off\r\nif not \"%CLAUDE_CONFIG_DIR%\"==\"C:\\offline account\" exit /b 3\r\nif not \"%*\"==\"auth login\" exit /b 4\r\nexit /b 42\r\n").unwrap();
        let (program, args) =
            windows_agent_command(&bin, &["auth", "login"], &[("CLAUDE_CONFIG_DIR", "C:\\offline account".into())]);
        let status = crate::desktop::command(program).raw_arg(args.join(" ")).status().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(status.code(), Some(42));
    }
}
