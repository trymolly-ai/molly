//! Signing in to GitHub without leaving Molly. GitHub's own CLI does it (`gh auth login --web`):
//! it hands over a one-time code, which the person enters on GitHub's page, and waits for the
//! answer. Molly only shows the code and opens the page; it never sees a password or a token.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::jobs::deliver;
use crate::pull_requests::{NOT_STARTED, gh_binary, run_gh};
use crate::state::{Molly, Overlay};

pub(crate) const GITHUB: &str = "github.com";

/// How long GitHub may take to give a code, and then how long to wait for the code to be used:
/// GitHub's own limit is a quarter of an hour. `gh` itself waits forever for an answer that
/// doesn't come.
const WAIT: (Duration, Duration) = (Duration::from_secs(60), Duration::from_secs(16 * 60));
/// How long to wait for the end of what `gh` said, once it has ended.
const LAST_WORDS: Duration = Duration::from_secs(2);
const NO_ANSWER: &str = "Can’t reach GitHub. Check your connection or VPN and try again.";

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Step {
    #[default]
    Idle,
    /// Asking GitHub for a code.
    Starting,
    /// The code to enter on GitHub's page, and whether that page was opened.
    Code {
        code: String,
        url: String,
        opened: bool,
    },
    Failed(String),
}

#[derive(Default)]
pub struct SignIn {
    pub step: Step,
    /// What to go back to once it's done.
    back_to: Option<Overlay>,
}

/// The one-time code in a line of what `gh` says.
fn code_in(line: &str) -> Option<&str> {
    let code = line.split_once("one-time code: ")?.1.trim();
    (code.len() >= 8 && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then_some(code)
}

/// The page to enter it on.
fn page_in(line: &str) -> Option<&str> {
    line.contains("Open this URL")
        .then(|| line.split_whitespace().rev().find(|word| word.starts_with("https://")))
        .flatten()
}

/// The GitHub a folder's `origin` is on: github.com, or a company's own server.
pub(crate) fn host(origin: Option<&str>) -> String {
    let host = origin.map(str::trim).and_then(|url| {
        let rest = url.split_once("://").map(|(_, rest)| rest).or_else(|| url.contains('@').then_some(url))?;
        let host = rest.split('/').next()?.rsplit('@').next()?.split(':').next()?;
        // Names without a dot are shortcuts from somebody's SSH settings.
        (host.contains('.') && !host.ends_with(".github.com")).then(|| host.to_ascii_lowercase())
    });
    host.unwrap_or_else(|| GITHUB.to_owned())
}

/// Why it ended without signing in, in words for someone who didn't see `gh`.
fn why(said: &str) -> String {
    let low = said.to_lowercase();
    if low.contains("expired") {
        "The code ran out before it was used.".into()
    } else if low.contains("access_denied") || low.contains("denied") {
        "GitHub says the sign-in was cancelled.".into()
    } else if low.contains("environment variable") {
        "GitHub CLI uses a token from your shell settings, GH_TOKEN or GITHUB_TOKEN. Remove it there to sign in here."
            .into()
    } else {
        let last = said.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or_default();
        if last.is_empty() {
            "GitHub CLI stopped without saying why.".into()
        } else {
            crate::git_actions::no_sign_in(last)
        }
    }
}

/// Runs the whole sign-in on a worker thread. `ready` hears the code and the page.
fn sign_in(
    gh: &Path,
    host: &str,
    (first, whole): (Duration, Duration),
    ready: impl Fn(String, String),
) -> Result<(), String> {
    let mut child = crate::agent::tool_env(&mut crate::desktop::command(gh))
        .args(["auth", "login", "--hostname", host, "--git-protocol", "https", "--web", "--scopes", "workflow"])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let (mut said, mut code, mut shown) = (String::new(), None, false);
    let (tx, lines) = mpsc::channel();
    let pipe = child.stderr.take();
    std::thread::spawn(move || {
        for line in pipe.map(BufReader::new).into_iter().flat_map(BufRead::lines).map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut until = Instant::now() + first;
    let mut ended = None;
    let status = loop {
        match lines.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => {
                code = code.or_else(|| code_in(&line).map(str::to_owned));
                if let Some(url) = page_in(&line)
                    && let Some(code) = &code
                    && !shown
                {
                    ready(code.clone(), url.to_owned());
                    (shown, until) = (true, Instant::now() + whole);
                }
                said.push_str(&line);
                said.push('\n');
                continue;
            }
            // Something it started can go on holding its output, so its end is looked for as well.
            Err(quiet) => {
                if ended.is_none() {
                    ended = child.try_wait().map_err(|e| e.to_string())?.map(|status| (status, Instant::now()));
                }
                if let Some((status, at)) = ended
                    && (quiet == RecvTimeoutError::Disconnected || at.elapsed() >= LAST_WORDS)
                {
                    break status;
                }
                if quiet == RecvTimeoutError::Disconnected {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        if ended.is_none() && Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return Err(NO_ANSWER.into());
        }
    };
    if !status.success() {
        return Err(why(&said));
    }
    if !git_can_sign_in(host) {
        // As `gh` itself offers when it's run in a terminal, so Git can push with this account.
        let _ = run_gh(gh, &["auth", "setup-git", "--hostname", host], &neutral().to_string_lossy());
    }
    Ok(())
}

/// A folder of nobody's project, wherever Molly was opened from.
fn neutral() -> std::path::PathBuf {
    rune::dirs::home().unwrap_or_else(std::env::temp_dir)
}

/// Whether Git has its own way to sign in to `host`, which is then left alone.
fn git_can_sign_in(host: &str) -> bool {
    let child = crate::agent::tool_env(&mut crate::desktop::command("git"))
        .args(["-c", "core.askPass=", "credential", "fill"])
        .current_dir(neutral())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return true };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = write!(stdin, "protocol=https\nhost={host}\n\n");
    }
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return true;
            }
        }
    }
}

