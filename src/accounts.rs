//! Accounts for the agents: an agent's sign-in lives in its config folder, so pointing it at
//! another folder gives a second account (an API key beside a subscription, or two sign-ins).
//! Only commit a new profile after its provider has finished signing in.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::state::{Account, Gone, JustNow, Molly, Overlay, RailTab, Route, SettingsSection};
use crate::thread::Thread;

#[derive(Default)]
pub struct Form {
    pub open: bool,
    pub name: rune::TextEdit,
    pub key: rune::TextEdit,
    pub using_key: bool,
    pub error: Option<&'static str>,
}

pub struct Login {
    pub provider: &'static str,
    pub account: Account,
    pub terminal: Option<u64>,
    /// What was typed for it, without the key.
    form: Form,
    previous: Option<String>,
    rail: Option<RailTab>,
}

// A shell or provider-wide key must not override a separately billed profile.
fn overrides(provider: &str) -> &'static [&'static str] {
    match provider {
        "claude" => &["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_BASE_URL"],
        "codex" => &["OPENAI_API_KEY", "CODEX_API_KEY", "OPENAI_BASE_URL"],
        "opencode" => &["OPENCODE_AUTH_CONTENT", "OPENCODE_API_KEY", "ANTHROPIC_API_KEY", "OPENAI_API_KEY"],
        _ => &[],
    }
}

/// The terminal command that runs `bin args` without the `unset` variables and with `set`:
/// through `env` on macOS and Linux, through `cmd.exe` (which has no `env`) on `windows`.
pub(crate) fn login_command(
    unset: &[&str],
    set: &[(String, String)],
    bin: &Path,
    args: &[&str],
    windows: bool,
) -> (String, Vec<String>) {
    if windows {
        // `set "K="` clears K; `&` goes on even where it wasn't set. `/s` strips the outer quotes,
        // and the terminal passes the line to cmd as written.
        let mut line: String = unset.iter().map(|k| format!("set \"{k}=\" 2>nul & ")).collect();
        line.extend(set.iter().map(|(k, v)| format!("set \"{k}={v}\" & ")));
        line.push_str(&format!("\"{}\"", bin.display()));
        line.extend(args.iter().map(|a| format!(" {a}")));
        return ("cmd.exe".to_owned(), vec!["/d".into(), "/s".into(), "/c".into(), format!("\"{line}\"")]);
    }
    let mut argv: Vec<String> = unset.iter().flat_map(|k| ["-u".to_owned(), (*k).to_owned()]).collect();
    argv.extend(set.iter().map(|(k, v)| format!("{k}={v}")));
    argv.push(bin.to_string_lossy().into_owned());
    argv.extend(args.iter().map(|a| (*a).to_owned()));
    ("/usr/bin/env".to_owned(), argv)
}

/// The same program, started in the home folder whatever its terminal shows. Signing in has nothing
/// to do with the project in view.
pub(crate) fn from_home((program, mut args): (String, Vec<String>), windows: bool) -> (String, Vec<String>) {
    if windows {
        // `login_command` ends with the whole line in quotes.
        if let Some(line) = args.last_mut().filter(|line| line.starts_with('"')) {
            line.insert_str(1, "cd /d \"%USERPROFILE%\" & ");
        }
        return (program, args);
    }
    let mut argv = vec!["-c".to_owned(), "cd || cd /\nexec \"$0\" \"$@\"".to_owned(), program];
    argv.extend(args);
    ("/bin/sh".to_owned(), argv)
}

pub fn isolate(cmd: &mut std::process::Command, provider: &str) {
    for key in overrides(provider) {
        cmd.env_remove(key);
    }
}

fn create_profile(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir.parent().expect("accounts directory"))?;
    builder.recursive(false).create(dir)
}

