//! Handing a pull request's trouble to an agent: failing checks with the end of their logs,
//! conflicts, or what reviewers asked for. It lands in the chat that already works on the pull
//! request, or a new one, as words to look over: nothing is sent until the person sends it.

use std::path::Path;

use rune::TextEdit;

use crate::links;
use crate::pr_detail::{DetailKey, Mergeable, PrCheck, PrDetail, PrStatus, Verdict, read_log};
use crate::pull_requests::{Checks, Review, gh_binary};
use crate::state::{EnvMode, Molly, Route};
use crate::thread::{ContextKind, ContextRef, LinkKind, Thread, ThreadLink};

/// The most failing checks whose logs go along: the rest are named.
const LOGS: usize = 3;
/// The most of one log an agent gets: its end, where a run says what went wrong.
const LOG_CHARS: usize = 16_000;

/// What stands between a pull request and merging that an agent can take on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrFix {
    Conflicts,
    Checks,
    Review,
}

impl PrFix {
    /// The one to take on first, in the order the page says where it stands.
    pub fn first(d: &PrDetail) -> Option<Self> {
        if !matches!(d.status, PrStatus::Open | PrStatus::Draft) {
            None
        } else if d.mergeable == Mergeable::Conflicts {
            Some(Self::Conflicts)
        } else if d.checks_rollup() == Some(Checks::Failing) {
            Some(Self::Checks)
        } else if d.review == Some(Review::ChangesRequested) {
            Some(Self::Review)
        } else {
            None
        }
    }

    pub fn label(self) -> &'static str {
        if self == Self::Review { "Answer in chat" } else { "Fix in chat" }
    }

    pub fn busy(self) -> &'static str {
        if self == Self::Checks { "Reading the logs" } else { "Opening the chat" }
    }

    /// The message waiting in the chat box.
    fn ask(self, d: &PrDetail) -> String {
        match self {
            Self::Conflicts => format!(
                "Resolve the conflicts between pull request #{} and {}, then push the result.",
                d.number, d.base
            ),
            Self::Checks => format!("Fix the failing checks on pull request #{}, then push the fix.", d.number),
            Self::Review => format!(
                "Go through the review comments on pull request #{}. Make the changes they ask for, then push them.",
                d.number
            ),
        }
    }
}

fn failing(d: &PrDetail) -> impl Iterator<Item = &PrCheck> {
    d.checks.iter().filter(|c| c.state == Checks::Failing)
}

/// The pull request with what the agent needs for `fix`.
fn context(d: &PrDetail, fix: PrFix) -> ContextRef {
    let mut context = d.context();
    let body = &mut context.body;
    body.push_str(&format!("\n\nWork on this pull request's own branch, {}. If this folder has another branch checked out, run `gh pr checkout {}` first.", d.head, d.url));
    match fix {
        PrFix::Conflicts => {}
        PrFix::Checks => {
            body.push_str("\n\nFailing checks:");
            for c in failing(d) {
                body.push_str(&format!("\n- {}: {} {}", c.full_name(), c.outcome, c.url));
            }
        }
        PrFix::Review => {
            for e in
                d.events.iter().filter(|e| e.verdict == Some(Verdict::ChangesRequested) && !e.body.trim().is_empty())
            {
                body.push_str(&format!("\n\n{} requested changes:\n{}", e.author, e.body.trim()));
            }
            for t in d.open_threads() {
                body.push_str(&format!("\n\nOn {}:", t.place()));
                for c in &t.comments {
                    body.push_str(&format!("\n{}: {}", c.author, c.body.trim()));
                }
            }
        }
    }
    context
}

/// The link a sent pull request leaves on its chat, so the chat shows how its checks go.
pub(crate) fn link_of(context: &ContextRef) -> Option<ThreadLink> {
    if context.kind != ContextKind::PullRequest {
        return None;
    }
    let number: u64 = context.title.strip_prefix('#')?.split(' ').next()?.parse().ok()?;
    // A company's own server stays in front of the repository's name (`links::parse`).
    let host = if context.source.matches('/').count() == 1 { "github.com/" } else { "" };
    let url = format!("https://{host}{}/pull/{number}", context.source);
    links::parse(&url).map(|(repo, number, kind)| links::placeholder(kind, &repo, number, &url))
}

