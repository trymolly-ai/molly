//! The Pull requests page's data: open pull requests in the active project's GitHub repository,
//! read with GitHub's own CLI (`gh pr list`) as the user's own sign-in. Molly never sees a token:
//! signing in runs `gh auth login` in the Terminal tab. Reads run as background jobs and are
//! cached per project and filter, so a revisit shows the last answer while the next one loads.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::git_process::{LAST_WORDS, Said};
use crate::pr_detail::Mergeable;
use crate::state::{Molly, PrFilter, Route};
use crate::thread::ThreadStatus;

/// The fields `gh pr list --json` returns for each row.
pub const JSON_FIELDS: &str = "number,title,author,headRefName,baseRefName,isDraft,reviewDecision,reviewRequests,statusCheckRollup,mergeStateStatus,updatedAt,url";
/// How many pull requests a first read asks for, and how many each "Load more" adds.
const PAGE: usize = 50;
/// Up to this many rows are read at a glance, so there's nothing to filter or search.
const FEW: usize = 8;
/// How often the list on screen is read again, in seconds: while checks run, and otherwise.
const SOON: i64 = 30;
const LATER: i64 = 90;
/// Said when the system wouldn't start the background read.
pub(crate) const NOT_STARTED: &str = "Molly couldn’t start GitHub CLI. Try again.";

/// How long a read may take before Molly gives up on it.
const TIMEOUT: Duration = Duration::from_secs(30);
/// Where GitHub's CLI is installed from.
pub const INSTALL_URL: &str = "https://cli.github.com";
/// The official sign-in, typed into a new Terminal tab.
const SIGN_IN: &str = "gh auth login\r";

/// The combined state of a pull request's checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checks {
    Passing,
    Failing,
    Pending,
    /// Didn't run, or ended without a verdict, so it says nothing either way.
    Skipped,
}

/// GitHub distinguishes a required review from an absent decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review {
    Approved,
    ChangesRequested,
    Required,
}

impl Review {
    pub fn parse(value: Option<&str>) -> Option<Self> {
        match value {
            Some("APPROVED") => Some(Self::Approved),
            Some("CHANGES_REQUESTED") => Some(Self::ChangesRequested),
            Some("REVIEW_REQUIRED") => Some(Self::Required),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub branch: String,
    pub base: String,
    pub draft: bool,
    /// An app opened it, such as one that updates dependencies: nobody else will see to it.
    pub bot: bool,
    pub review: Option<Review>,
    /// Who was asked to review it and hasn't yet.
    pub asked: Vec<String>,
    /// `None` when the pull request has no checks.
    pub checks: Option<Checks>,
    /// The checks that failed.
    pub failed: Vec<String>,
    pub mergeable: Mergeable,
    /// Last update, in seconds since the Unix epoch.
    pub updated: Option<i64>,
    pub url: String,
}

/// What a pull request says it waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Something is wrong with it.
    Wrong,
    /// It waits for an answer or a review.
    Asks,
    Ready,
    /// Something else is at work: checks, an agent, another person.
    Moving,
    Draft,
}

/// The one line a row says about its pull request.
#[derive(Clone, Debug, PartialEq)]
pub struct Stands {
    pub words: String,
    pub mark: Mark,
    /// It needs the person looking. These come first, and only their marks have a colour.
    pub yours: bool,
}

impl Stands {
    fn new(words: impl Into<String>, mark: Mark, yours: bool) -> Self {
        Stands { words: words.into(), mark, yours }
    }
}

impl PullRequest {
    /// Where it stands, in the words its own page uses. `me` is who is looking, once known.
    /// Until then every one counts as theirs.
    fn stands(&self, me: Option<&str>) -> Stands {
        let mine = me.is_none_or(|me| me == self.author) || self.bot;
        let asked = me.is_some_and(|me| self.asked.iter().any(|who| who == me));
        if self.draft && !mine {
            return Stands::new("Draft", Mark::Draft, false);
        }
        if self.mergeable == Mergeable::Conflicts {
            return Stands::new(
                if self.base.is_empty() { "Conflicts".into() } else { format!("Conflicts with {}", self.base) },
                Mark::Wrong,
                mine,
            );
        }
        if self.checks == Some(Checks::Failing) {
            let words = match self.failed.as_slice() {
                [one] => format!("{one} failed"),
                [] => "Checks failed".into(),
                many => format!("{} checks failed", many.len()),
            };
            return Stands::new(words, Mark::Wrong, mine || asked);
        }
        if self.review == Some(Review::ChangesRequested) {
            return Stands::new("Changes requested", Mark::Wrong, mine);
        }
        if self.draft {
            return Stands::new("Draft", Mark::Draft, false);
        }
        if asked {
            return Stands::new("Waiting for your review", Mark::Asks, true);
        }
        if self.checks == Some(Checks::Pending) {
            return Stands::new("Checks running", Mark::Moving, false);
        }
        if self.review == Some(Review::Required) {
            return Stands::new("Waiting for a review", Mark::Moving, false);
        }
        match self.mergeable {
            Mergeable::Clean => Stands::new("Ready to merge", Mark::Ready, mine),
            Mergeable::Behind if !self.base.is_empty() => {
                Stands::new(format!("Behind {}", self.base), Mark::Moving, false)
            }
            Mergeable::Blocked => Stands::new("GitHub blocked merging", Mark::Moving, false),
            _ if self.review == Some(Review::Approved) => Stands::new("Approved", Mark::Moving, false),
            _ => Stands::new("Open", Mark::Moving, false),
        }
    }
}

/// Why a read listed nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum PrError {
    GhMissing,
    SignedOut,
    NotGitHub,
    Failed(String),
}

impl PrError {
    /// Why, in a sentence, beside an earlier answer that is still on screen.
    pub(crate) fn why(&self) -> String {
        match self {
            PrError::GhMissing => "GitHub CLI isn’t installed.".into(),
            PrError::SignedOut => "Sign in to GitHub to refresh.".into(),
            PrError::NotGitHub => "This folder isn’t a GitHub repository.".into(),
            PrError::Failed(why) => why.clone(),
        }
    }
}

pub type Listing = Result<Vec<PullRequest>, PrError>;
/// A project folder and a filter.
pub type Key = (String, PrFilter);

#[derive(Default)]
pub struct PrState {
    /// The last answer for each project and filter.
    pub cache: HashMap<Key, Listing>,
    /// Reads under way.
    pub pending: HashSet<Key>,
    /// Reads to start over once the one under way lands: something changed since it began.
    pub again: HashSet<Key>,
    pub stale: HashMap<Key, String>,
    /// What the page last asked for; `None` while the page is closed.
    pub shown: Option<Key>,
    /// How many rows to ask for, where "Load more" went past the first page.
    limits: HashMap<Key, usize>,
    /// Lists GitHub has more rows for: the last answer filled its limit.
    pub more: HashSet<Key>,
    /// Lists being read again with more rows.
    pub growing: HashSet<Key>,
    /// Lists to grow once the read under way lands.
    then_more: HashSet<Key>,
    /// Reads nobody asked for, which keep the list current: the page doesn't mention them.
    quiet: HashSet<Key>,
    /// When the list on screen is quietly read again.
    again_at: i64,
    /// The server a project's `origin` is on, for folders GitHub doesn't know. None without one.
    pub elsewhere: HashMap<String, Option<String>>,
    /// Who is signed in on each GitHub server.
    pub me: HashMap<String, String>,
}