fn save_key(provider: &str, bin: &Path, account: &Account, key: &str) -> bool {
    if provider == "codex" {
        // Codex owns credential storage. Never put the key in an argument or terminal.
        return crate::pages::welcome::probe(
            bin,
            &["login", "--with-api-key"],
            &[("CODEX_HOME", &account.dir)],
            Some(key),
        )
        .is_some_and(|(code, _, _)| code == Some(0));
    }
    #[cfg(target_os = "macos")]
    if provider == "claude" {
        // Claude's supported helper retrieves the key on demand. Only the
        // generated profile ID, never the user's label or key, enters the command.
        let helper = format!("/usr/bin/security find-generic-password -s Molly.Claude -a {} -w", account.id);
        let config = serde_json::json!({ "apiKeyHelper": helper });
        return std::fs::write(Path::new(&account.dir).join("settings.json"), config.to_string()).is_ok()
            && security_framework::passwords::set_generic_password("Molly.Claude", &account.id, key.as_bytes())
                .is_ok();
    }
    false
}

/// The environment that points an agent at a config folder, when its CLI names one.
pub fn env_for(provider: &str, dir: &str) -> Vec<(&'static str, String)> {
    match provider {
        "claude" => vec![("CLAUDE_CONFIG_DIR", dir.to_owned())],
        "codex" => vec![("CODEX_HOME", dir.to_owned())],
        // OpenCode keeps its data, config and cache under the XDG homes.
        "opencode" => vec![
            ("XDG_DATA_HOME", format!("{dir}/data")),
            ("XDG_CONFIG_HOME", format!("{dir}/config")),
            ("XDG_CACHE_HOME", format!("{dir}/cache")),
        ],
        // Antigravity and Copilot don't document a config folder Molly can point them at.
        _ => Vec::new(),
    }
}

/// Whether an agent can run a second account this way.
pub fn supports(provider: &str) -> bool {
    !env_for(provider, "/account").is_empty()
}

/// What a chat keeps a session under: its agent, and which added account of it. A session lives
/// in its account's folder, so no other account can open it.
pub fn session_key(provider: &str, account: Option<&str>) -> String {
    match account.filter(|id| !id.is_empty()) {
        Some(id) => format!("{provider}@{id}"),
        None => provider.to_owned(),
    }
}

/// The agent a session key belongs to.
pub fn key_provider(key: &str) -> &str {
    key.split_once('@').map_or(key, |(provider, _)| provider)
}

impl Molly {
    /// The accounts of an agent, in the order they were added.
    pub fn accounts_of(&self, provider: &str) -> &[crate::state::Account] {
        self.settings.provider_accounts.get(provider).map(Vec::as_slice).unwrap_or_default()
    }

    /// The account new chats run as: the chosen one, else none (the CLI's own default).
    pub fn active_account(&self, provider: &str) -> Option<&crate::state::Account> {
        let id = self.settings.active_account.get(provider)?;
        self.accounts_of(provider).iter().find(|a| &a.id == id)
    }

    /// The account a chat runs as: its own, else the one new chats use.
    pub fn thread_account(&self, t: &Thread) -> Option<&Account> {
        match &t.account {
            Some(id) => self.accounts_of(&t.provider).iter().find(|a| a.id == *id),
            None => self.active_account(&t.provider),
        }
    }

    /// What `t` keeps its session under now.
    pub fn thread_key(&self, t: &Thread) -> String {
        session_key(&t.provider, self.thread_account(t).map(|a| a.id.as_str()))
    }

    /// An account's number beside its agent's mark: 1 is the agent's own sign-in, then the added
    /// ones in order. An agent with only its own sign-in has none.
    pub fn account_number(&self, provider: &str, account: Option<&Account>) -> Option<usize> {
        let all = self.accounts_of(provider);
        if all.is_empty() {
            return None;
        }
        Some(account.and_then(|a| all.iter().position(|b| a.id == b.id)).map_or(1, |i| i + 2))
    }