impl Molly {
    /// Opens the sign-in. One that's under way shows its code again.
    pub fn sign_in_to_github(&mut self) {
        if self.overlay != Some(Overlay::GitHubSignIn) {
            self.github_sign_in.back_to = self.overlay.take();
        }
        self.overlay = Some(Overlay::GitHubSignIn);
        if matches!(self.github_sign_in.step, Step::Starting | Step::Code { .. }) {
            return;
        }
        let Some(gh) = gh_binary() else {
            self.github_sign_in.step = Step::Failed("GitHub CLI isn’t installed.".into());
            return;
        };
        self.github_sign_in.step = Step::Starting;
        let dir = self.workspace_root();
        let (tx, waker) = self.jobs.sender();
        let started = self.try_spawn_job(move || {
            let origin = dir.and_then(|dir| crate::git_actions::git(&dir, &["remote", "get-url", "origin"]));
            let done = sign_in(&gh, &host(origin.as_deref()), WAIT, |code, url| {
                deliver(
                    &tx,
                    &waker,
                    Box::new(move |s: &mut Molly| {
                        if s.github_sign_in.step == Step::Starting {
                            s.github_sign_in.step = Step::Code { code, url, opened: false };
                        }
                    }),
                );
            });
            Box::new(move |s: &mut Molly| s.github_signed_in(done))
        });
        if !started {
            self.github_sign_in.step = Step::Failed(NOT_STARTED.into());
        }
    }

    /// Puts the code on the clipboard and opens the page that asks for it.
    pub fn take_github_code(&mut self) {
        let Step::Code { code, url, opened } = &mut self.github_sign_in.step else { return };
        *opened = true;
        let (code, url) = (code.clone(), url.clone());
        self.pending_copy = Some(code);
        self.open_link_later(url);
    }

    fn github_signed_in(&mut self, done: Result<(), String>) {
        let watched = self.overlay == Some(Overlay::GitHubSignIn);
        if let Err(why) = done {
            if !watched {
                self.notify(format!("Couldn’t sign in to GitHub. {why}"));
            }
            self.github_sign_in.step = Step::Failed(why);
            return;
        }
        self.github_sign_in.step = Step::Idle;
        let back = self.github_sign_in.back_to.take();
        if watched {
            self.overlay = back;
        }
        self.notify("Signed in to GitHub.");
        // Everything GitHub refused before now has an answer.
        self.links_at = 0;
        self.prs.me.clear();
        self.refresh_pull_requests();
        if self.pr_detail.open.is_some() {
            self.refresh_pr();
        }
        if self.overlay == Some(Overlay::CreatePr) {
            self.read_pr_create();
        }
    }
}

/// The dialog at `step`. Fixture scenes only; never default state.
pub fn scene(s: &mut Molly, step: Step) {
    crate::pull_requests::scene(s, true);
    s.github_sign_in.step = step;
    s.overlay = Some(Overlay::GitHubSignIn);
}

