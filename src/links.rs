//! Pull requests and issues linked to a chat: `gh` reads their state (and a pull request's
//! checks) in the background, the chat shows them above its composer, and failed checks can be
//! re-run. Molly never sees a token: gh runs as the user's own sign-in.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use crate::state::Molly;
use crate::thread::{LinkKind, ThreadLink};

/// How often links are reread while a chat with any shows, in seconds.
pub const REFRESH_EVERY: i64 = 60;

/// Other places that host code. Their links have the same shape as GitHub's, but gh can't read them.
const NOT_GITHUB: [&str; 5] = ["gitlab", "bitbucket", "codeberg", "gitea", "forgejo"];

/// A GitHub URL as what it links: `owner/name`, the number and the kind. A company's own GitHub
/// Enterprise server can have any name, so it stays in front (`git.acme.dev/owner/name`), which is
/// how gh names a repository there too.
pub fn parse(url: &str) -> Option<(String, u64, LinkKind)> {
    let url = url.trim();
    let url = url.split(['?', '#']).next().unwrap_or(url);
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    let typed_without_scheme = rest.is_none();
    let mut parts = rest.unwrap_or(url).split('/');
    let host = parts.next()?.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    if host.is_empty()
        || (typed_without_scheme && !host.contains('.'))
        || host.split('.').any(|part| NOT_GITHUB.contains(&part))
    {
        return None;
    }
    let owner = parts.next().filter(|p| !p.is_empty())?;
    let repo = parts.next().filter(|p| !p.is_empty())?;
    let kind = match parts.next()? {
        "pull" => LinkKind::PullRequest,
        "issues" => LinkKind::Issue,
        _ => return None,
    };
    let number: u64 = parts.next()?.parse().ok()?;
    let repo = if host == "github.com" { format!("{owner}/{repo}") } else { format!("{host}/{owner}/{repo}") };
    Some((repo, number, kind))
}

/// The workflow run id in a check's link (`…/actions/runs/12345/job/…`).
pub fn run_id(link: &str) -> Option<u64> {
    link.split("/actions/runs/").nth(1)?.split('/').next()?.parse().ok()
}