/// A run's log without what gh and GitHub put before every line: the job, the step and the time.
/// A step's name stands on its own line where the step starts.
pub(crate) fn tidy_log(log: &str) -> String {
    let mut out = String::with_capacity(log.len());
    let mut step = "";
    for line in log.lines() {
        let mut parts = line.splitn(3, '\t');
        let words = match (parts.next(), parts.next(), parts.next()) {
            (Some(_), Some(at), Some(rest)) => {
                if at != step {
                    step = at;
                    if at != "UNKNOWN STEP" {
                        out.push_str(at);
                        out.push('\n');
                    }
                }
                rest
            }
            _ => line,
        };
        let words = words.trim_start_matches('\u{feff}');
        let words = words
            .split_once(' ')
            .filter(|(time, _)| time.ends_with('Z') && crate::pull_requests::parse_time(time).is_some())
            .map_or(words, |(_, rest)| rest);
        // Colours and other terminal codes: ESC [ … letter.
        let mut chars = words.chars();
        while let Some(c) = chars.next() {
            if c == '\u{1b}' {
                if chars.next() == Some('[') {
                    chars.by_ref().find(|c| ('\u{40}'..='\u{7e}').contains(c));
                }
            } else {
                out.push(c);
            }
        }
        out.push('\n');
    }
    out.pop();
    out
}

/// The end of a log, from the start of a line.
fn tail(log: &str) -> &str {
    let log = log.trim_end();
    let Some((from, _)) = log.char_indices().rev().nth(LOG_CHARS) else { return log };
    log[from..].split_once('\n').map_or(&log[from..], |(_, rest)| rest)
}

/// The failing checks' logs, those that can be read.
fn read_logs(gh: Option<&Path>, d: &PrDetail, dir: &str) -> Vec<ContextRef> {
    let Some(gh) = gh else { return Vec::new() };
    failing(d)
        .filter_map(|c| Some((c, links::run_id(&c.url)?)))
        .take(LOGS)
        .filter_map(|(c, run)| {
            let Ok((Some(0), out, _)) = read_log(gh, run, links::job_id(&c.url), dir) else { return None };
            let log = tidy_log(&out);
            let log = tail(&log);
            let lines = log.lines().count();
            (lines > 0).then(|| ContextRef::new(ContextKind::Log, c.full_name(), format!("{lines} lines"), log))
        })
        .collect()
}

impl Molly {
    /// The chat already working on a pull request: linked to it, or on its branch.
    pub fn chat_on(&self, d: &PrDetail) -> Option<usize> {
        self.chat_for(&d.repo(), d.number, &d.head)
    }

    /// The same, from what a row of the list knows.
    pub fn chat_for(&self, repo: &str, number: u64, head: &str) -> Option<usize> {
        let linked = |t: &Thread| {
            t.links.iter().any(|l| l.kind == LinkKind::PullRequest && l.number == number && l.repo == repo)
        };
        let here =
            || self.threads.iter().filter(|t| t.project == self.active_project && !t.archived && t.host.is_none());
        here().find(|t| linked(t)).or_else(|| here().find(|t| t.worktree_branch.as_deref() == Some(head))).map(|t| t.id)
    }

    /// The chat on a pull request, while its agent is working or what it did is being read.
    pub fn chat_fixing(&self, d: &PrDetail) -> Option<&Thread> {
        let settling = self.pr_detail.settling.map(|(id, _)| id);
        self.chat_on(d)
            .filter(|id| self.chat_busy(*id) || settling == Some(*id))
            .and_then(|id| self.threads.iter().find(|t| t.id == id))
    }

    /// The chat fixing the pull request on screen is done. The page reads what it did at once, and
    /// the news waits for that: a fix on the page says more than a notice.
    pub fn pr_holds_news(&mut self, id: usize, what: &'static str) -> bool {
        let here = self.watched_pr().is_some()
            && matches!(self.pr_shown(), Some(Ok(d)) if PrFix::first(d).is_some() && self.chat_on(d) == Some(id));
        if here {
            self.pr_detail.settling = Some((id, what));
            self.pr_detail.again_at = 0;
        }
        here
    }

    /// What about the open pull request is on its way to a chat.
    pub fn pr_fixing(&self) -> Option<PrFix> {
        self.pr_detail.fixing.as_ref().filter(|(key, _)| self.detail_key().as_ref() == Some(key)).map(|(_, fix)| *fix)
    }