    /// The account with that number (`None`: the agent's own sign-in).
    pub fn numbered_account(&self, provider: &str, number: usize) -> Option<&Account> {
        self.accounts_of(provider).get(number.checked_sub(2)?)
    }

    pub fn account_name(&self, provider: &str, number: usize) -> &str {
        self.numbered_account(provider, number).map_or("Default", |a| &a.label)
    }

    pub fn provider_vars(&self, provider: &str) -> Vec<(String, String)> {
        self.account_vars(provider, self.active_account(provider))
    }

    pub fn account_vars(&self, provider: &str, account: Option<&Account>) -> Vec<(String, String)> {
        let mut vars = self.settings.provider_env.get(provider).cloned().unwrap_or_default();
        if let Some(a) = account {
            vars.retain(|(name, _)| !overrides(provider).contains(&name.as_str()));
            vars.extend(env_for(provider, &a.dir).into_iter().map(|(k, v)| (k.to_owned(), v)));
        }
        vars
    }

    pub fn open_account_form(&mut self, provider: &'static str) {
        self.account_form = Form { open: true, ..Default::default() };
        self.overlay = Some(Overlay::AddAccount(provider));
        self.pending_focus = Some("account-label");
    }

    pub fn link_account(&mut self, provider: &'static str, path: &Path) {
        let dir = path.to_string_lossy().into_owned();
        if self.accounts_of(provider).iter().any(|a| a.dir == dir) {
            self.account_form.error = Some("This folder is already connected.");
            return;
        }
        let label = self.account_form.name.text.trim();
        let label =
            if label.is_empty() { path.file_name().and_then(|s| s.to_str()).unwrap_or("Account") } else { label };
        let account = Account { id: format!("{provider}-{}", uuid::Uuid::now_v7()), label: label.to_owned(), dir };
        self.overlay = None;
        let added = self.connect_account(provider, account, true);
        self.say(added);
    }

    pub fn start_account_login(&mut self, provider: &'static str, console: bool) {
        if self.account_login.is_some() {
            return;
        }
        let Some(bin) = self.provider_bin(provider) else {
            self.account_form.error = Some("Install this agent and turn it on first.");
            return;
        };
        let Some(root) = self.store.as_ref().map(|store| store.root().to_owned()) else {
            self.account_form.error = Some("Molly can’t save accounts right now. See Settings › General.");
            return;
        };
        let input = self.account_form.key.text.trim();
        if self.account_form.using_key && (input.is_empty() || input.contains(char::is_whitespace)) {
            self.account_form.error = Some("Enter an API key without spaces.");
            return;
        }
        let key = self.account_form.using_key.then(|| rune::SecretString::from(input));
        let id = format!("{provider}-{}", uuid::Uuid::now_v7());
        let dir = root.join("accounts").join(&id);
        let name = self.account_form.name.text.trim();
        let label = if name.is_empty() {
            let kind = if key.is_some() {
                "API key"
            } else if console {
                "Console"
            } else {
                "Account"
            };
            (1..)
                .map(|n| format!("{kind} {n}"))
                .find(|label| !self.accounts_of(provider).iter().any(|a| a.label == *label))
                .unwrap()
        } else {
            name.to_owned()
        };
        let account = Account { id, label, dir: dir.to_string_lossy().into_owned() };
        let form = Form { key: Default::default(), ..std::mem::take(&mut self.account_form) };
        self.account_login = Some(Login {
            provider,
            account: account.clone(),
            terminal: None,
            form,
            previous: self.settings.active_account.get(provider).cloned(),
            rail: self.rail.is_open().then_some(self.rail_tab),
        });
        self.overlay = None;
        let using_key = key.is_some();
        if !self.try_spawn_job(move || {
            let created = create_profile(&dir).is_ok();
            let saved =
                created && key.is_some_and(|k| k.expose_secret(|value| save_key(provider, &bin, &account, value)));
            Box::new(move |s| {
                if !created || using_key {
                    s.complete_account(saved);
                } else {
                    s.launch_account_login(bin, console);
                }
            })
        }) {
            self.complete_account(false);
        }
    }