/// The job in a check's link (`…/runs/12345/job/678`).
pub fn job_id(link: &str) -> Option<u64> {
    let rest = link.split("/job/").nth(1)?;
    rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// gh's state words for a check that didn't pass.
fn failed(state: &str) -> bool {
    matches!(state, "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED")
}

/// One word for a pull request's checks, from `gh pr checks --json state,bucket`.
pub fn checks_word(reply: &str) -> Option<String> {
    let v: Value = serde_json::from_str(reply).ok()?;
    let list = v.as_array()?;
    if list.is_empty() {
        return None;
    }
    let buckets: Vec<_> = list.iter().map(|c| c["bucket"].as_str().unwrap_or("")).collect();
    let state = if buckets.contains(&"fail") {
        "fail"
    } else if buckets.contains(&"cancel") {
        "cancel"
    } else if buckets.contains(&"pending") {
        "pending"
    } else if buckets.iter().all(|b| *b == "skipping") {
        "skipped"
    } else if buckets.iter().all(|b| matches!(*b, "pass" | "skipping")) {
        "pass"
    } else {
        "unknown"
    };
    Some(state.to_owned())
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub enum Refresh {
    #[default]
    Unverified,
    Reading(u64),
    Current,
    Failed(&'static str),
}

/// The workflow runs with a failed check, from `gh pr checks --json state,link`.
pub fn failed_runs(reply: &str) -> Vec<u64> {
    let Ok(v) = serde_json::from_str::<Value>(reply) else { return Vec::new() };
    let mut out = Vec::new();
    for check in v.as_array().into_iter().flatten() {
        let state = check["state"].as_str().unwrap_or_default();
        let Some(run) = check["link"].as_str().and_then(run_id) else { continue };
        if failed(state) && !out.contains(&run) {
            out.push(run);
        }
    }
    out
}

/// The link as it starts: named, not yet read.
pub fn placeholder(kind: LinkKind, repo: &str, number: u64, url: &str) -> ThreadLink {
    ThreadLink {
        kind,
        repo: repo.to_owned(),
        number,
        title: format!("{repo}#{number}"),
        url: url.to_owned(),
        state: String::new(),
        checks: None,
        own: false,
        refresh: Refresh::Unverified,
    }
}

/// `gh` arguments that read a link's title and state.
pub fn view_args(url: &str, kind: LinkKind) -> Vec<String> {
    let what = match kind {
        LinkKind::PullRequest => "pr",
        LinkKind::Issue => "issue",
    };
    vec![what.to_owned(), "view".to_owned(), url.to_owned(), "--json".to_owned(), "title,state,url".to_owned()]
}

/// `gh` arguments that read a pull request's checks.
pub fn checks_args(url: &str) -> Vec<String> {
    ["pr", "checks", url, "--json", "state,bucket"].iter().map(|a| (*a).to_owned()).collect()
}

/// `gh` arguments that list a pull request's checks with their links, to re-run the failed ones.
pub fn checks_links_args(url: &str) -> Vec<String> {
    ["pr", "checks", url, "--json", "state,link"].iter().map(|a| (*a).to_owned()).collect()
}

/// What answers for re-running a pull request's checks, wherever its chip is.
pub fn rerun_key(url: &str) -> String {
    format!("rerun {url}")
}

/// `gh` arguments that re-run only the failed jobs of `run`.
pub fn rerun_args(run: u64, repo: &str) -> Vec<String> {
    vec![
        "run".to_owned(),
        "rerun".to_owned(),
        run.to_string(),
        "--failed".to_owned(),
        "--repo".to_owned(),
        repo.to_owned(),
    ]
}

/// Runs gh with `args` and returns its stdout when it did the work (a pending checks exit code
/// still carries an answer, so callers that only read output don't check it).
fn gh_out(gh: &Path, args: &[String], dir: &str) -> Option<String> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let (_, out, _) = crate::pull_requests::run_gh(gh, &refs, dir).ok()?;
    (!out.trim().is_empty()).then_some(out)
}

/// What a link that needs you to sign in says, and its press does.
pub(crate) const SIGNED_OUT: &str = "Sign in to GitHub";

/// Whether `remote`, as Git has it, is the repository `repo` names: `owner/name`, with its server
/// in front when that isn't github.com.
fn is_remote(remote: &str, repo: &str) -> bool {
    let (server, name) = match repo.split_once('/') {
        Some((server, name)) if name.contains('/') => (server, name),
        _ => ("github.com", repo),
    };
    let remote = remote.trim().trim_end_matches('/').to_ascii_lowercase();
    let remote = remote.strip_suffix(".git").unwrap_or(&remote);
    let Some(host) = remote.strip_suffix(&name.to_ascii_lowercase()).and_then(|r| r.strip_suffix(['/', ':'])) else {
        return false;
    };
    // Over SSH there may be a port behind the server.
    let host = host.rsplit(['/', '@']).next().unwrap_or(host);
    host.split(':').next() == Some(server.to_ascii_lowercase().as_str())
}

fn read_link(link: &mut ThreadLink, gh: &Path, dir: &str) -> Refresh {
    link.own = crate::git_actions::git(dir, &["remote", "get-url", "origin"])
        .is_some_and(|remote| is_remote(&remote, &link.repo));
    let args = view_args(&link.url, link.kind);
    let refs: Vec<_> = args.iter().map(String::as_str).collect();
    let out = match crate::pull_requests::run_gh(gh, &refs, dir) {
        Ok((Some(0), out, _)) => out,
        Ok((code, _, why))
            if crate::pull_requests::classify(code, &why) == crate::pull_requests::PrError::SignedOut =>
        {
            return Refresh::Failed(SIGNED_OUT);
        }
        _ => return Refresh::Failed("GitHub unavailable"),
    };
    let Ok(v) = serde_json::from_str::<Value>(&out) else { return Refresh::Failed("Unreadable GitHub response") };
    let (Some(title), Some(state)) = (v["title"].as_str(), v["state"].as_str()) else {
        return Refresh::Failed("Incomplete response");
    };
    link.title = title.to_owned();
    link.state = state.to_owned();
    if link.kind == LinkKind::PullRequest {
        let Some(out) = gh_out(gh, &checks_args(&link.url), dir) else { return Refresh::Failed("Checks unavailable") };
        link.checks = checks_word(&out);
        if link.checks.is_none() && !serde_json::from_str::<Vec<Value>>(&out).is_ok_and(|v| v.is_empty()) {
            return Refresh::Failed("Checks unavailable");
        }
    }
    Refresh::Current
}

/// Why `gh` didn't run the checks again.
fn why_not(err: &str) -> String {
    let line = err.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("gh stopped");
    crate::git_actions::no_sign_in(line)
}

impl Molly {
    /// The chat's folder for gh: where the chat runs, else its project.
    fn link_dir(&self) -> String {
        self.current_thread()
            .and_then(|t| t.cwd.clone())
            .or_else(|| self.current_project().map(|p| p.path.clone()))
            .unwrap_or_else(|| ".".to_owned())
    }

    /// Links the URL typed in the composer's link field.
    pub fn link_from_input(&mut self) {
        let url = self.link_input.text.trim().to_owned();
        self.link_item(&url);
    }

    /// Links a pull request or issue to the chat on screen, then reads its state.
    pub fn link_item(&mut self, url: &str) {
        let Some((repo, number, kind)) = parse(url) else {
            self.notify("Paste a GitHub pull request or issue link, like https://github.com/owner/repo/pull/12.");
            return;
        };
        let Some(tid) = self.active_thread else {
            self.notify("Open a chat first: the link is its context.");
            return;
        };
        let already = self
            .threads
            .iter()
            .find(|t| t.id == tid)
            .is_some_and(|t| t.links.iter().any(|l| l.kind == kind && l.repo == repo && l.number == number));
        if already {
            self.notify("That's already linked to this chat.");
            return;
        }
        // gh and the browser both need the whole address.
        let url = if url.contains("://") { url.trim().to_owned() } else { format!("https://{}", url.trim()) };
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == tid) {
            t.links.push(placeholder(kind, &repo, number, &url));
            t.touch();
        }
        self.link_input = rune::TextEdit::new("");
        self.linking = false;
        self.links_at = 0;
        self.refresh_links();
    }

    /// Unlinks one of the chat's links.
    pub fn unlink_item(&mut self, at: usize) {
        if let Some(t) = self.active_thread.and_then(|id| self.threads.iter_mut().find(|t| t.id == id))
            && at < t.links.len()
        {
            t.links.remove(at);
            t.touch();
        }
    }

    /// Reads every linked item's state (and each pull request's checks) with gh, off the UI
    /// thread. Runs when a link is added and every [`REFRESH_EVERY`] seconds while it shows.
    pub fn refresh_links(&mut self) {
        static NEXT_REFRESH: AtomicU64 = AtomicU64::new(1);
        let Some(tid) = self.active_thread else { return };
        let dir = self.link_dir();
        let gh = if cfg!(test) { None } else { crate::pull_requests::gh_binary() };
        let Some(t) = self.threads.iter_mut().find(|t| t.id == tid) else { return };
        let mut jobs = Vec::new();
        for link in &mut t.links {
            if !matches!(link.refresh, Refresh::Reading(_)) {
                link.refresh = Refresh::Reading(NEXT_REFRESH.fetch_add(1, Ordering::Relaxed));
                jobs.push(link.clone());
            }
        }
        for mut link in jobs {
            let dir = dir.clone();
            let gh = gh.clone();
            let pending = link.refresh;
            let url = link.url.clone();
            let started = self.try_spawn_job(move || {
                link.checks = None;
                link.refresh = match gh {
                    None => Refresh::Failed("GitHub CLI missing"),
                    Some(gh) => read_link(&mut link, &gh, &dir),
                };
                Box::new(move |s: &mut Molly| {
                    if let Some(slot) = s
                        .threads
                        .iter_mut()
                        .find(|t| t.id == tid)
                        .and_then(|t| t.links.iter_mut().find(|l| l.url == link.url && l.refresh == pending))
                    {
                        *slot = link;
                    }
                })
            });
            // Left as reading, it would never be read again.
            if !started
                && let Some(slot) = self
                    .threads
                    .iter_mut()
                    .find(|t| t.id == tid)
                    .and_then(|t| t.links.iter_mut().find(|l| l.url == url && l.refresh == pending))
            {
                slot.refresh = Refresh::Failed("Couldn’t start GitHub CLI");
            }
        }
    }

    /// Re-runs the failed checks of a linked pull request.
    pub fn rerun_checks(&mut self, at: usize) {
        let Some(link) = self
            .active_thread
            .and_then(|id| self.threads.iter().find(|t| t.id == id))
            .and_then(|t| t.links.get(at))
            .cloned()
        else {
            return;
        };
        if link.kind != LinkKind::PullRequest {
            self.notify("Only a pull request has checks.");
            return;
        }
        if self.rerunning.is_some() {
            return;
        }
        let dir = self.link_dir();
        let gh = if cfg!(test) { None } else { crate::pull_requests::gh_binary() };
        let url = link.url.clone();
        self.rerunning = Some(url.clone());
        self.spawn_job(move || {
            let result = match gh {
                None => Err("GitHub CLI isn't installed".to_owned()),
                Some(gh) => {
                    let output = gh_out(&gh, &checks_links_args(&url), &dir);
                    let runs = output.as_deref().map(failed_runs).unwrap_or_default();
                    if !output.is_some_and(|out| serde_json::from_str::<Vec<Value>>(&out).is_ok()) {
                        Err("Couldn’t read checks from GitHub. Check your connection and sign-in.".to_owned())
                    } else if runs.is_empty() {
                        Err("No failed GitHub Actions runs are available to retry.".to_owned())
                    } else {
                        let mut error = None;
                        for run in runs {
                            let refs: Vec<String> = rerun_args(run, &link.repo);
                            let refs: Vec<&str> = refs.iter().map(String::as_str).collect();
                            match crate::pull_requests::run_gh(&gh, &refs, &dir) {
                                Ok((Some(0), _, _)) => {}
                                Ok((_, _, err)) => error = Some(why_not(&err)),
                                Err(e) => error = Some(e.to_string()),
                            }
                        }
                        match error {
                            Some(e) => Err(e),
                            None => Ok(()),
                        }
                    }
                }
            };
            Box::new(move |s: &mut Molly| {
                s.rerunning = None;
                match result {
                    Ok(()) => {
                        s.morphs.answer(rerun_key(&url));
                        s.say("Re-running the failed checks");
                        s.links_at = 0;
                        s.refresh_links();
                    }
                    Err(why) => s.notify(format!("Couldn't re-run the checks: {why}")),
                }
            })
        });
    }

    /// Rereads links every [`REFRESH_EVERY`] seconds while a chat with any shows (`clock::tick`).
    pub fn watch_links(&mut self, now: i64) -> bool {
        if now < self.links_at || !self.current_thread().is_some_and(|t| !t.links.is_empty()) {
            return false;
        }
        self.links_at = now + REFRESH_EVERY;
        self.refresh_links();
        true
    }

    /// When links want their next look, for the frame clock's wake.
    pub fn next_links_wake(&self, now: i64) -> Option<i64> {
        let has = self.current_thread().is_some_and(|t| !t.links.is_empty());
        has.then(|| if self.links_at > now { self.links_at } else { now + REFRESH_EVERY })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removed_links_refresh_does_not_complete_its_replacement() {
        let mut s = crate::tests::hermetic();
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), None));
        s.active_thread = Some(1);
        s.defer_jobs();
        let url = "https://github.com/o/r/pull/12";
        s.link_item(url);
        s.unlink_item(0);
        s.link_item(url);
        let pending = s.threads[0].links[0].refresh;
        assert!(matches!(pending, Refresh::Reading(_)));
        s.finish_first_job();
        assert_eq!(s.threads[0].links[0].refresh, pending, "the replacement is still reading");
        s.finish_jobs();
        assert_eq!(s.threads[0].links[0].refresh, Refresh::Failed("GitHub CLI missing"));
    }

    #[test]
    fn a_link_knows_the_repository_its_chat_works_in() {
        for remote in [
            "https://github.com/Sam/garden.git",
            "git@github.com:sam/garden.git\n",
            "ssh://git@github.com:22/sam/garden",
            "https://token@github.com/sam/garden/",
        ] {
            assert!(is_remote(remote, "sam/garden"), "{remote}");
        }
        for remote in [
            "https://github.com/ana/garden.git",
            "https://github.com/ana-sam/garden",
            "https://gitlab.com/sam/garden.git",
            "/home/sam/garden",
            "",
        ] {
            assert!(!is_remote(remote, "sam/garden"), "{remote}");
        }
        assert!(is_remote("git@git.acme.dev:sam/garden.git", "git.acme.dev/sam/garden"));
        assert!(!is_remote("git@github.com:sam/garden.git", "git.acme.dev/sam/garden"));
    }

    #[test]
    fn github_links_read_as_what_they_are() {
        assert_eq!(
            parse("https://github.com/cli/cli/pull/15306"),
            Some(("cli/cli".to_owned(), 15306, LinkKind::PullRequest))
        );
        assert_eq!(parse("https://github.com/o/r/issues/7/"), Some(("o/r".to_owned(), 7, LinkKind::Issue)));
        assert_eq!(parse("github.com/o/r/pull/1"), Some(("o/r".to_owned(), 1, LinkKind::PullRequest)));
        assert_eq!(parse("https://github.com/o/r/tree/main"), None, "not a pull request or issue");
        assert_eq!(parse("https://gitlab.com/o/r/pull/1"), None, "GitHub only");
        assert_eq!(parse("https://github.com/o/r/pull/x"), None, "the number is a number");
        assert_eq!(
            parse("https://www.github.com/o/r/pull/3/files#diff-1"),
            Some(("o/r".to_owned(), 3, LinkKind::PullRequest))
        );
        assert_eq!(parse("https://github.com/o/r/pull/3?w=1"), Some(("o/r".to_owned(), 3, LinkKind::PullRequest)));
    }

    #[test]
    fn github_enterprise_links_keep_their_server() {
        assert_eq!(
            parse("https://git.acme.dev/team/rocket/pull/7"),
            Some(("git.acme.dev/team/rocket".to_owned(), 7, LinkKind::PullRequest))
        );
        assert_eq!(
            parse("github.acme.com/team/rocket/issues/9"),
            Some(("github.acme.com/team/rocket".to_owned(), 9, LinkKind::Issue))
        );
        assert_eq!(parse("team/rocket/pull/7"), None, "no server named");
        for other in
            ["https://gitlab.acme.dev/o/r/issues/1", "https://codeberg.org/o/r/issues/1", "https:///o/r/pull/1"]
        {
            assert_eq!(parse(other), None, "{other}");
        }
        assert_eq!(run_id("https://git.acme.dev/o/r/actions/runs/42/job/9"), Some(42));

        let mut s = crate::tests::hermetic();
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), None));
        s.active_thread = Some(1);
        // The same number on another server is another pull request, and gh gets a whole address.
        s.link_item("git.acme.dev/o/r/pull/12");
        s.link_item("https://github.com/o/r/pull/12");
        let links = &s.threads[0].links;
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].url, "https://git.acme.dev/o/r/pull/12");
        let rerun = rerun_args(42, &links[0].repo);
        assert_eq!(rerun.last().map(String::as_str), Some("git.acme.dev/o/r"));
    }

    #[test]
    fn checks_and_run_links_read_into_state() {
        let checks = r#"[{"bucket":"pass","state":"SUCCESS"},{"bucket":"fail","state":"FAILURE"}]"#;
        assert_eq!(checks_word(checks).as_deref(), Some("fail"));
        assert_eq!(checks_word(r#"[{"bucket":"pending","state":"PENDING"}]"#).as_deref(), Some("pending"));
        assert_eq!(checks_word(r#"[{"bucket":"pass","state":"SUCCESS"}]"#).as_deref(), Some("pass"));
        assert_eq!(checks_word(r#"[{"bucket":"cancel"}]"#).as_deref(), Some("cancel"));
        assert_eq!(checks_word(r#"[{"bucket":"skipping"}]"#).as_deref(), Some("skipped"));
        assert_eq!(checks_word(r#"[{}]"#).as_deref(), Some("unknown"));
        assert_eq!(checks_word("[]"), None, "no checks, nothing to say");
        let runs = r#"[
            {"state":"FAILURE","link":"https://github.com/o/r/actions/runs/111/job/1"},
            {"state":"FAILURE","link":"https://github.com/o/r/actions/runs/111/job/2"},
            {"state":"SUCCESS","link":"https://github.com/o/r/actions/runs/222/job/1"}
        ]"#;
        assert_eq!(failed_runs(runs), [111], "failed runs once each, passing ones left out");
        assert_eq!(run_id("https://github.com/o/r/actions/runs/42/job/9"), Some(42));
        assert_eq!(&rerun_args(42, "o/r")[..4], ["run", "rerun", "42", "--failed"]);
    }

    #[test]
    fn a_retry_that_fails_never_shows_a_password() {
        assert_eq!(
            why_not("\nfailed at https://me:TOK/EN123@example.com/a?token=TOKEN123\nmore"),
            "failed at https://example.com/a"
        );
        assert_eq!(why_not(""), "gh stopped");
    }

    #[test]
    fn rerunning_checks_selects_the_linked_repository() {
        let link = placeholder(LinkKind::PullRequest, "other/repo", 12, "https://github.com/other/repo/pull/12");
        assert!(rerun_args(42, &link.repo).windows(2).any(|args| args == ["--repo", link.repo.as_str()]));
    }

    #[test]
    fn linking_a_pull_request_keeps_it_on_the_chat() {
        let mut s = crate::tests::hermetic();
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), None));
        s.active_thread = Some(1);
        s.link_item("https://github.com/o/r/pull/12");
        let link = &s.threads[0].links[0];
        assert_eq!((link.kind, link.repo.as_str(), link.number), (LinkKind::PullRequest, "o/r", 12));
        assert_eq!(link.title, "o/r#12", "named before gh answers");
        // Linking the same one twice says so instead of adding another.
        s.link_item("https://github.com/o/r/pull/12");
        assert_eq!(s.threads[0].links.len(), 1);
        assert!(s.toast.as_ref().is_some_and(|t| t.message.contains("already linked")));
        // A bad link is refused with a hint.
        s.link_item("https://example.com/nope");
        assert_eq!(s.threads[0].links.len(), 1);
        assert!(s.toast.as_ref().is_some_and(|t| t.message.contains("Paste a GitHub")));
        // Unlinking takes it off.
        s.unlink_item(0);
        assert!(s.threads[0].links.is_empty());
    }
}