impl PrState {
    fn limit(&self, key: &Key) -> usize {
        self.limits.get(key).copied().unwrap_or(PAGE)
    }

    /// Whether more rows are on their way for a list.
    pub fn loading_more(&self, key: &Key) -> bool {
        self.growing.contains(key) || self.then_more.contains(key)
    }

    pub fn finish(&mut self, key: Key, listing: Listing) {
        self.pending.remove(&key);
        self.growing.remove(&key);
        let quiet = self.quiet.remove(&key);
        if let Err(PrError::Failed(why)) = &listing {
            if quiet && matches!(self.cache.get(&key), Some(Ok(_))) {
                return;
            }
            if matches!(self.cache.get(&key), Some(Ok(rows)) if !rows.is_empty()) {
                self.stale.insert(key, why.clone());
                return;
            }
        }
        self.stale.remove(&key);
        if listing.as_ref().is_ok_and(|rows| rows.len() >= self.limit(&key)) {
            self.more.insert(key.clone());
        } else {
            self.more.remove(&key);
        }
        self.cache.insert(key, listing);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPr {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    author: Option<RawAuthor>,
    #[serde(default)]
    head_ref_name: String,
    #[serde(default)]
    base_ref_name: String,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    review_decision: Option<String>,
    /// People have a login, teams a name.
    #[serde(default)]
    review_requests: Option<Vec<RawAuthor>>,
    #[serde(default)]
    merge_state_status: String,
    #[serde(default)]
    status_check_rollup: Option<Vec<RawCheck>>,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    url: String,
}

#[derive(Deserialize)]
struct RawAuthor {
    #[serde(default)]
    login: String,
    #[serde(default)]
    is_bot: bool,
}

/// A `CheckRun` (`status` + `conclusion`) or a commit `StatusContext` (`state`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RawCheck {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    /// A check run's name and workflow, or a status's context.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub workflow_name: Option<String>,
    #[serde(default)]
    pub context: Option<String>,
    #[serde(default)]
    pub details_url: Option<String>,
    #[serde(default)]
    pub target_url: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub completed_at: Option<String>,
}

/// Leaves out each run a later run of the same check replaced. Runs of one check that overlap
/// are separate (a push and its pull request both start it) unless the earlier was cancelled. A
/// skipped run only replaces another skipped one, so it can't hide a failure.
pub(crate) fn latest(checks: Vec<RawCheck>) -> Vec<RawCheck> {
    // gh writes the year 1 for a time that hasn't come yet. These times sort as text.
    fn at(t: &Option<String>) -> &str {
        t.as_deref().filter(|t| !t.is_empty() && !t.starts_with("0001")).unwrap_or("9999")
    }
    let replaced = |old: &RawCheck| {
        checks.iter().any(|new| {
            (&old.context, &old.name, &old.workflow_name) == (&new.context, &new.name, &new.workflow_name)
                && at(&old.started_at) < at(&new.started_at)
                && (check_state(new) != Checks::Skipped || check_state(old) == Checks::Skipped)
                && (old.context.is_some()
                    || old.conclusion.as_deref() == Some("CANCELLED")
                    || at(&old.completed_at) <= at(&new.started_at))
        })
    };
    let keep: Vec<bool> = checks.iter().map(|c| !replaced(c)).collect();
    checks.into_iter().zip(keep).filter_map(|(c, keep)| keep.then_some(c)).collect()
}

pub(crate) fn check_state(c: &RawCheck) -> Checks {
    let some = |v: &Option<String>| v.as_deref().filter(|s| !s.is_empty()).map(str::to_ascii_uppercase);
    if let Some(state) = some(&c.state) {
        return match state.as_str() {
            "SUCCESS" => Checks::Passing,
            "FAILURE" | "ERROR" => Checks::Failing,
            _ => Checks::Pending,
        };
    }
    if some(&c.status).is_some_and(|s| s != "COMPLETED") {
        return Checks::Pending;
    }
    match some(&c.conclusion).as_deref() {
        Some("SUCCESS") => Checks::Passing,
        Some("NEUTRAL" | "SKIPPED") => Checks::Skipped,
        Some("FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE") => {
            Checks::Failing
        }
        _ => Checks::Pending,
    }
}

impl Checks {
    pub(crate) fn rollup(states: impl Iterator<Item = Self>) -> Option<Self> {
        states.reduce(|a, b| match (a, b) {
            (Self::Failing, _) | (_, Self::Failing) => Self::Failing,
            (Self::Pending, _) | (_, Self::Pending) => Self::Pending,
            (Self::Passing, _) | (_, Self::Passing) => Self::Passing,
            _ => Self::Skipped,
        })
    }
}

/// Reads `gh pr list --json` output.
pub fn parse(json: &str) -> Result<Vec<PullRequest>, serde_json::Error> {
    let raw: Vec<RawPr> = serde_json::from_str(json)?;
    Ok(raw
        .into_iter()
        .map(|r| {
            let checks = latest(r.status_check_rollup.unwrap_or_default());
            let name = |c: &RawCheck| c.name.clone().or_else(|| c.context.clone()).filter(|name| !name.is_empty());
            let author = r.author.unwrap_or(RawAuthor { login: String::new(), is_bot: false });
            PullRequest {
                number: r.number,
                title: r.title,
                // gh writes an app as `app/renovate`.
                author: author.login.trim_start_matches("app/").to_owned(),
                bot: author.is_bot,
                branch: r.head_ref_name,
                base: r.base_ref_name,
                draft: r.is_draft,
                review: Review::parse(r.review_decision.as_deref()),
                asked: r
                    .review_requests
                    .unwrap_or_default()
                    .into_iter()
                    .map(|who| who.login)
                    .filter(|login| !login.is_empty())
                    .collect(),
                failed: checks.iter().filter(|c| check_state(c) == Checks::Failing).filter_map(name).collect(),
                checks: Checks::rollup(checks.iter().map(check_state)),
                mergeable: Mergeable::parse("", &r.merge_state_status),
                updated: parse_time(&r.updated_at),
                url: r.url,
            }
        })
        .collect())
}

/// The `gh` arguments for a filter: up to `limit` open pull requests in the repository, narrowed
/// to the signed-in user's reviews, assignments or authored ones.
pub fn args(filter: PrFilter, limit: usize) -> Vec<String> {
    let limit = limit.to_string();
    let mut a = vec!["pr", "list", "--state", "open", "--limit", limit.as_str(), "--json", JSON_FIELDS];
    match filter {
        PrFilter::All => {}
        PrFilter::ReviewRequested => a.extend(["--search", "review-requested:@me"]),
        PrFilter::Assigned => a.extend(["--assignee", "@me"]),
        PrFilter::Created => a.extend(["--author", "@me"]),
    }
    a.into_iter().map(str::to_owned).collect()
}

/// Names a failed `gh pr list` from its exit code and what it printed.
pub fn classify(code: Option<i32>, stderr: &str) -> PrError {
    // gh exits 4 when a command needs a sign-in it doesn't have.
    if code == Some(4) {
        return PrError::SignedOut;
    }
    let lower = stderr.to_ascii_lowercase();
    // GitHub's own answer, not a failed name lookup.
    if lower.contains("could not resolve to a") {
        return PrError::Failed(
            "GitHub can’t find this repository or pull request, or your account doesn’t have access to it.".into(),
        );
    }
    if [
        "error connecting",
        "could not resolve",
        "no such host",
        "network is unreachable",
        "connection refused",
        "i/o timeout",
        "tls handshake timeout",
        "connection reset by peer",
        "unexpected eof",
    ]
    .iter()
    .any(|p| lower.contains(p))
    {
        return PrError::Failed("Can’t reach GitHub. Check your connection or VPN and try again.".into());
    }
    if lower.contains("rate limit") {
        return PrError::Failed("GitHub’s request limit was reached. Wait before trying again.".into());
    }
    // One from before a field or command that Molly asks for, as older Linux systems still have.
    if ["unknown json field", "unknown flag", "unknown command"].iter().any(|p| lower.contains(p)) {
        return PrError::Failed(
            "Your GitHub CLI is too old for this. Install a newer one from cli.github.com, then try again.".into(),
        );
    }
    let no_repo = ["no git remote", "not a git repository", "known github host", "unable to determine base repository"];
    if no_repo.iter().any(|p| lower.contains(p)) {
        return PrError::NotGitHub;
    }
    if ["bad credentials", "http 401", "gh auth login"].iter().any(|p| lower.contains(p)) {
        return PrError::SignedOut;
    }
    let line = stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("GitHub CLI returned no details. Check your connection and try again.");
    PrError::Failed(crate::git_actions::no_sign_in(line).chars().take(160).collect())
}

/// What stopped `gh`, when it's something Molly has words for; `None` leaves GitHub's own.
pub(crate) fn known(code: Option<i32>, stderr: &str) -> Option<String> {
    match classify(code, stderr) {
        PrError::SignedOut => Some("Sign in to GitHub, then try again.".into()),
        PrError::Failed(why) => (!crate::git_actions::no_sign_in(stderr).contains(&why)).then_some(why),
        PrError::GhMissing | PrError::NotGitHub => None,
    }
}

/// Whether a pull request matches every word of a search: `@author`, `#number`, or part of its
/// title, author, branch or number.
pub fn matches(pr: &PullRequest, query: &str) -> bool {
    let (title, by, branch) = (pr.title.to_lowercase(), pr.author.to_lowercase(), pr.branch.to_lowercase());
    query.to_lowercase().split_whitespace().all(|word| {
        if let Some(author) = word.strip_prefix('@') {
            return !author.is_empty() && by.contains(author);
        }
        let n = word.trim_start_matches('#');
        title.contains(word)
            || by.contains(word)
            || branch.contains(word)
            || (!n.is_empty() && pr.number.to_string().starts_with(n))
    })
}

/// Days since the Unix epoch of a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date (year, month, day) of a day since the Unix epoch.
pub(crate) fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Seconds since the Unix epoch of GitHub's UTC timestamps (`2026-12-09T08:30:00Z`).
pub fn parse_time(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + sec)
}

