//! Signing in from a chat to an agent that can't do it over its connection (Claude Code, Codex):
//! its own login runs in a terminal, and the chat goes on from where being signed out stopped it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{Molly, provider_name, spec};
use crate::thread::{AuthMethod, Item, TerminalLogin, Thread};
use crate::workflow::Phase;

/// Names the agent's own login among the ways to sign in.
pub(super) const METHOD: &str = "molly:own-login";

/// Whether it's a token from outside Claude Code that ran out: the login leaves it as it is, and
/// Claude Code goes on using it. An added account runs without it.
fn token_from_outside(t: &Thread, said: &str, set: bool) -> bool {
    set && t.provider == "claude"
        && t.account.as_deref().unwrap_or_default().is_empty()
        && said.to_lowercase().contains("oauth token")
}

/// The line that offers the login, when `said` is `t`'s agent saying that it needs one.
pub(super) fn offer(t: &Thread, said: &str) -> Option<Item> {
    // On another computer the login has to happen there.
    if t.host.is_some() || !crate::trouble::signed_out(said) {
        return None;
    }
    if token_from_outside(t, said, std::env::var_os("CLAUDE_CODE_OAUTH_TOKEN").is_some()) {
        return None;
    }
    let (_, login) = crate::pages::welcome::auth_commands(&t.provider)?;
    let name = provider_name(&t.provider);
    // What to type in the agent's own terminal follows a dot, and there's no typing it here.
    let words = said.split(" · ").next().unwrap_or(said).lines().next().unwrap_or(said).trim();
    Some(Item::SignIn {
        provider: t.provider.clone(),
        methods: vec![AuthMethod {
            id: METHOD.into(),
            // The line beside it says to what.
            name: "Sign in".into(),
            description: format!("{name} said: {words}"),
            terminal: Some(TerminalLogin {
                command: None,
                args: login.iter().map(|a| (*a).to_owned()).collect(),
                env: Vec::new(),
            }),
        }],
        done: false,
    })
}

/// Waits for a login in a terminal to leave how it ended in `status`. `None` when it never did.
pub(super) fn ended(status: &Path) -> Option<Option<i32>> {
    let deadline = Instant::now() + Duration::from_secs(30 * 60);
    while Instant::now() < deadline {
        if let Ok(s) = std::fs::read_to_string(status) {
            let _ = std::fs::remove_file(status);
            return Some(s.trim().parse().ok());
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    None
}

impl Molly {
    /// Goes on with the chat once the login that writes `status` has ended.
    pub(super) fn await_own_login(&mut self, thread_id: usize, status: PathBuf) {
        let (tx, waker) = self.jobs.sender();
        std::thread::spawn(move || {
            let code = ended(&status).flatten();
            crate::jobs::deliver(&tx, &waker, Box::new(move |s: &mut Molly| s.own_login_ended(thread_id, code)));
        });
    }

    fn own_login_ended(&mut self, thread_id: usize, code: Option<i32>) {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else { return };
        let waited = t.signing_in.take().is_some();
        let Some(at) = t.items.iter().rposition(|i| matches!(i, Item::SignIn { done: false, .. })) else { return };
        let Item::SignIn { methods, done, .. } = &mut t.items[at] else { return };
        // A login that finishes after all (even one given up on here) is still a sign-in.
        *done = code == Some(0);
        if !*done {
            if waited {
                // The line offers it again, opened to say why. Terminal has the login's own words.
                for m in methods {
                    m.description = "The last sign-in didn’t finish.".into();
                }
                t.touch();
                self.expanded_tools.insert(crate::pages::sign_in_key(thread_id, at));
            }
            return;
        }
        t.touch();
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else { return };
        // Settings and the model picker speak of the account in use.
        let current = self.thread_account(t).map(|a| &a.id) == self.active_account(&t.provider).map(|a| &a.id);
        if let Some(agent) = spec(&t.provider).filter(|_| current) {
            self.agent_auth
                .insert(agent.id, crate::pages::welcome::AgentAuth { signed_in: Some(true), checking: false });
        }
        let Some(t) = self.threads.iter().find(|t| t.id == thread_id) else { return };
        // The chat went on by itself since, or was put away.
        if t.archived || self.turn_running(thread_id) || t.items[at..].iter().any(|i| matches!(i, Item::User { .. })) {
            return;
        }
        let Some(message) = t.items[..at].iter().rposition(|i| matches!(i, Item::User { .. })) else { return };
        let begun = t.items[message..at].iter().any(|i| matches!(i, Item::Assistant { .. } | Item::Tool { .. }));
        let step = t.workflow.as_ref().is_some_and(|w| {
            w.phase == Phase::Interrupted
                && w.start == message
                && matches!(&t.items[message], Item::User { text, .. } if w.steps.get(w.cursor) == Some(text))
        });
        // The process that runs began signed out.
        self.agents.close(thread_id);
        if step {
            self.resume_step(thread_id);
        } else if begun {
            self.go_on_after(thread_id, at, None);
        } else {
            self.resend(thread_id, message, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expired_sign_in_offers_the_login_and_a_token_from_outside_does_not() {
        let said = "Failed to authenticate. API Error: 401 OAuth token has expired. Please obtain a new token or refresh your existing token.";
        let mut t = Thread::new(1, "Party".into(), None);
        t.provider = "claude".into();
        assert!(crate::trouble::signed_out(said) && !token_from_outside(&t, said, false));
        assert!(token_from_outside(&t, said, true), "signing in would only bring it back");
        assert!(!token_from_outside(&t, "Not logged in · Please run /login", true));
        t.account = Some("claude-work".into());
        assert!(!token_from_outside(&t, said, true), "an added account runs without it");
    }
}