    fn launch_account_login(&mut self, bin: PathBuf, console: bool) {
        let Some(login) = &self.account_login else { return };
        let provider = login.provider;
        let args: &[&str] = match provider {
            "claude" if console => &["auth", "login", "--console"],
            "claude" | "opencode" => &["auth", "login"],
            "codex" => &["login"],
            _ => return self.complete_account(false),
        };
        // Run the CLI itself as the PTY's foreground process. Its exit, not
        // opening the browser or printing a URL, completes the login.
        let mut set: Vec<(String, String)> =
            env_for(provider, &login.account.dir).into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        set.push(("PATH".to_owned(), crate::pages::welcome::probe_path(&bin).to_string_lossy().into_owned()));
        let program = from_home(login_command(overrides(provider), &set, &bin, args, cfg!(windows)), cfg!(windows));
        let Some(id) = self.open_terminal_tab(Some(program)).map(|sh| sh.id) else {
            return self.complete_account(false);
        };
        self.account_login.as_mut().unwrap().terminal = Some(id);
        if matches!(self.route, Route::Settings(_)) {
            self.leave_settings();
        }
        self.route = Route::Chat;
        if !self.rail.is_open() {
            self.rail.toggle();
        }
        self.rail_tab = RailTab::Terminal;
        self.pending_focus = Some("terminal-screen");
    }

    pub fn finish_account_login(&mut self, id: u64, success: bool) {
        self.finish_step_login(id, success);
        if self.account_login.as_ref().is_some_and(|login| login.terminal == Some(id)) {
            self.complete_account(success);
        }
    }

    fn complete_account(&mut self, success: bool) {
        let Some(login) = self.account_login.take() else { return };
        if success {
            let visible = self.terminal_shown()
                && login.terminal.is_some_and(|id| self.visible_shell().is_some_and(|sh| sh.id == id));
            if let Some(id) = login.terminal {
                self.close_terminal(id);
            }
            let activate = self.settings.active_account.get(login.provider) == login.previous.as_ref();
            let added = self.connect_account(login.provider, login.account, activate);
            if !visible {
                // In Settings its row says so.
                if self.route == Route::Settings(SettingsSection::Providers) {
                    self.say(added);
                } else {
                    self.notify(added);
                }
            } else {
                // Settings opens on it.
                self.say(added);
                if let Some(tab) = login.rail {
                    self.rail_tab = tab;
                } else {
                    self.rail.toggle();
                }
                self.provider_focus = Some(login.provider);
                self.open_settings(SettingsSection::Providers);
            }
        } else if login.terminal.is_none()
            && self.route == Route::Settings(SettingsSection::Providers)
            && self.overlay.is_none()
        {
            // It failed where it was asked for, so the form comes back as it was.
            let error = if login.form.using_key {
                "The key wasn’t saved. Enter it and try again."
            } else {
                "The sign-in didn’t start. Try again."
            };
            self.pending_focus = Some(if login.form.using_key { "account-key" } else { "account-label" });
            self.account_form = Form { open: true, error: Some(error), ..login.form };
            self.overlay = Some(Overlay::AddAccount(login.provider));
        } else {
            self.notify("Account not added. Try again in Settings › Agents.");
        }
    }

    /// Adds an account, and says what that did.
    fn connect_account(&mut self, provider: &'static str, account: Account, activate: bool) -> String {
        let id = account.id.clone();
        let label = account.label.clone();
        self.forget_gone(
            |gone| matches!(gone, Gone::Account(a) if a.provider == provider && a.account.dir == account.dir),
        );
        self.settings.provider_accounts.entry(provider.into()).or_default().push(account);
        if activate {
            self.use_provider_account(provider, Some(&id));
        }
        if activate { format!("Now using {label}.") } else { format!("Added {label}.") }
    }