/// How long ago, briefly: `now`, `5m`, `2h`, `3d`, then a date after a week.
pub fn ago(then: i64, now: i64) -> String {
    let secs = (now - then).max(0);
    match secs {
        0..60 => "now".to_owned(),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        86_400..604_800 => format!("{}d", secs / 86_400),
        _ => {
            const MONTHS: [&str; 12] =
                ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
            let (y, m, d) = civil_from_days(then.div_euclid(86_400));
            let (this_year, _, _) = civil_from_days(now.div_euclid(86_400));
            let month = MONTHS[(m - 1) as usize];
            if y == this_year { format!("{month} {d}") } else { format!("{month} {d}, {y}") }
        }
    }
}

/// When `ago` next says something else, or `None` once it's a date.
pub(crate) fn ago_changes(then: i64, now: i64) -> Option<i64> {
    let secs = (now - then).max(0);
    let unit = match secs {
        0..3600 => 60,
        3600..86_400 => 3600,
        86_400..604_800 => 86_400,
        _ => return None,
    };
    Some(then + (secs / unit + 1) * unit)
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Words that go on a sentence, unless they start with a name's capitals (`CI failed`).
fn lower_first(words: &str) -> String {
    let mut chars = words.chars();
    match (chars.next(), chars.clone().next()) {
        (Some(first), Some(second)) if !second.is_uppercase() => first.to_lowercase().chain(chars).collect(),
        _ => words.to_owned(),
    }
}

/// A row in words, for someone who can't see it.
pub fn spoken(pr: &PullRequest, stands: &Stands, now: i64) -> String {
    let mut parts = vec![format!("#{} {}", pr.number, pr.title), lower_first(&stands.words)];
    if pr.draft && stands.mark != Mark::Draft {
        parts.push("draft".to_owned());
    }
    if !pr.author.is_empty() {
        parts.push(format!("by {}", pr.author));
    }
    if !pr.branch.is_empty() {
        parts.push(format!("branch {}", pr.branch));
    }
    if let Some(t) = pr.updated {
        parts.push(format!("updated {}", ago(t, now)));
    }
    parts.join(", ")
}

/// A filter's key on the page.
pub(crate) fn filter_key(filter: PrFilter) -> String {
    format!("pr-filter-{}", filter.label().to_ascii_lowercase().replace(' ', "-"))
}

/// GitHub's CLI, looked for where agents are (an app opened from Finder gets a minimal `PATH`).
pub(crate) fn gh_binary() -> Option<PathBuf> {
    // Tests never run the real gh: they stay hermetic and offline.
    #[cfg(test)]
    return TEST_GH.with_borrow(Clone::clone);
    #[cfg(not(test))]
    crate::agent::find_tool("gh")
}

#[cfg(test)]
thread_local!(
    /// The stand-in for gh in this test, if it uses one.
    pub(crate) static TEST_GH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) }
);

/// Runs `gh` in `dir` without a prompt or colour, giving up after `TIMEOUT`.
pub(crate) fn run_gh(gh: &Path, args: &[&str], dir: &str) -> std::io::Result<(Option<i32>, String, String)> {
    run_gh_within(gh, args, dir, TIMEOUT)
}