/// A made-up code for a scene.
pub fn sample(opened: bool) -> Step {
    Step::Code { code: "7F3A-91CD".into(), url: "https://github.com/login/device".into(), opened }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_and_the_page_are_read_from_what_gh_says() {
        assert_eq!(code_in("! First copy your one-time code: 7F3A-91CD"), Some("7F3A-91CD"));
        assert_eq!(code_in("! First copy your one-time code: <b>"), None);
        assert_eq!(code_in("Something else"), None);
        assert_eq!(
            page_in("Open this URL to continue in your web browser: https://github.com/login/device"),
            Some("https://github.com/login/device")
        );
        assert_eq!(page_in("Open this URL to continue in your web browser: file:///etc"), None);
        assert_eq!(page_in("See https://example.com"), None);
    }

    #[test]
    fn it_signs_in_where_the_folder_is_kept() {
        for (origin, expected) in [
            (None, "github.com"),
            (Some("https://github.com/acme/rocket.git"), "github.com"),
            (Some("git@github.com:acme/rocket.git"), "github.com"),
            (Some("ssh://git@ssh.github.com:443/acme/rocket.git"), "github.com"),
            (Some("git@work:acme/rocket.git"), "github.com"),
            (Some("https://someone@git.acme.example/acme/rocket\n"), "git.acme.example"),
            (Some("/srv/rocket.git"), "github.com"),
        ] {
            assert_eq!(host(origin), expected, "{origin:?}");
        }
    }

    #[test]
    fn a_sign_in_that_ends_early_says_why() {
        assert_eq!(
            why("failed to authenticate via web browser: This 'device_code' has expired.\n"),
            "The code ran out before it was used."
        );
        assert!(
            why("The value of the GH_TOKEN environment variable is being used for authentication.")
                .contains("Remove it")
        );
        assert_eq!(why("dial tcp: no such host\n\n"), "dial tcp: no such host");
        assert!(!why("").is_empty());
        assert_eq!(why("proxy https://me:TOK/EN123@example.com refused it"), "proxy https://example.com refused it");
    }

    #[test]
    fn a_linked_pull_request_that_needs_you_to_sign_in_leads_there() {
        let mut s = crate::tests::hermetic();
        s.github_sign_in.step = sample(false);
        let mut chat = crate::thread::Thread::new(1, "Chat".into(), s.active_project);
        let mut link = crate::links::placeholder(
            crate::thread::LinkKind::PullRequest,
            "acme/rocket",
            412,
            "https://github.com/acme/rocket/pull/412",
        );
        link.refresh = crate::links::Refresh::Failed(crate::links::SIGNED_OUT);
        chat.links.push(link);
        s.threads.push(chat);
        s.active_thread = Some(1);
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1100.0, 760.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(rt.find("chat-link-refresh-0").is_none(), "reading it again can't help");
        crate::tests::click(&mut rt, "chat-link-body-0");
        assert_eq!(rt.state.overlay, Some(Overlay::GitHubSignIn));
    }

    #[cfg(unix)]
    #[test]
    fn a_sign_in_that_github_never_answers_ends_and_can_be_tried_again() {
        use std::os::unix::fs::PermissionsExt;
        let at = std::env::temp_dir().join(format!("molly-sign-in-quiet-{}", std::process::id()));
        std::fs::create_dir_all(&at).unwrap();
        let gh = at.join("gh");
        let run = |script: &str| {
            std::fs::write(&gh, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
            let (from, codes) = (Instant::now(), std::cell::Cell::new(0));
            let wait = (Duration::from_millis(1500), Duration::from_millis(1500));
            let done = sign_in(&gh, GITHUB, wait, |_, _| codes.set(codes.get() + 1));
            assert!(from.elapsed() < Duration::from_secs(10), "{:?}", from.elapsed());
            (done, codes.get())
        };
        let code = "echo '! First copy your one-time code: 7F3A-91CD' >&2; echo 'Open this URL to continue in your web browser: https://github.com/login/device' >&2";
        assert_eq!(run("exec sleep 20"), (Err(NO_ANSWER.into()), 0));
        assert_eq!(run(&format!("{code}; exec sleep 20")), (Err(NO_ANSWER.into()), 1));
        // One that's done has answered, whatever it leaves running.
        assert_eq!(run(&format!("{code}; sleep 20 & echo 'access_denied' >&2; exit 1")).0, Err(why("access_denied")));
        let _ = std::fs::remove_dir_all(&at);
    }

    #[cfg(unix)]
    #[test]
    fn signing_in_goes_back_to_what_needed_it() {
        use std::os::unix::fs::PermissionsExt;
        let at = std::env::temp_dir().join(format!("molly-sign-in-{}", std::process::id()));
        std::fs::create_dir_all(&at).unwrap();
        let gh = at.join("gh");
        let write = |script: &str| {
            std::fs::write(&gh, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        write(
            "[ \"$1\" = auth ] || exit 4; echo '! First copy your one-time code: 7F3A-91CD' >&2; echo 'Open this URL to continue in your web browser: https://github.com/login/device' >&2; echo \"This 'device_code' has expired.\" >&2; exit 1",
        );
        crate::pull_requests::TEST_GH.set(Some(gh.clone()));
        let mut s = crate::tests::hermetic();
        s.overlay = Some(Overlay::CreatePr);
        s.sign_in_to_github();
        assert_eq!(
            (s.overlay, &s.github_sign_in.step),
            (Some(Overlay::GitHubSignIn), &Step::Failed("The code ran out before it was used.".into()))
        );
        s.github_sign_in.step = sample(false);
        s.sign_in_to_github();
        assert_eq!(s.github_sign_in.step, sample(false), "one under way isn't started again");
        s.take_github_code();
        assert_eq!((s.pending_copy.as_deref(), &s.github_sign_in.step), (Some("7F3A-91CD"), &sample(true)));
        s.github_signed_in(Ok(()));
        assert_eq!((s.overlay, &s.github_sign_in.step), (Some(Overlay::CreatePr), &Step::Idle));
        crate::pull_requests::TEST_GH.set(None);
        let _ = std::fs::remove_dir_all(&at);
    }
}