    /// Runs an agent as an account (`None`: its own default) in new chats. A chat that has run
    /// keeps the account it has.
    pub fn use_provider_account(&mut self, provider: &'static str, id: Option<&str>) {
        if self.active_account(provider).map(|a| a.id.as_str()) == id {
            return;
        }
        if id.is_some_and(|id| !self.accounts_of(provider).iter().any(|a| a.id == id)) {
            return;
        }
        match id {
            Some(id) => {
                self.settings.active_account.insert(provider.to_owned(), id.to_owned());
            }
            None => {
                self.settings.active_account.remove(provider);
            }
        }
        self.agent_auth.remove(provider);
        self.agent_accounts.remove(provider);
        self.command_probed.remove(provider);
        self.agent_commands.remove(provider);
        self.project_commands.remove(provider);
        self.acp_probed.remove(provider);
        self.model_probes.remove(provider);
        // Its models stay listed until this account's own list arrives.
        self.check_agents();
    }

    /// Starts renaming an account.
    pub fn begin_account_rename(&mut self, id: &str, label: &str) {
        self.renaming_account = Some((id.to_owned(), rune::TextEdit::new(label)));
    }

    /// Keeps the typed account name.
    pub fn save_account_rename(&mut self) {
        let Some((id, field)) = self.renaming_account.take() else { return };
        let label = field.text.trim().to_owned();
        if label.is_empty() {
            return;
        }
        for list in self.settings.provider_accounts.values_mut() {
            if let Some(account) = list.iter_mut().find(|a| a.id == id) {
                account.label = label;
                return;
            }
        }
    }

    /// An agent's added accounts, with those just unlinked still in their places and marked.
    pub fn listed_accounts(&self, provider: &str) -> Vec<(&Account, bool)> {
        self.with_gone(self.accounts_of(provider), |gone| match gone {
            Gone::Account(a) if a.provider == provider => Some(&a.account),
            _ => None,
        })
    }

    /// Forgets an account (its folder, with any sign-in, stays on disk).
    pub fn remove_provider_account(&mut self, provider: &'static str, id: &str) {
        let Some(at) = self.listed_accounts(provider).iter().position(|(a, gone)| !gone && a.id == id) else { return };
        let active = self.active_account(provider).is_some_and(|a| a.id == id);
        if active {
            self.use_provider_account(provider, None);
        }
        // Its chats go on with the agent's own sign-in.
        let gone = session_key(provider, Some(id));
        let mut chats = Vec::new();
        for t in &mut self.threads {
            let before = Run::of(t);
            t.sessions.remove(&gone);
            if t.provider == provider && t.account.as_deref() == Some(id) {
                t.account = Some(String::new());
                if t.session_id.take().is_some() {
                    t.handoff_from.get_or_insert(gone.clone());
                }
                t.session_id = t.sessions.remove(provider);
                // Nothing ran since that session.
                if t.session_id.is_some() && t.handoff_from.as_deref() == Some(provider) {
                    t.handoff_from = None;
                }
            }
            let after = Run::of(t);
            if before != after {
                chats.push((t.id, before, after));
            }
        }
        let Some(list) = self.settings.provider_accounts.get_mut(provider) else { return };
        let Some(i) = list.iter().position(|a| a.id == id) else { return };
        let account = list.remove(i);
        if list.is_empty() {
            self.settings.provider_accounts.remove(provider);
        }
        self.say(format!("Unlinked {}.", account.label));
        self.next_focus = Some(format!("account-undo-{provider}-{at}"));
        self.just_now.push(JustNow::Gone(at, Gone::Account(Unlinked { provider, account, active, chats })));
    }