    /// Puts what's wrong with the open pull request in a chat, ready to send.
    pub fn fix_pr(&mut self, fix: PrFix) {
        if self.pr_fixing().is_some() {
            return;
        }
        let Some(key) = self.detail_key() else { return };
        let Some(Ok(d)) = self.pr_shown() else { return };
        let d = d.clone();
        self.pr_detail.fixing = Some((key.clone(), fix));
        let gh = gh_binary();
        let dir = key.0.clone();
        let started = self.try_spawn_job(move || {
            let logs = if fix == PrFix::Checks { read_logs(gh.as_deref(), &d, &dir) } else { Vec::new() };
            let on_branch = crate::worktrees::current_branch(&dir).as_ref() == Some(&d.head);
            Box::new(move |s: &mut Molly| s.open_fix(&key, &d, fix, logs, on_branch))
        });
        if !started {
            self.pr_detail.fixing = None;
            self.notify(crate::pull_requests::NOT_STARTED);
        }
    }

    fn open_fix(&mut self, key: &DetailKey, d: &PrDetail, fix: PrFix, logs: Vec<ContextRef>, on_branch: bool) {
        if self.pr_detail.fixing.as_ref() != Some(&(key.clone(), fix)) {
            return;
        }
        self.pr_detail.fixing = None;
        // They went elsewhere meanwhile, which is a way of saying no.
        if self.route != Route::PullRequests || self.detail_key().as_ref() != Some(key) {
            return;
        }
        match self.chat_on(d) {
            Some(id) => self.open_chat(id),
            None => {
                self.start_new_chat();
                // The project's folder keeps the branch it's on, unless that's the one to fix.
                self.env_mode = if on_branch { EnvMode::Local } else { EnvMode::Worktree };
            }
        }
        self.sync_draft();
        let ask = fix.ask(d);
        let context = context(d, fix);
        // Asked again, the newest facts replace the earlier ones.
        self.composer_context.retain(|c| {
            c.kind != ContextKind::Log && !(c.kind == ContextKind::PullRequest && c.title == context.title)
        });
        self.composer_context.push(context);
        self.composer_context.extend(logs);
        let draft = self.composer.text.trim_end();
        if !draft.contains(&ask) {
            self.composer = TextEdit::new(if draft.is_empty() { ask } else { format!("{draft}\n\n{ask}") });
        }
        self.focus_composer_soon();
    }