fn run_gh_within(
    gh: &Path,
    args: &[&str],
    dir: &str,
    limit: Duration,
) -> std::io::Result<(Option<i32>, String, String)> {
    let mut cmd = crate::desktop::command(gh);
    // It runs Git there.
    if !crate::trust::lets_git_run(cmd.current_dir(dir)) {
        return Err(std::io::Error::other(crate::trust::NO_GIT_YET));
    }
    let mut child = crate::agent::tool_env(&mut cmd)
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Read both pipes while waiting, so a long answer can't fill one and stall gh.
    let hear = |pipe: Option<Box<dyn Read + Send>>| {
        let said = Said::default();
        let hears = said.clone();
        (said, std::thread::spawn(move || pipe.map(|pipe| hears.listen(pipe, usize::MAX))))
    };
    let (out, out_read) = hear(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let (err, err_read) = hear(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let deadline = Instant::now() + limit;
    let mut ended = None;
    loop {
        if ended.is_none() {
            ended = child.try_wait()?.map(|status| (status, Instant::now()));
        }
        let late = Instant::now() > deadline;
        // Something gh started can outlive it and hold its pipes open. What gh said is there by then.
        if let Some((status, at)) = ended
            && (late || at.elapsed() >= LAST_WORDS || (out_read.is_finished() && err_read.is_finished()))
        {
            // A diff carries files as they are, so a byte that isn't UTF-8 mustn't lose the rest.
            let words = |said: Said| String::from_utf8_lossy(&said.take()).into_owned();
            return Ok((status.code(), words(out), words(err)));
        }
        if late {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "GitHub didn't answer in time."));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The server a pull request is on.
fn host(url: &str) -> Option<&str> {
    url.split("://").nth(1)?.split('/').next().filter(|host| !host.is_empty())
}

/// Who is signed in on the server a list came from.
fn who(rows: &[PullRequest], dir: &str) -> Option<(String, String)> {
    let host = host(&rows.first()?.url)?;
    let (code, out, _) = run_gh(&gh_binary()?, &["api", "--hostname", host, "user", "--jq", ".login"], dir).ok()?;
    let me = out.trim();
    (code == Some(0) && !me.is_empty()).then(|| (host.to_owned(), me.to_owned()))
}

/// Lists a project's open pull requests for a filter. Runs on a worker thread.
fn fetch(dir: &str, filter: PrFilter, limit: usize) -> Listing {
    let gh = gh_binary().ok_or(PrError::GhMissing)?;
    if let Some(why) = crate::project_folders::missing(dir) {
        return Err(PrError::Failed(why.to_owned()));
    }
    let args = args(filter, limit);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (code, stdout, stderr) = run_gh(&gh, &args, dir).map_err(|e| PrError::Failed(e.to_string()))?;
    if code != Some(0) {
        return Err(classify(code, &stderr));
    }
    parse(&stdout).map_err(|e| PrError::Failed(format!("Couldn't read gh's answer: {e}")))
}

impl Molly {
    /// The active project's folder and the chosen filter.
    pub fn pr_key(&self) -> Option<Key> {
        self.current_project().map(|p| (p.path.clone(), self.pr_filter))
    }

    /// Rereads the page's pull requests in the background; the last answer stays on screen
    /// until the new one lands.
    pub fn refresh_pull_requests(&mut self) {
        let Some(key) = self.pr_key() else {
            return;
        };
        self.prs.shown = Some(key.clone());
        self.prs.quiet.remove(&key);
        self.read_pull_requests(key);
        self.look_for_pr_work();
    }

    /// Keeps the list current while you look at it (`clock::tick`).
    pub fn watch_prs(&mut self, now: i64) -> bool {
        if !self.prs_on_screen() || now < self.prs.again_at {
            return false;
        }
        let Some(key) = self.pr_key().filter(|key| !self.prs.pending.contains(key)) else { return false };
        self.prs.again_at = now + LATER;
        self.prs.quiet.insert(key.clone());
        self.read_pull_requests(key);
        self.look_for_pr_work();
        true
    }

    /// When the list wants its next look, for the frame clock's wake.
    pub fn next_prs_wake(&self, now: i64) -> Option<i64> {
        self.prs_on_screen().then(|| self.prs.again_at.max(now + 1))
    }

    fn prs_on_screen(&self) -> bool {
        self.route == Route::PullRequests && self.pr_detail.open.is_none() && self.molly_in_front()
            // One that failed comes back by itself once GitHub answers.
            && matches!(self.pr_listing(), Some(Ok(_) | Err(PrError::Failed(_))))
    }

    /// Where a row's pull request stands: with the agent that is fixing it, or on GitHub.
    pub fn pr_stands(&self, pr: &PullRequest) -> Stands {
        let me = host(&pr.url).and_then(|host| self.prs.me.get(host)).map(String::as_str);
        let stands = pr.stands(me);
        if stands.mark != Mark::Wrong {
            return stands;
        }
        let repo = crate::links::parse(&pr.url).map(|(repo, _, _)| repo).unwrap_or_default();
        let chat = self.chat_for(&repo, pr.number, &pr.branch).filter(|id| self.chat_busy(*id));
        match chat.and_then(|id| self.threads.iter().find(|t| t.id == id)) {
            Some(t) if t.status == ThreadStatus::Waiting => Stands::new("An agent needs your answer", Mark::Asks, true),
            Some(_) => Stands::new("An agent is working on it", Mark::Moving, false),
            None => stands,
        }
    }

    /// Whether the person looking opened it.
    pub fn pr_is_mine(&self, pr: &PullRequest) -> bool {
        host(&pr.url).and_then(|host| self.prs.me.get(host)) == Some(&pr.author)
    }

    /// The rows the search leaves, those that need you first.
    pub fn pr_rows_in_order(&self) -> Vec<(&PullRequest, Stands)> {
        let Some(Ok(rows)) = self.pr_listing() else { return Vec::new() };
        let mut rows: Vec<_> = rows
            .iter()
            .filter(|pr| matches(pr, self.pr_search.text.trim()))
            .map(|pr| (pr, self.pr_stands(pr)))
            .collect();
        rows.sort_by_key(|(_, stands)| !stands.yours);
        rows
    }

    /// Whether there are enough rows to need filters and a search, or one is in use.
    pub fn prs_have_a_bar(&self) -> bool {
        self.pr_filter != PrFilter::All
            || !self.pr_search.text.is_empty()
            || matches!(self.pr_listing(), Some(Ok(rows)) if rows.len() > FEW)
    }

    fn read_pull_requests(&mut self, key: Key) {
        if !self.prs.pending.insert(key.clone()) {
            return;
        }
        let limit = self.prs.limit(&key);
        let (dir, filter) = key.clone();
        let read = key.clone();
        let known: HashSet<String> = self.prs.me.keys().cloned().collect();
        let started = self.try_spawn_job(move || {
            let listing = fetch(&dir, filter, limit);
            let who = listing
                .as_ref()
                .ok()
                .filter(|rows| rows.first().and_then(|pr| host(&pr.url)).is_some_and(|host| !known.contains(host)))
                .and_then(|rows| who(rows, &dir));
            let elsewhere = (listing == Err(PrError::NotGitHub)).then(|| {
                let origin = crate::git_actions::git(&dir, &["remote", "get-url", "origin"]);
                (dir, origin.map(|origin| crate::github_sign_in::host(Some(&origin))))
            });
            Box::new(move |s: &mut Molly| {
                s.prs.me.extend(who);
                s.prs.elsewhere.extend(elsewhere);
                s.land_pull_requests(read, listing);
            })
        });
        if !started {
            self.land_pull_requests(key, Err(PrError::Failed(NOT_STARTED.into())));
        }
    }

    fn land_pull_requests(&mut self, key: Key, listing: Listing) {
        let moving = match &listing {
            Ok(rows) => rows.iter().any(|pr| pr.checks == Some(Checks::Pending)),
            Err(_) => true,
        };
        self.prs.again_at = crate::clock::now() + if moving { SOON } else { LATER };
        self.prs.finish(key.clone(), listing);
        let grow = self.prs.then_more.remove(&key);
        let again = self.prs.again.remove(&key);
        if !(grow && self.grow_pull_requests(&key)) && again {
            self.read_pull_requests(key);
        }
    }

    /// Reads the next page of the list on screen; the rows already there stay.
    pub fn load_more_pull_requests(&mut self) {
        let Some(key) = self.pr_key() else { return };
        if self.prs.pending.contains(&key) {
            if !self.prs.growing.contains(&key) {
                self.prs.then_more.insert(key);
            }
            return;
        }
        self.grow_pull_requests(&key);
    }

    /// Starts reading one more page of a list, if GitHub has one.
    fn grow_pull_requests(&mut self, key: &Key) -> bool {
        let Some(Ok(rows)) = self.prs.cache.get(key).filter(|_| self.prs.more.contains(key)) else {
            return false;
        };
        let limit = rows.len() + PAGE;
        self.prs.limits.insert(key.clone(), limit);
        self.prs.growing.insert(key.clone());
        self.read_pull_requests(key.clone());
        true
    }

    /// Rereads after a change on GitHub. A read already under way may have missed it, so another
    /// follows that one.
    pub(crate) fn reread_pull_requests(&mut self, key: Key) {
        if self.prs.pending.contains(&key) {
            self.prs.again.insert(key);
        } else {
            self.read_pull_requests(key);
        }
    }

    pub fn set_pr_filter(&mut self, filter: PrFilter) {
        self.pr_filter = filter;
        self.refresh_pull_requests();
    }

    /// Refreshes when the page opens or its project changes under it. Called from `poll`;
    /// returns whether a read started.
    pub fn sync_pull_requests(&mut self) -> bool {
        let want = if self.route == Route::PullRequests { self.pr_key() } else { None };
        if want == self.prs.shown {
            return false;
        }
        let open = want.is_some();
        self.prs.shown = want;
        if open {
            self.refresh_pull_requests();
            self.sync_open_pr();
        }
        open
    }

    /// The answer for the page: `None` until the first read lands.
    pub fn pr_listing(&self) -> Option<&Listing> {
        self.prs.cache.get(&self.pr_key()?)
    }

    /// Whether a read someone asked for is under way.
    pub fn pr_loading(&self) -> bool {
        self.pr_key().is_some_and(|k| self.prs.pending.contains(&k) && !self.prs.quiet.contains(&k))
    }

    /// Opens a pull request (or any page) in Molly's own Browser tab.
    pub fn open_pr_page(&mut self, url: &str) {
        self.route = Route::Chat;
        self.open_in_browser(url);
    }

    /// Runs GitHub's own sign-in in a new Terminal tab, which can ask for a company's server.
    pub fn sign_in_to_github_server(&mut self) {
        self.run_in_new_terminal(SIGN_IN);
    }
}

/// The page with sample rows, or signed out (`--scene prs`, `prs-light`, `prs-signed-out`).
/// Fixture scenes only; never default state.
pub fn scene(s: &mut Molly, signed_out: bool) {
    s.projects.push(crate::state::Project { id: 901, name: "rocket".into(), path: "/fixture/rocket".into() });
    s.active_project = Some(901);
    s.route = Route::PullRequests;
    let now = now();
    s.prs.me.insert("github.com".into(), "chloe".into());
    let pr =
        |number: u64, title: &str, branch: &str, author: &str, draft: bool, review, checks, ago: i64| PullRequest {
            number,
            title: title.into(),
            author: author.into(),
            bot: author == "renovate",
            branch: branch.into(),
            base: "main".into(),
            draft,
            review,
            asked: if author == "sam" { vec!["chloe".into()] } else { Vec::new() },
            checks,
            failed: if checks == Some(Checks::Failing) { vec!["test (macos)".into()] } else { Vec::new() },
            mergeable: if review == Some(Review::Approved) { Mergeable::Clean } else { Mergeable::Blocked },
            updated: Some(now - ago),
            url: format!("https://github.com/acme/rocket/pull/{number}"),
        };
    let listing = if signed_out {
        Err(PrError::SignedOut)
    } else {
        Ok(vec![
            pr(
                412,
                "Retry fetch with exponential backoff",
                "retry-fetch",
                "chloe",
                false,
                Some(Review::Approved),
                Some(Checks::Passing),
                2 * 3600,
            ),
            pr(
                409,
                "Stream tool output into the timeline as it arrives",
                "stream-tools",
                "sam",
                false,
                None,
                Some(Checks::Pending),
                40 * 60,
            ),
            pr(401, "New config parser", "parser-v2", "ana", true, None, Some(Checks::Failing), 3 * 86_400),
            pr(
                388,
                "Bump serde and friends",
                "deps",
                "renovate",
                false,
                Some(Review::ChangesRequested),
                None,
                12 * 86_400,
            ),
        ])
    };
    let key = ("/fixture/rocket".to_owned(), s.pr_filter);
    s.prs.cache.insert(key.clone(), listing);
    s.prs.shown = Some(key);
    // An agent's work waits on a branch of its own.
    s.pr_create.waiting.insert("/fixture/rocket".into(), "steady-clock".into());
}

/// The same project with nothing open, to see the empty state's filter bar.
pub fn empty_scene(s: &mut Molly) {
    scene(s, false);
    let key = ("/fixture/rocket".to_owned(), s.pr_filter);
    s.prs.cache.insert(key, Ok(Vec::new()));
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"[
      {"number": 412, "title": "Retry fetch with backoff", "author": {"login": "chloe", "name": "Chloe"},
       "headRefName": "retry-fetch", "isDraft": false, "reviewDecision": "APPROVED", "baseRefName": "main", "mergeStateStatus": "CLEAN",
       "statusCheckRollup": [
         {"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "SUCCESS"},
         {"__typename": "StatusContext", "context": "ci/lint", "state": "SUCCESS"}
       ],
       "updatedAt": "2026-12-09T10:00:00Z", "url": "https://github.com/acme/rocket/pull/412"},
      {"number": 7, "title": "Draft: new parser", "author": {"login": "sam"}, "headRefName": "parser",
       "isDraft": true, "reviewDecision": "", "statusCheckRollup": [
         {"__typename": "CheckRun", "status": "IN_PROGRESS", "conclusion": ""},
         {"__typename": "CheckRun", "status": "COMPLETED", "conclusion": "SKIPPED"}
       ], "updatedAt": "2026-11-01T00:00:00Z", "url": "https://github.com/acme/rocket/pull/7"},
      {"number": 9, "title": "Bump deps", "author": null, "headRefName": "deps", "isDraft": false,
       "reviewDecision": "CHANGES_REQUESTED", "statusCheckRollup": [
         {"__typename": "CheckRun", "status": "COMPLETED", "conclusion": "SUCCESS"},
         {"__typename": "CheckRun", "name": "build", "status": "COMPLETED", "conclusion": "TIMED_OUT"},
         {"__typename": "StatusContext", "state": "PENDING"}
       ], "updatedAt": "2025-03-04T05:06:07Z", "url": "https://github.com/acme/rocket/pull/9"},
      {"number": 10, "title": "Docs", "author": {"login": "ana"}, "headRefName": "docs", "isDraft": false,
       "reviewDecision": null, "statusCheckRollup": [], "updatedAt": "", "url": "https://github.com/acme/rocket/pull/10"}
    ]"#;

    #[test]
    fn parses_gh_pr_list_json() {
        let prs = parse(FIXTURE).unwrap();
        assert_eq!(prs.len(), 4);
        let p = &prs[0];
        assert_eq!(
            (p.number, p.title.as_str(), p.author.as_str(), p.branch.as_str()),
            (412, "Retry fetch with backoff", "chloe", "retry-fetch")
        );
        assert_eq!((p.draft, p.review, p.checks), (false, Some(Review::Approved), Some(Checks::Passing)));
        assert_eq!(p.url, "https://github.com/acme/rocket/pull/412");
        assert_eq!(p.updated, parse_time("2026-12-09T10:00:00Z"));
        // Running checks are pending; skipped ones pass.
        assert_eq!((prs[1].draft, prs[1].review, prs[1].checks), (true, None, Some(Checks::Pending)));
        // Any failure fails the lot, even with others pending; a deleted author is blank.
        assert_eq!(
            (prs[2].author.as_str(), prs[2].review, prs[2].checks),
            ("", Some(Review::ChangesRequested), Some(Checks::Failing))
        );
        assert_eq!((prs[3].checks, prs[3].updated), (None, None));
        assert_eq!(parse("[]").unwrap(), Vec::new());
        assert!(parse("not json").is_err());
    }

    #[test]
    fn skipped_checks_havent_passed_and_a_rerun_replaces_the_run_before_it() {
        let run = |name: &str, conclusion: &str, from: &str, to: &str| {
            let status = if to.is_empty() { "QUEUED" } else { "COMPLETED" };
            let at =
                |t: &str| if t.is_empty() { "0001-01-01T00:00:00Z".to_owned() } else { format!("2026-12-09T{t}:00Z") };
            format!(
                r#"{{"name": "{name}", "workflowName": "CI", "status": "{status}", "conclusion": "{conclusion}", "startedAt": "{}", "completedAt": "{}"}}"#,
                at(from),
                at(to)
            )
        };
        let rollup = |runs: &[String]| {
            parse(&format!(r#"[{{"number": 1, "statusCheckRollup": [{}]}}]"#, runs.join(","))).unwrap()[0].checks
        };
        let skipped = run("docs", "SKIPPED", "10:00", "10:00");
        assert_eq!(rollup(std::slice::from_ref(&skipped)), Some(Checks::Skipped));
        assert_eq!(rollup(&[skipped.clone(), run("test", "SUCCESS", "10:00", "10:05")]), Some(Checks::Passing));
        assert_eq!(rollup(&[skipped, run("test", "FAILURE", "10:00", "10:05")]), Some(Checks::Failing));
        // In whatever order GitHub lists them.
        let (failed, passed) = (run("test", "FAILURE", "10:00", "10:05"), run("test", "SUCCESS", "10:10", "10:15"));
        assert_eq!(rollup(&[failed.clone(), passed.clone()]), Some(Checks::Passing));
        assert_eq!(rollup(&[passed.clone(), failed.clone()]), Some(Checks::Passing));
        assert_eq!(
            rollup(&[failed.clone(), run("test", "", "", "")]),
            Some(Checks::Pending),
            "a rerun that hasn't started is still the newest"
        );
        assert_eq!(rollup(&[passed, run("test", "FAILURE", "10:20", "10:25")]), Some(Checks::Failing));
        // A push stops the run before it, so they overlap.
        assert_eq!(
            rollup(&[run("test", "CANCELLED", "10:00", "10:12"), run("test", "SUCCESS", "10:10", "10:15")]),
            Some(Checks::Passing)
        );
        // A later run that was skipped says nothing about the one that failed.
        assert_eq!(rollup(&[failed.clone(), run("test", "SKIPPED", "10:20", "10:20")]), Some(Checks::Failing));
        // Two at the same time are two checks (a push and its pull request), and both count.
        assert_eq!(rollup(&[failed, run("test", "SUCCESS", "10:01", "10:04")]), Some(Checks::Failing));
    }

    #[test]
    fn filters_map_to_gh_arguments() {
        let base = ["pr", "list", "--state", "open", "--limit", "50", "--json", JSON_FIELDS];
        assert_eq!(args(PrFilter::All, PAGE), base);
        assert_eq!(args(PrFilter::All, 100)[5], "100");
        let tail = |f| args(f, PAGE)[base.len()..].to_vec();
        assert_eq!(tail(PrFilter::ReviewRequested), ["--search", "review-requested:@me"]);
        assert_eq!(tail(PrFilter::Assigned), ["--assignee", "@me"]);
        assert_eq!(tail(PrFilter::Created), ["--author", "@me"]);
    }

    #[test]
    fn a_row_says_what_it_needs_from_you() {
        let raw = |fields: &str| {
            parse(&format!(r#"[{{"number": 1, "title": "One", "author": {{"login": "chloe"}}, "baseRefName": "main", "url": "https://github.com/acme/rocket/pull/1"{fields}}}]"#)).unwrap().remove(0)
        };
        let says = |fields: &str, me: &str| {
            let stands = raw(fields).stands(Some(me));
            (stands.words, stands.yours)
        };
        let failed = r#", "statusCheckRollup": [{"name": "test", "status": "COMPLETED", "conclusion": "FAILURE"}, {"name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS"}]"#;
        let running = r#", "statusCheckRollup": [{"name": "test", "status": "IN_PROGRESS"}]"#;
        let asked = r#", "reviewRequests": [{"__typename": "User", "login": "sam"}, {"__typename": "Team", "name": "Core", "slug": "core"}]"#;
        let yes = |words: &str| (words.to_owned(), true);
        let no = |words: &str| (words.to_owned(), false);
        assert_eq!(says(failed, "chloe"), yes("test failed"));
        assert_eq!(says(failed, "sam"), no("test failed"), "someone else sees to it");
        assert_eq!(says(&failed.replace("SUCCESS", "ERROR"), "chloe"), yes("2 checks failed"));
        assert_eq!(says(r#", "mergeStateStatus": "DIRTY""#, "chloe"), yes("Conflicts with main"));
        assert_eq!(says(r#", "reviewDecision": "CHANGES_REQUESTED""#, "chloe"), yes("Changes requested"));
        assert_eq!(says(&format!("{asked}{running}"), "sam"), yes("Waiting for your review"));
        assert_eq!(says(r#", "mergeStateStatus": "BLOCKED""#, "chloe"), no("GitHub blocked merging"));
        assert_eq!(says(running, "chloe"), no("Checks running"));
        assert_eq!(says(r#", "reviewDecision": "REVIEW_REQUIRED""#, "chloe"), no("Waiting for a review"));
        assert_eq!(says(r#", "isDraft": true"#, "chloe"), no("Draft"));
        // Nobody else sees to what an app opened.
        let mut bot = raw(failed);
        (bot.author, bot.bot) = ("renovate".into(), true);
        assert!(bot.stands(Some("chloe")).yours && !bot.stands(Some("chloe")).words.is_empty());
        let mut ready = raw("");
        ready.mergeable = Mergeable::Clean;
        assert_eq!(ready.stands(Some("chloe")), Stands::new("Ready to merge", Mark::Ready, true));
        assert_eq!(ready.stands(Some("sam")), Stands::new("Ready to merge", Mark::Ready, false));
    }

    #[test]
    fn a_row_says_when_its_agent_works_or_asks() {
        let mut s = crate::tests::hermetic();
        scene(&mut s, false);
        let mut t = crate::thread::Thread::new(90, "Answer the review".into(), s.active_project);
        (t.worktree_branch, t.status) = (Some("deps".into()), ThreadStatus::Working);
        s.threads.push(t);
        let said = |s: &Molly| {
            s.pr_rows_in_order().iter().map(|(pr, stands)| (pr.number, stands.words.clone())).collect::<Vec<_>>()
        };
        assert_eq!(
            said(&s)[2..],
            [(401, "Draft".to_owned()), (388, "An agent is working on it".to_owned())],
            "it moves out of your way"
        );
        s.threads[0].status = ThreadStatus::Waiting;
        assert_eq!(said(&s)[2], (388, "An agent needs your answer".to_owned()));
        s.threads[0].status = ThreadStatus::Idle;
        assert_eq!(said(&s)[2], (388, "Changes requested".to_owned()));
    }

    #[test]
    fn the_list_keeps_itself_current_without_saying_so() {
        let mut s = crate::tests::hermetic();
        scene(&mut s, false);
        s.defer_jobs();
        assert!(s.watch_prs(1) && !s.watch_prs(LATER * 2), "one read at a time");
        assert!(!s.pr_loading(), "nobody asked, so the page doesn't mention it");
        let key = s.pr_key().unwrap();
        s.land_pull_requests(key.clone(), Err(PrError::Failed("Offline".into())));
        assert!(
            s.prs.stale.is_empty() && matches!(s.pr_listing(), Some(Ok(rows)) if rows.len() == 4),
            "it tries again later"
        );
        assert!(s.next_prs_wake(0).unwrap() >= crate::clock::now() + SOON - 1);
        // One that never worked comes back by itself too.
        s.prs.cache.insert(key.clone(), Err(PrError::Failed("Offline".into())));
        s.prs.again_at = 0;
        assert!(s.watch_prs(1) && !s.pr_loading());
        s.land_pull_requests(key, Ok(rows(1)));
        assert!(matches!(s.pr_listing(), Some(Ok(_))));
        s.pr_detail.open = Some(412);
        assert_eq!(s.next_prs_wake(0), None, "the open pull request has its own");
        s.pr_detail.open = None;
        s.window_focused(None, false);
        assert_eq!(s.next_prs_wake(0), None, "another app is in front");
    }

    #[test]
    fn an_empty_list_offers_the_work_that_waits_and_nothing_else() {
        use rune::{Env, Runtime};
        let mut s = crate::tests::hermetic();
        scene(&mut s, false);
        let key = s.pr_key().unwrap();
        s.prs.cache.insert(key.clone(), Ok(Vec::new()));
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(
            rt.find("pr-create-first").is_some() && rt.find("pr-create-open").is_none(),
            "one button, where you look"
        );
        rt.update(|s, _| s.pr_create.waiting.clear());
        rt.frame(0.0);
        assert!(rt.find("pr-empty").is_some() && rt.find("pr-create-first").is_none());
        rt.update(|s, _| {
            scene(s, false);
            s.prs.cache.remove(&key);
            s.prs.pending.insert(key.clone());
        });
        rt.frame(0.0);
        assert!(rt.find("pr-loading").is_some() && rt.find("pr-create-open").is_none(), "not before the answer");
    }

    #[test]
    fn failures_name_their_cause() {
        let login = "To get started with GitHub CLI, please run:  gh auth login\nAlternatively, populate the GH_TOKEN environment variable";
        assert_eq!(classify(Some(4), login), PrError::SignedOut);
        assert_eq!(classify(Some(1), "HTTP 401: Bad credentials (https://api.github.com/graphql)"), PrError::SignedOut);
        assert_eq!(classify(Some(1), "no git remotes found"), PrError::NotGitHub);
        assert_eq!(
            classify(
                Some(1),
                "none of the git remotes configured for this repository point to a known GitHub host. To tell gh about a new GitHub host, please use `gh auth login`"
            ),
            PrError::NotGitHub
        );
        assert_eq!(
            classify(Some(1), "fatal: not a git repository (or any of the parent directories): .git"),
            PrError::NotGitHub
        );
        assert_eq!(
            classify(Some(1), "\nerror connecting to api.github.com\ncheck your internet connection"),
            PrError::Failed("Can’t reach GitHub. Check your connection or VPN and try again.".into())
        );
        assert!(matches!(classify(None, ""), PrError::Failed(_)));
        // As version 2.4 answers, which Ubuntu 22.04 installs.
        assert_eq!(
            classify(Some(1), "Unknown JSON field: \"autoMergeRequest\"\nAvailable fields:\n  additions\n  assignees"),
            PrError::Failed(
                "Your GitHub CLI is too old for this. Install a newer one from cli.github.com, then try again.".into()
            )
        );
        for secret in
            ["me:TOKEN123@example.com/a", "me:TOK/EN123@example.com/a", "example.com/a?private_token=TOKEN123"]
        {
            let secret = format!("no pushes to https://{secret}");
            assert_eq!(classify(Some(1), &secret), PrError::Failed("no pushes to https://example.com/a".into()));
            assert_eq!(known(Some(1), &secret), None);
        }
        assert_eq!(known(Some(1), "GraphQL: Something is off (mergePullRequest)"), None);
        let PrError::Failed(why) =
            classify(Some(1), "GraphQL: Could not resolve to a Repository with the name 'acme/rocket'. (repository)")
        else {
            panic!()
        };
        assert!(why.contains("access") && !why.contains("reach"), "{why}");
    }

    #[test]
    fn search_matches_title_number_and_branch() {
        let prs = parse(FIXTURE).unwrap();
        let hits = |q: &str| prs.iter().filter(|p| matches(p, q)).map(|p| p.number).collect::<Vec<_>>();
        assert_eq!(hits(""), [412, 7, 9, 10]);
        assert_eq!(hits("BACKOFF"), [412]);
        assert_eq!(hits("@CHLOE"), [412]);
        assert_eq!(hits("sam"), [7]);
        assert!(hits("@").is_empty());
        assert_eq!(hits("#41"), [412]);
        assert_eq!(hits("parser"), [7]);
        assert_eq!(hits("deps"), [9]);
        assert!(hits("zzz").is_empty());
        // Words combine, in any order, and each has to match.
        assert_eq!(hits("@chloe retry #412"), [412]);
        assert_eq!(hits("backoff retry"), [412]);
        assert!(hits("@sam retry").is_empty());
        assert!(hits("#7 @chloe").is_empty());
    }

    #[test]
    fn times_read_as_ago_then_dates() {
        let now = parse_time("2026-12-09T12:00:00Z").unwrap();
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(parse_time("garbage"), None);
        assert_eq!(ago(now - 20, now), "now");
        assert_eq!(ago(now - 5 * 60, now), "5m");
        assert_eq!(ago(now - 2 * 3600, now), "2h");
        assert_eq!(ago(now - 3 * 86_400, now), "3d");
        assert_eq!(ago(parse_time("2026-11-01T00:00:00Z").unwrap(), now), "Nov 1");
        assert_eq!(ago(parse_time("2025-03-04T05:06:07Z").unwrap(), now), "Mar 4, 2025");
        // A clock behind GitHub's still reads as just now.
        assert_eq!(ago(now + 30, now), "now");
    }

    #[test]
    fn a_row_is_spoken_with_what_it_needs_first() {
        let prs = parse(FIXTURE).unwrap();
        let now = parse_time("2026-12-09T12:00:00Z").unwrap();
        let said = |at: usize| spoken(&prs[at], &prs[at].stands(None), now);
        assert_eq!(said(0), "#412 Retry fetch with backoff, ready to merge, by chloe, branch retry-fetch, updated 2h");
        assert_eq!(said(1), "#7 Draft: new parser, draft, by sam, branch parser, updated Nov 1");
        assert_eq!(said(2), "#9 Bump deps, build failed, branch deps, updated Mar 4, 2025");
        assert_eq!(said(3), "#10 Docs, open, by ana, branch docs");
    }

    /// `count` rows, newest first.
    fn rows(count: u64) -> Vec<PullRequest> {
        let list: Vec<String> =
            (1..=count).rev().map(|n| format!(r#"{{"number": {n}, "title": "Change {n}"}}"#)).collect();
        parse(&format!("[{}]", list.join(","))).unwrap()
    }

    #[test]
    fn a_full_page_offers_more_and_a_failed_one_keeps_offering() {
        use rune::{Env, Runtime};
        let mut s = crate::tests::hermetic();
        scene(&mut s, false);
        let key = s.pr_key().unwrap();
        s.load_more_pull_requests();
        assert!(s.prs.pending.is_empty() && s.prs.limits.is_empty(), "a short list has no more");
        s.prs.finish(key.clone(), Ok(rows(50)));
        s.defer_jobs();
        s.load_more_pull_requests();
        assert_eq!(s.prs.limit(&key), 100);
        assert!(s.pr_loading() && s.prs.loading_more(&key));
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.frame(0.0);
        let shows = |rt: &Runtime<Molly>, key: &str| rt.elements().into_iter().any(|e| e.key.as_deref() == Some(key));
        assert!(shows(&rt, "pr-row-50") && shows(&rt, "pr-load-more"), "the rows stay while more load");
        assert!(rt.find("pr-cached").is_none(), "nothing pushes the list down");
        // It failed: the rows and the button are still there, and it asks for the same page again.
        rt.update(|s, _| {
            s.prs.finish(key.clone(), Err(PrError::Failed("Offline".into())));
            assert!(s.prs.more.contains(&key) && !s.prs.loading_more(&key));
            s.load_more_pull_requests();
            assert_eq!(s.prs.limit(&key), 100);
            s.prs.finish(key.clone(), Ok(rows(70)));
        });
        rt.frame(0.0);
        assert!(!shows(&rt, "pr-load-more"), "that was all of them");
        // A refresh asks for as many as are on screen.
        assert_eq!(rt.state.prs.limit(&key), 100);
    }

    #[test]
    fn load_more_pressed_during_a_refresh_follows_it() {
        let mut s = crate::tests::hermetic();
        scene(&mut s, false);
        let key = s.pr_key().unwrap();
        s.prs.finish(key.clone(), Ok(rows(50)));
        s.defer_jobs();
        s.refresh_pull_requests();
        s.load_more_pull_requests();
        assert_eq!(s.prs.limit(&key), 50, "the refresh under way asked for one page");
        assert!(s.prs.loading_more(&key));
        s.land_pull_requests(key.clone(), Ok(rows(50)));
        assert_eq!(s.prs.limit(&key), 100);
        assert!(s.prs.growing.contains(&key) && s.pr_loading());
    }

    #[cfg(unix)]
    #[test]
    fn a_read_ends_on_time_even_when_something_still_holds_ghs_output() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("molly-gh-stuck-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gh = dir.join("gh");
        let run = |script: &str| {
            std::fs::write(&gh, script).unwrap();
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
            loop {
                let from = Instant::now();
                let said = run_gh_within(&gh, &[], dir.to_str().unwrap(), Duration::from_millis(1500));
                // Another test starting a program just then can hold the new script open for a moment.
                if said.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::ExecutableFileBusy) {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                return (said, from.elapsed());
            }
        };
        let (said, took) = run("#!/bin/sh\nsleep 6\n");
        assert_eq!(said.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        assert!(took < Duration::from_secs(5), "{took:?}");
        // One that's done and left something behind has answered all the same.
        let (said, took) = run("#!/bin/sh\necho made\nsleep 6 &\nexit 0\n");
        assert_eq!(said.unwrap(), (Some(0), "made\n".to_owned(), String::new()));
        assert!(took < Duration::from_secs(5), "{took:?}");
        // A file that isn't UTF-8 doesn't lose the rest of the answer.
        let (said, _) = run("#!/bin/sh\nprintf 'caf\\351 ok'\n");
        assert_eq!(said.unwrap(), (Some(0), "caf\u{fffd} ok".to_owned(), String::new()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filters_stay_while_a_list_first_loads_and_missing_gh_can_be_checked_again() {
        use rune::{Env, Runtime};
        let mut s = crate::tests::hermetic();
        scene(&mut s, false);
        s.pr_filter = PrFilter::Assigned;
        let key = s.pr_key().unwrap();
        s.prs.cache.clear();
        s.prs.pending.insert(key.clone());
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(rt.find("pr-loading").is_some());
        let before = rt.find("pr-filter-created").expect("filters show while loading");
        rt.update(|s, _| s.prs.finish(key.clone(), Ok(rows(3))));
        rt.frame(0.0);
        assert_eq!(rt.find("pr-filter-created"), Some(before), "and stay where they were");
        rt.update(|s, _| {
            s.prs.finish(key.clone(), Err(PrError::GhMissing));
            s.defer_jobs();
        });
        rt.frame(0.0);
        let (x, y) = rt.find("pr-check-again").expect("a way to look for gh again");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert!(rt.state.pr_loading());
    }

    #[test]
    fn the_page_shows_rows_and_each_state_names_its_next_step() {
        use rune::{Env, Runtime};
        let mut s = crate::tests::hermetic();
        scene(&mut s, false);
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(rt.find("pr-row-412").is_some() && rt.find("pr-refresh").is_none(), "four rows need no filters");
        // A search with no hits offers to clear it.
        rt.update(|s, _| s.pr_search = rune::TextEdit::new("zzz"));
        rt.frame(0.0);
        assert!(rt.find("pr-row-412").is_none());
        let (x, y) = rt.find("pr-clear-search").expect("a way out of the search");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert!(rt.state.pr_search.text.is_empty());
        // More rows than a glance takes in bring the filters and the search.
        let key = rt.state.pr_key().unwrap();
        rt.update(|s, _| s.prs.finish(key, Ok(rows(FEW as u64 + 1))));
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(1.0);
        assert!(rt.find("pr-refresh").is_some() && rt.find("pr-search").is_some());
        // Another filter reads again; with no gh in tests it asks to install it.
        let (x, y) = rt.find("pr-filter-created").expect("filter pills");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert_eq!(rt.state.pr_filter, PrFilter::Created);
        assert!(rt.find("pr-install-gh").is_some());
        // No project: open one.
        rt.update(|s, _| s.active_project = None);
        rt.frame(0.0);
        assert!(rt.find("pr-open-folder").is_some());
    }

    #[test]
    fn the_page_reads_once_per_open_and_caches_per_project_and_filter() {
        let mut s = crate::tests::hermetic();
        s.projects.push(crate::state::Project { id: 1, name: "rocket".into(), path: "/nowhere/rocket".into() });
        s.active_project = Some(1);
        // Closed page: nothing is read.
        s.sync_pull_requests();
        assert!(s.prs.cache.is_empty());
        s.route = Route::PullRequests;
        s.sync_pull_requests();
        // Tests never find gh, so the read lands (inline) as "not installed".
        assert_eq!(s.pr_listing(), Some(&Err(PrError::GhMissing)));
        assert!(!s.pr_loading());
        s.set_pr_filter(PrFilter::Created);
        assert_eq!(s.prs.cache.len(), 2);
        assert_eq!(s.prs.shown, Some(("/nowhere/rocket".into(), PrFilter::Created)));
        // Leaving and coming back reads again.
        s.route = Route::Chat;
        s.sync_pull_requests();
        assert_eq!(s.prs.shown, None);
        s.prs.cache.clear();
        s.route = Route::PullRequests;
        s.sync_pull_requests();
        assert_eq!(s.prs.cache.len(), 1);
    }
}