    /// Links an account that was just unlinked again, for new chats if it was in use, and for the
    /// chats that ran as it.
    pub fn undo_remove_account(&mut self, provider: &'static str, id: &str) {
        let Some((at, Gone::Account(back))) =
            self.take_gone(|gone| matches!(gone, Gone::Account(a) if a.provider == provider && a.account.id == id))
        else {
            return;
        };
        let list = self.settings.provider_accounts.entry(provider.to_owned()).or_default();
        list.insert(at.min(list.len()), back.account);
        if back.active && self.active_account(provider).is_none() {
            self.use_provider_account(provider, Some(id));
        }
        let key = session_key(provider, Some(id));
        for (chat, before, after) in back.chats {
            let Some(t) = self.threads.iter_mut().find(|t| t.id == chat) else { continue };
            if Run::of(t) == after {
                (t.account, t.session_id, t.sessions, t.handoff_from) =
                    (before.account, before.session_id, before.sessions, before.handoff_from);
            } else if let Some(session) = before
                .sessions
                .get(&key)
                .or(before.session_id.as_ref().filter(|_| before.account.as_deref() == Some(id)))
            {
                // It went on without the account, which still has the chat as it was.
                t.sessions.entry(key.clone()).or_insert_with(|| session.clone());
            }
        }
        let at = self.listed_accounts(provider).iter().position(|(a, _)| a.id == id).unwrap_or(at);
        self.next_focus = Some(format!("account-remove-{provider}-{at}"));
    }
}

/// An account that was just unlinked, and the chats that changed with it, before and after.
#[derive(Clone, PartialEq)]
pub struct Unlinked {
    pub provider: &'static str,
    pub account: Account,
    active: bool,
    chats: Vec<(usize, Run, Run)>,
}

/// What a chat runs as, and the sessions it can go on with.
#[derive(Clone, PartialEq)]
struct Run {
    account: Option<String>,
    session_id: Option<String>,
    sessions: BTreeMap<String, String>,
    handoff_from: Option<String>,
}

impl Run {
    fn of(t: &Thread) -> Self {
        Run {
            account: t.account.clone(),
            session_id: t.session_id.clone(),
            sessions: t.sessions.clone(),
            handoff_from: t.handoff_from.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sign_in_runs_with_its_own_environment_on_every_system() {
        let set = vec![("XDG_DATA_HOME".to_owned(), "C:\\Users\\me\\acct data".to_owned())];
        let bin = Path::new("C:\\npm\\opencode.cmd");
        let (program, args) = login_command(&["OPENCODE_API_KEY"], &set, bin, &["auth", "login"], true);
        assert_eq!(program, "cmd.exe");
        assert_eq!(args[..3], ["/d", "/s", "/c"]);
        assert_eq!(
            args[3],
            r#""set "OPENCODE_API_KEY=" 2>nul & set "XDG_DATA_HOME=C:\Users\me\acct data" & "C:\npm\opencode.cmd" auth login""#
        );
        let (program, args) =
            login_command(&["OPENCODE_API_KEY"], &set, Path::new("/bin/opencode"), &["auth", "login"], false);
        assert_eq!(program, "/usr/bin/env");
        assert_eq!(
            args,
            ["-u", "OPENCODE_API_KEY", "XDG_DATA_HOME=C:\\Users\\me\\acct data", "/bin/opencode", "auth", "login"]
        );
    }

    #[test]
    fn each_agent_is_pointed_at_its_account_folder_its_own_way() {
        assert_eq!(env_for("claude", "/a"), [("CLAUDE_CONFIG_DIR", "/a".to_owned())]);
        assert_eq!(env_for("codex", "/a"), [("CODEX_HOME", "/a".to_owned())]);
        let opencode = env_for("opencode", "/a");
        assert_eq!(opencode.len(), 3);
        assert!(opencode.iter().any(|(k, v)| *k == "XDG_DATA_HOME" && v == "/a/data"));
        assert!(env_for("antigravity", "/a").is_empty(), "no documented folder");
        assert!(supports("claude") && supports("opencode"));
        assert!(!supports("antigravity") && !supports("copilot"));
    }
}