    /// Links the pull requests a message brought to its chat, which then shows how they stand.
    pub(crate) fn link_sent_prs(&mut self, thread_id: usize, context: &[ContextRef]) {
        let Some(t) = self.threads.iter_mut().find(|t| t.id == thread_id) else { return };
        for link in context.iter().filter_map(link_of) {
            if !t.links.iter().any(|l| (l.kind, &l.repo, l.number) == (link.kind, &link.repo, link.number)) {
                t.links.push(link);
                self.links_at = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pr_detail::trouble_scene;

    fn page(fix: PrFix) -> Molly {
        let mut s = crate::tests::hermetic();
        trouble_scene(&mut s, fix);
        s
    }

    fn shown(s: &Molly) -> &PrDetail {
        s.pr_shown().unwrap().as_ref().unwrap()
    }

    #[test]
    fn the_first_thing_in_the_way_is_the_one_to_fix() {
        for fix in [PrFix::Conflicts, PrFix::Checks, PrFix::Review] {
            let mut s = page(fix);
            assert_eq!(PrFix::first(shown(&s)), Some(fix));
            let Some(Ok(d)) = s.pr_detail.cache.values_mut().next() else { panic!() };
            d.status = PrStatus::Merged;
            assert_eq!(PrFix::first(shown(&s)), None, "nothing stops one that's merged");
        }
        let mut s = crate::tests::hermetic();
        crate::pr_detail::scene(&mut s);
        assert_eq!(PrFix::first(shown(&s)), None);
    }

    #[test]
    fn a_fix_waits_in_a_new_chat_that_leaves_the_projects_folder_alone() {
        let mut s = page(PrFix::Checks);
        s.fix_pr(PrFix::Checks);
        assert_eq!((s.route, s.active_thread, s.env_mode), (Route::Chat, None, EnvMode::Worktree));
        assert_eq!(s.composer.text, "Fix the failing checks on pull request #412, then push the fix.");
        assert!(s.threads.is_empty(), "nothing is sent");
        let body = &s.composer_context[0].body;
        assert!(
            body.contains("own branch, retry-fetch") && body.contains("- CI / test (macos): Failure https://"),
            "{body}"
        );
        assert!(!body.contains("CI / lint"), "only what fails: {body}");
        // Pressed again, it says everything once.
        s.route = Route::PullRequests;
        s.fix_pr(PrFix::Checks);
        assert_eq!((s.composer_context.len(), s.composer.text.matches("Fix the").count()), (1, 1));
    }

    #[test]
    fn a_review_brings_what_was_asked_and_where() {
        let mut s = page(PrFix::Review);
        s.composer = TextEdit::new("My own words");
        s.fix_pr(PrFix::Review);
        assert!(s.composer.text.starts_with("My own words\n\nGo through the review comments"), "{}", s.composer.text);
        let body = &s.composer_context[0].body;
        assert!(
            body.contains("On src/net/fetch.rs:18:\nsam: This can wait") && body.contains("chloe: Good point"),
            "{body}"
        );
        assert!(body.contains("sam requested changes:\nNearly there."), "{body}");
        assert!(!body.contains("BASE_DELAY"), "a resolved comment is done with: {body}");
    }

    #[test]
    fn the_chat_that_works_on_the_pull_request_takes_the_fix() {
        let mut s = page(PrFix::Conflicts);
        let mut other = Thread::new(1, "Another".into(), s.active_project);
        other.links.push(links::placeholder(
            LinkKind::PullRequest,
            "acme/other",
            412,
            "https://github.com/acme/other/pull/412",
        ));
        s.threads.push(other);
        let mut on_branch = Thread::new(2, "On its branch".into(), s.active_project);
        on_branch.worktree_branch = Some("retry-fetch".into());
        s.threads.push(on_branch);
        s.fix_pr(PrFix::Conflicts);
        assert_eq!(s.active_thread, Some(2), "the same number elsewhere is another pull request");
        let mut linked = Thread::new(3, "Linked".into(), s.active_project);
        linked.links.push(links::placeholder(
            LinkKind::PullRequest,
            "acme/rocket",
            412,
            "https://github.com/acme/rocket/pull/412",
        ));
        s.threads.push(linked);
        s.route = Route::PullRequests;
        s.fix_pr(PrFix::Conflicts);
        assert_eq!(s.active_thread, Some(3));
    }

    #[test]
    fn leaving_the_page_while_logs_are_read_keeps_you_where_you_went() {
        let mut s = page(PrFix::Checks);
        s.defer_jobs();
        s.fix_pr(PrFix::Checks);
        assert_eq!(s.pr_fixing(), Some(PrFix::Checks));
        s.close_pr();
        s.finish_jobs();
        assert!(s.pr_detail.fixing.is_none() && s.route == Route::PullRequests && s.composer.text.is_empty());
    }

    #[test]
    fn a_sent_pull_request_is_linked_to_its_chat_once() {
        let mut s = page(PrFix::Checks);
        let context = shown(&s).context();
        assert_eq!(link_of(&context).unwrap().url, "https://github.com/acme/rocket/pull/412");
        s.threads.push(Thread::new(1, "Fix".into(), s.active_project));
        s.link_sent_prs(1, &[context.clone(), context]);
        assert_eq!(s.threads[0].links.len(), 1);
        let company = ContextRef::new(ContextKind::PullRequest, "#7 Fix", "git.acme.dev/team/rocket", "");
        assert_eq!(link_of(&company).unwrap().url, "https://git.acme.dev/team/rocket/pull/7");
        assert!(link_of(&ContextRef::new(ContextKind::Page, "#7 Fix", "a/b", "")).is_none());
    }

    #[test]
    fn a_log_reads_without_its_prefixes_and_keeps_its_end() {
        let log = "test\tRun tests\t\u{feff}2026-12-09T10:00:00.1234567Z \u{1b}[31merror\u{1b}[0m: it broke\ntest\tRun tests\t2026-12-09T10:00:01.0Z   at line 3\ntest\tUNKNOWN STEP\t2026-12-09T10:00:02.0Z \n";
        assert_eq!(tidy_log(log), "Run tests\nerror: it broke\n  at line 3\n");
        assert_eq!(tidy_log("Zebra crossing\nplain"), "Zebra crossing\nplain");
        let long: String = (0..9000).map(|n| format!("é line {n}\n")).collect();
        let end = tail(&long);
        assert!(end.starts_with("é line ") && end.ends_with("line 8999") && end.chars().count() <= LOG_CHARS);
    }
}
