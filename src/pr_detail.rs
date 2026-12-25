//! One pull request, read in full inside Molly: its description, state, checks, reviews,
//! conversation, commits and changed files with their diffs. Read with `gh pr view` and
//! `gh pr diff` as the user's own sign-in, like the list (`pull_requests.rs`); Molly never
//! sees a token. `pages/pr_detail.rs` draws it.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use serde::Deserialize;

use crate::pull_requests::{
    Checks, NOT_STARTED, PrError, RawCheck, Review, check_state, classify, gh_binary, known, latest, parse_time, run_gh,
};
use crate::state::{Molly, Route};
use crate::thread::{ContextKind, ContextRef, FileDiff};

/// The fields `gh pr view --json` returns for the page.
const FIELDS: &str = "id,headRefOid,autoMergeRequest,number,title,body,author,state,isDraft,url,headRefName,baseRefName,createdAt,updatedAt,mergedAt,closedAt,mergedBy,additions,deletions,changedFiles,files,commits,labels,reviewDecision,reviews,reviewRequests,comments,statusCheckRollup,mergeable,mergeStateStatus,assignees,milestone";
/// The most of a check's log its dialog shows: the end, where a run says how it went.
const MAX_LOG: usize = 200_000;
/// Turns on auto-merge. `gh pr merge --auto` merges at once when only checks that aren't required
/// are missing; this is the request it sends otherwise, and GitHub refuses it when a pull request
/// has nothing to wait for.
const AUTO_MERGE: &str = "query=mutation($id: ID!, $method: PullRequestMergeMethod!, $head: GitObjectID!) { enablePullRequestAutoMerge(input: {pullRequestId: $id, mergeMethod: $method, expectedHeadOid: $head}) { clientMutationId } }";
/// A diff past this many bytes isn't drawn: the files list still shows each file's counts.
const MAX_DIFF: usize = 2_000_000;
/// The comments left on lines of the code, which `gh pr view` leaves out.
const THREADS: &str = "query=query($owner: String!, $name: String!, $number: Int!) { viewer { login } repository(owner: $owner, name: $name) { pullRequest(number: $number) { viewerDidAuthor reviewThreads(first: 100) { nodes { isResolved path line originalLine comments(first: 50) { nodes { author { login } body createdAt diffHunk } } } } } } }";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrStatus {
    Open,
    Draft,
    Merged,
    Closed,
}

impl PrStatus {
    pub fn label(self) -> &'static str {
        match self {
            PrStatus::Open => "Open",
            PrStatus::Draft => "Draft",
            PrStatus::Merged => "Merged",
            PrStatus::Closed => "Closed",
        }
    }
}

/// Whether the branch can merge as it stands, in GitHub's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mergeable {
    Clean,
    /// It can merge, though a check that isn't required hasn't passed.
    Unstable,
    Conflicts,
    Blocked,
    Behind,
    Unknown,
}

impl Mergeable {
    pub fn parse(mergeable: &str, state: &str) -> Self {
        match (mergeable, state) {
            ("CONFLICTING", _) | (_, "DIRTY") => Self::Conflicts,
            (_, "BEHIND") => Self::Behind,
            (_, "BLOCKED") => Self::Blocked,
            (_, "CLEAN" | "HAS_HOOKS") => Self::Clean,
            (_, "UNSTABLE") => Self::Unstable,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrFile {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
    /// `added`, `deleted`, `renamed` or `modified`.
    pub change: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrCommit {
    pub oid: String,
    pub headline: String,
    pub author: String,
    pub when: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrCheck {
    pub name: String,
    pub workflow: String,
    pub state: Checks,
    /// GitHub's word for how it ended (`Success`, `Skipped`, `In progress`…).
    pub outcome: String,
    pub url: String,
}

impl PrCheck {
    /// Its workflow's name, then its own.
    pub fn full_name(&self) -> String {
        if self.workflow.is_empty() { self.name.clone() } else { format!("{} / {}", self.workflow, self.name) }
    }
}

/// A conversation on a line of the code.
#[derive(Clone, Debug, PartialEq)]
pub struct PrThread {
    pub path: String,
    /// `None` for a comment on the whole file.
    pub line: Option<u64>,
    pub resolved: bool,
    /// The lines it's about, as a diff.
    pub code: String,
    pub comments: Vec<PrEvent>,
}

impl PrThread {
    /// `src/net/fetch.rs:12`.
    pub fn place(&self) -> String {
        self.line.map_or_else(|| self.path.clone(), |line| format!("{}:{line}", self.path))
    }
}

/// The end of the lines GitHub keeps with a comment: the one it's on, and what leads up to it.
fn lines_about(hunk: &str) -> String {
    let lines: Vec<&str> = hunk.lines().skip_while(|l| l.starts_with("@@")).filter(|l| !l.starts_with('\\')).collect();
    lines[lines.len().saturating_sub(3)..].join("\n")
}

/// A review or a comment, in the order they were left.
#[derive(Clone, Debug, PartialEq)]
pub struct PrEvent {
    pub author: String,
    pub when: Option<i64>,
    pub body: String,
    /// A review's verdict; `None` for a plain comment.
    pub verdict: Option<Verdict>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Approved => "approved",
            Verdict::ChangesRequested => "requested changes",
            Verdict::Commented => "reviewed",
            Verdict::Dismissed => "review dismissed",
        }
    }
}

/// Where each reviewer stands: their latest verdict, or still asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Reviewer {
    pub name: String,
    pub verdict: Option<Verdict>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrDetail {
    /// GitHub's own id for it, which auto-merge asks for.
    pub id: String,
    /// The newest commit when it was read. A merge names it, so commits pushed since stay out.
    pub head_oid: String,
    /// GitHub merges it by itself once it can.
    pub auto_merge: bool,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub author: String,
    pub status: PrStatus,
    pub url: String,
    pub head: String,
    pub base: String,
    pub created: Option<i64>,
    pub updated: Option<i64>,
    /// When it merged or closed, and who merged it.
    pub ended: Option<i64>,
    pub merged_by: Option<String>,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    pub files: Vec<PrFile>,
    pub commits: Vec<PrCommit>,
    pub labels: Vec<String>,
    pub review: Option<Review>,
    pub reviewers: Vec<Reviewer>,
    pub assignees: Vec<String>,
    pub milestone: Option<String>,
    pub checks: Vec<PrCheck>,
    pub mergeable: Mergeable,
    pub events: Vec<PrEvent>,
    /// Comments on the code; `None` when GitHub didn't give them.
    pub threads: Option<Vec<PrThread>>,
    /// Whether the person signed in opened it, when GitHub said.
    pub mine: Option<bool>,
    /// Who that person is there.
    pub me: Option<String>,
    /// Each file's diff, from `gh pr diff`, or why there is none.
    pub diffs: Result<Vec<PrDiff>, NoDiff>,
}

impl PrDetail {
    /// Whether it waits for the reader's own review: they were asked, or it needs one and is someone else's.
    pub fn wants_my_review(&self) -> bool {
        let asked = self.reviewers.iter().any(|r| r.verdict.is_none() && Some(&r.name) == self.me.as_ref());
        self.status == PrStatus::Open && self.mine == Some(false) && (asked || self.review == Some(Review::Required))
    }
}

/// One file of a pull request's diff.
#[derive(Clone, Debug, PartialEq)]
pub struct PrDiff {
    pub lines: FileDiff,
    /// Its earlier name, when it was renamed or copied.
    pub from: Option<String>,
    pub binary: bool,
    /// Its permissions changed.
    pub mode: bool,
    /// Tells one version of its lines from another, so the page draws them once.
    pub id: u64,
}

/// Why a pull request has no diff at all.
#[derive(Clone, Debug, PartialEq)]
pub enum NoDiff {
    TooLarge,
    Failed(String),
}

impl NoDiff {
    /// Reads why `gh pr diff` failed. GitHub refuses the longest diffs with a 406.
    fn read(code: Option<i32>, stderr: &str) -> Self {
        let lower = stderr.to_ascii_lowercase();
        if lower.contains("exceeded the maximum") || lower.contains("http 406") {
            NoDiff::TooLarge
        } else {
            NoDiff::Failed(classify(code, stderr).why())
        }
    }
}

/// Why a file has no lines to show, in a word or two for its row (none where the row already says
/// it was renamed or copied) and in a sentence; `None` when it has some.
pub fn no_lines(file: &PrFile, diff: Option<&PrDiff>) -> Option<(&'static str, &'static str)> {
    let Some(diff) = diff else { return Some(("Not shown", "GitHub left this file out of the diff.")) };
    if !diff.lines.patch.is_empty() {
        return None;
    }
    Some(if diff.binary {
        ("Binary", "This is a binary file, so it has no lines to compare.")
    } else if file.additions + file.deletions > 0 {
        ("Not shown", "GitHub left this file’s lines out of the diff.")
    } else if diff.from.is_some() {
        (
            "",
            if file.change == "copied" {
                "Copied without changes to its contents."
            } else {
                "Renamed without changes to its contents."
            },
        )
    } else if diff.mode {
        ("Permissions", "Only this file’s permissions changed.")
    } else if matches!(file.change.as_str(), "added" | "deleted") {
        ("Empty", "This file is empty.")
    } else {
        ("Unchanged", "No lines changed in this file.")
    })
}

impl PrDetail {
    pub fn checks_rollup(&self) -> Option<Checks> {
        Checks::rollup(self.checks.iter().map(|c| c.state))
    }

    /// Conversations on the code that nobody has resolved.
    pub fn open_threads(&self) -> impl Iterator<Item = &PrThread> {
        self.threads.iter().flatten().filter(|t| !t.resolved)
    }

    /// `owner/repo`, from the pull request's address, after its server on GitHub Enterprise.
    pub fn repo(&self) -> String {
        crate::links::parse(&self.url).map(|(repo, _, _)| repo).unwrap_or_default()
    }

    /// The pull request as chat context: what it is and where, for an agent to look at.
    pub fn context(&self) -> ContextRef {
        let mut body = format!("Pull request #{} in {}: {} ({})", self.number, self.repo(), self.title, self.url);
        body.push_str(&format!("\nBranch: {} → {} · {}", self.head, self.base, self.status.label()));
        body.push_str(&format!("\nChanges: {} files, +{} −{}", self.changed_files, self.additions, self.deletions));
        if !self.body.trim().is_empty() {
            let desc: String = self.body.trim().chars().take(2000).collect();
            body.push_str(&format!("\nDescription:\n{desc}"));
        }
        ContextRef::new(ContextKind::PullRequest, format!("#{} {}", self.number, self.title), self.repo(), body)
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Login {
    login: String,
    name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawFile {
    path: String,
    additions: u64,
    deletions: u64,
    change_type: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawCommit {
    oid: String,
    message_headline: String,
    authors: Vec<Login>,
    committed_date: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawReview {
    author: Option<Login>,
    body: String,
    state: String,
    submitted_at: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawComment {
    author: Option<Login>,
    body: String,
    created_at: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawLabel {
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawMilestone {
    title: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawDetail {
    id: String,
    head_ref_oid: String,
    auto_merge_request: Option<serde_json::Value>,
    number: u64,
    title: String,
    body: String,
    author: Option<Login>,
    state: String,
    is_draft: bool,
    url: String,
    head_ref_name: String,
    base_ref_name: String,
    created_at: String,
    updated_at: String,
    merged_at: Option<String>,
    closed_at: Option<String>,
    merged_by: Option<Login>,
    additions: u64,
    deletions: u64,
    changed_files: u64,
    files: Vec<RawFile>,
    commits: Vec<RawCommit>,
    labels: Vec<RawLabel>,
    review_decision: Option<String>,
    reviews: Vec<RawReview>,
    review_requests: Vec<Login>,
    comments: Vec<RawComment>,
    status_check_rollup: Vec<RawCheck>,
    mergeable: String,
    merge_state_status: String,
    assignees: Vec<Login>,
    milestone: Option<RawMilestone>,
}

fn who(l: Option<Login>) -> String {
    l.map(|l| l.login.trim_start_matches("app/").to_owned()).unwrap_or_else(|| "ghost".into())
}

fn verdict(state: &str) -> Option<Verdict> {
    match state {
        "APPROVED" => Some(Verdict::Approved),
        "CHANGES_REQUESTED" => Some(Verdict::ChangesRequested),
        "COMMENTED" => Some(Verdict::Commented),
        "DISMISSED" => Some(Verdict::Dismissed),
        _ => None,
    }
}

/// `SUCCESS` → `Success`, `IN_PROGRESS` → `In progress`.
fn words(s: &str) -> String {
    let lower = s.to_ascii_lowercase().replace('_', " ");
    let mut c = lower.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Reads `gh pr view --json` output.
pub fn parse(json: &str) -> Result<PrDetail, serde_json::Error> {
    let r: RawDetail = serde_json::from_str(json)?;
    let status = match r.state.as_str() {
        "MERGED" => PrStatus::Merged,
        "CLOSED" => PrStatus::Closed,
        _ if r.is_draft => PrStatus::Draft,
        _ => PrStatus::Open,
    };
    let mergeable = Mergeable::parse(&r.mergeable, &r.merge_state_status);

    // Each reviewer's last verdict (a plain comment doesn't replace a verdict), then anyone
    // still asked for. A pending review is the reader's own, not sent yet.
    let mut reviewers: Vec<Reviewer> = Vec::new();
    for rv in r.reviews.iter().filter(|rv| rv.state != "PENDING") {
        let name = rv.author.as_ref().map(|a| a.login.clone()).unwrap_or_default();
        let v = verdict(&rv.state);
        match reviewers.iter_mut().find(|x| x.name == name) {
            Some(x) if v != Some(Verdict::Commented) || x.verdict.is_none() => x.verdict = v,
            Some(_) => {}
            None => reviewers.push(Reviewer { name, verdict: v }),
        }
    }
    for req in &r.review_requests {
        let name = if req.login.is_empty() { req.name.clone().unwrap_or_default() } else { req.login.clone() };
        match reviewers.iter_mut().find(|x| x.name == name) {
            Some(x) => x.verdict = None,
            None if !name.is_empty() => reviewers.push(Reviewer { name, verdict: None }),
            None => {}
        }
    }

    let mut events: Vec<PrEvent> = r
        .reviews
        .into_iter()
        .filter(|rv| !rv.body.trim().is_empty() || !matches!(rv.state.as_str(), "COMMENTED" | "PENDING"))
        .map(|rv| PrEvent {
            verdict: verdict(&rv.state),
            when: parse_time(&rv.submitted_at),
            body: rv.body,
            author: who(rv.author),
        })
        .chain(r.comments.into_iter().map(|c| PrEvent {
            verdict: None,
            when: parse_time(&c.created_at),
            body: c.body,
            author: who(c.author),
        }))
        .collect();
    events.sort_by_key(|e| e.when.unwrap_or(0));

    let checks = latest(r.status_check_rollup)
        .iter()
        .map(|c| {
            let outcome = if c.state.is_some() {
                c.state.clone().unwrap_or_default()
            } else if c.status.as_deref().is_some_and(|s| s != "COMPLETED") {
                c.status.clone().unwrap_or_default()
            } else {
                c.conclusion.clone().unwrap_or_default()
            };
            PrCheck {
                name: c.name.clone().or_else(|| c.context.clone()).unwrap_or_else(|| "Check".into()),
                workflow: c.workflow_name.clone().unwrap_or_default(),
                state: check_state(c),
                outcome: words(&outcome),
                url: c.details_url.clone().or_else(|| c.target_url.clone()).unwrap_or_default(),
            }
        })
        .collect();

    Ok(PrDetail {
        id: r.id,
        head_oid: r.head_ref_oid,
        auto_merge: r.auto_merge_request.is_some(),
        number: r.number,
        title: r.title,
        body: r.body,
        author: who(r.author),
        status,
        url: r.url,
        head: r.head_ref_name,
        base: r.base_ref_name,
        created: parse_time(&r.created_at),
        updated: parse_time(&r.updated_at),
        ended: r.merged_at.as_deref().or(r.closed_at.as_deref()).and_then(parse_time),
        merged_by: r.merged_by.map(|l| l.login),
        additions: r.additions,
        deletions: r.deletions,
        changed_files: r.changed_files,
        files: r
            .files
            .into_iter()
            .map(|f| PrFile {
                path: f.path,
                additions: f.additions,
                deletions: f.deletions,
                change: f.change_type.to_ascii_lowercase(),
            })
            .collect(),
        commits: r
            .commits
            .into_iter()
            .map(|c| PrCommit {
                oid: c.oid.chars().take(7).collect(),
                headline: c.message_headline,
                author: c
                    .authors
                    .into_iter()
                    .next()
                    .map(|a| a.name.filter(|n| !n.is_empty()).unwrap_or(a.login))
                    .unwrap_or_default(),
                when: parse_time(&c.committed_date),
            })
            .collect(),
        labels: r.labels.into_iter().map(|l| l.name).collect(),
        review: Review::parse(r.review_decision.as_deref()),
        reviewers,
        assignees: r.assignees.into_iter().map(|a| a.login).collect(),
        milestone: r.milestone.map(|m| m.title).filter(|t| !t.is_empty()),
        checks,
        mergeable,
        events,
        // `fetch` reads these next.
        threads: None,
        mine: None,
        me: None,
        diffs: Ok(Vec::new()),
    })
}

/// Reads GitHub's answer to `THREADS`.
fn parse_threads(json: &str) -> Option<Vec<PrThread>> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let nodes = v["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"].as_array()?;
    let words = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_owned();
    Some(
        nodes
            .iter()
            .map(|t| PrThread {
                path: words(&t["path"]),
                line: t["line"].as_u64().or_else(|| t["originalLine"].as_u64()),
                resolved: t["isResolved"].as_bool().unwrap_or(false),
                code: t["comments"]["nodes"][0]["diffHunk"].as_str().map(lines_about).unwrap_or_default(),
                comments: t["comments"]["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|c| PrEvent {
                        author: c["author"]["login"].as_str().unwrap_or("ghost").to_owned(),
                        when: c["createdAt"].as_str().and_then(parse_time),
                        body: words(&c["body"]),
                        verdict: None,
                    })
                    .collect(),
            })
            .filter(|t| !t.comments.is_empty())
            .collect(),
    )
}

/// The comments on the code, whether the pull request is the reader's own, and who they are.
fn read_threads(gh: &Path, d: &PrDetail, dir: &str) -> Option<(Option<Vec<PrThread>>, Option<bool>, Option<String>)> {
    let repo = d.repo();
    let mut parts = repo.rsplitn(3, '/');
    let (name, owner) = (parts.next()?, parts.next()?);
    let (host, name, owner, number) = (
        parts.next().unwrap_or("github.com"),
        format!("name={name}"),
        format!("owner={owner}"),
        format!("number={}", d.number),
    );
    // `-F` sends the number as one.
    let args = ["api", "--hostname", host, "graphql", "-f", THREADS, "-f", &owner, "-f", &name, "-F", &number];
    match run_gh(gh, &args, dir) {
        Ok((Some(0), out, _)) => {
            let v = serde_json::from_str::<serde_json::Value>(&out).unwrap_or_default();
            let me = v["data"]["viewer"]["login"].as_str().map(str::to_owned);
            Some((parse_threads(&out), v["data"]["repository"]["pullRequest"]["viewerDidAuthor"].as_bool(), me))
        }
        _ => None,
    }
}

fn patch_path(value: &str, prefix: &str) -> Option<String> {
    let value = value.strip_suffix('\t').unwrap_or(value);
    if !value.starts_with('"') {
        return value.strip_prefix(prefix).map(str::to_owned);
    }
    let mut quoted = value.strip_prefix('"')?.strip_suffix('"')?.bytes();
    let mut path = Vec::new();
    while let Some(byte) = quoted.next() {
        path.push(if byte == b'\\' {
            match quoted.next()? {
                first @ b'0'..=b'3' => {
                    let digit = |b| match b {
                        b'0'..=b'7' => Some(b - b'0'),
                        _ => None,
                    };
                    (first - b'0') * 64 + digit(quoted.next()?)? * 8 + digit(quoted.next()?)?
                }
                b'a' => 7,
                b'b' => 8,
                b't' => b'\t',
                b'n' => b'\n',
                b'v' => 11,
                b'f' => 12,
                b'r' => b'\r',
                b'"' => b'"',
                b'\\' => b'\\',
                _ => return None,
            }
        } else {
            byte
        });
    }
    String::from_utf8(path).ok()?.strip_prefix(prefix).map(str::to_owned)
}

/// A file's name from its `diff --git` line. Both sides give the same one unless it was renamed or
/// copied, and then lines further down name each side.
fn header_path(rest: &str) -> String {
    let half = rest.len() / 2;
    rest.get(..half)
        .zip(rest.get(half + 1..))
        .filter(|_| rest.as_bytes().get(half) == Some(&b' '))
        .and_then(|(old, new)| patch_path(old, "a/").zip(patch_path(new, "b/")))
        .filter(|(old, new)| old == new)
        .map(|(_, new)| new)
        .unwrap_or_else(|| rest.rsplit_once(" b/").map_or(rest, |(_, b)| b).to_owned())
}

/// Splits `gh pr diff` output into one diff per file, keeping each file's hunks as lines
/// prefixed `+`, `-` or a space (hunk headers become `…`).
pub fn split_diff(diff: &str) -> Vec<PrDiff> {
    let mut out: Vec<PrDiff> = Vec::new();
    let mut in_hunk = false;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let lines = FileDiff { path: header_path(rest), patch: String::new() };
            out.push(PrDiff { lines, from: None, binary: false, mode: false, id: 0 });
            in_hunk = false;
            continue;
        }
        let Some(file) = out.last_mut() else { continue };
        if !in_hunk {
            let path = line
                .strip_prefix("+++ ")
                .and_then(|p| patch_path(p, "b/"))
                .or_else(|| line.strip_prefix("--- ").and_then(|p| patch_path(p, "a/")))
                .or_else(|| {
                    line.strip_prefix("rename to ")
                        .or_else(|| line.strip_prefix("copy to "))
                        .and_then(|p| patch_path(p, ""))
                });
            if let Some(path) = path {
                file.lines.path = path;
            }
            if let Some(from) = line.strip_prefix("rename from ").or_else(|| line.strip_prefix("copy from ")) {
                file.from = patch_path(from, "");
            }
            file.binary |= line.starts_with("Binary files ") || line == "GIT binary patch";
            file.mode |= line.starts_with("old mode ");
        }
        if line.starts_with("@@") {
            if in_hunk {
                file.lines.patch.push_str("…\n");
            }
            in_hunk = true;
            continue;
        }
        if in_hunk && (line.starts_with('+') || line.starts_with('-') || line.starts_with(' ') || line.is_empty()) {
            file.lines.patch.push_str(if line.is_empty() { " " } else { line });
            file.lines.patch.push('\n');
        }
    }
    for file in &mut out {
        let mut hasher = DefaultHasher::new();
        file.lines.patch.hash(&mut hasher);
        file.id = hasher.finish();
    }
    out
}

/// A pull request in a project folder.
pub type DetailKey = (String, u64);

/// How a pull request merges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MergeMethod {
    #[default]
    Squash,
    Merge,
    Rebase,
}

impl MergeMethod {
    pub const ALL: [MergeMethod; 3] = [MergeMethod::Squash, MergeMethod::Merge, MergeMethod::Rebase];

    pub fn label(self) -> &'static str {
        match self {
            MergeMethod::Squash => "Squash",
            MergeMethod::Merge => "Merge",
            MergeMethod::Rebase => "Rebase",
        }
    }

    /// What it does, for someone who doesn't know GitHub's word.
    pub fn meaning(self) -> &'static str {
        match self {
            MergeMethod::Squash => "Combine into one commit",
            MergeMethod::Merge => "Keep every commit",
            MergeMethod::Rebase => "Keep every commit, in one line",
        }
    }

    /// GitHub's word for it.
    fn api(self) -> &'static str {
        match self {
            MergeMethod::Squash => "SQUASH",
            MergeMethod::Merge => "MERGE",
            MergeMethod::Rebase => "REBASE",
        }
    }

    fn flag(self) -> &'static str {
        match self {
            MergeMethod::Squash => "--squash",
            MergeMethod::Merge => "--merge",
            MergeMethod::Rebase => "--rebase",
        }
    }
}

/// Something done to a pull request on GitHub, with gh, when the person asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrAction {
    Merge(MergeMethod),
    /// Merge once checks and reviews allow it.
    AutoMerge(MergeMethod),
    Ready,
    ToDraft,
    Close,
    Reopen,
    Approve,
    RequestChanges,
    Comment,
}

impl PrAction {
    /// The gh arguments for this pull request; `body` is the review or comment text.
    pub fn args(self, d: &PrDetail, body: &str) -> Vec<String> {
        let (url, head) = (d.url.as_str(), d.head_oid.as_str());
        let (id, on, host) =
            (format!("id={}", d.id), format!("head={head}"), url.split('/').nth(2).unwrap_or("github.com"));
        let method;
        let a: Vec<&str> = match self {
            PrAction::Merge(m) => vec!["pr", "merge", url, m.flag(), "--match-head-commit", head],
            PrAction::AutoMerge(m) => {
                method = format!("method={}", m.api());
                vec!["api", "graphql", "--hostname", host, "-f", AUTO_MERGE, "-f", &id, "-f", &method, "-f", &on]
            }
            PrAction::Ready => vec!["pr", "ready", url],
            PrAction::ToDraft => vec!["pr", "ready", url, "--undo"],
            PrAction::Close => vec!["pr", "close", url],
            PrAction::Reopen => vec!["pr", "reopen", url],
            PrAction::Approve => vec!["pr", "review", url, "--approve"],
            PrAction::RequestChanges => vec!["pr", "review", url, "--request-changes"],
            PrAction::Comment => vec!["pr", "comment", url],
        };
        let mut a: Vec<String> = a.into_iter().map(str::to_owned).collect();
        let body = body.trim();
        if self.needs_body() || (self == PrAction::Approve && !body.is_empty()) {
            a.extend(["--body".into(), body.into()]);
        }
        a
    }

    /// Said when it worked.
    pub fn done(self) -> &'static str {
        match self {
            PrAction::Merge(_) | PrAction::AutoMerge(_) => "Merge requested",
            PrAction::Ready => "Marked ready for review",
            PrAction::ToDraft => "Turned back into a draft",
            PrAction::Close => "Pull request closed",
            PrAction::Reopen => "Pull request reopened",
            PrAction::Approve => "Approved",
            PrAction::RequestChanges => "Changes requested",
            PrAction::Comment => "Comment posted",
        }
    }

    /// What the card's button says while it runs. The review box has its own.
    pub fn doing(self) -> Option<&'static str> {
        Some(match self {
            PrAction::Merge(_) => "Merging",
            PrAction::AutoMerge(_) => "Setting it up",
            PrAction::Ready => "Marking ready",
            PrAction::ToDraft => "Converting",
            PrAction::Close => "Closing",
            PrAction::Reopen => "Reopening",
            PrAction::Approve | PrAction::RequestChanges | PrAction::Comment => return None,
        })
    }

    /// The word its button shows once it worked.
    pub fn did(self) -> &'static str {
        match self {
            PrAction::Merge(_) | PrAction::AutoMerge(_) => "Merged",
            PrAction::Ready => "Marked ready",
            PrAction::ToDraft => "Converted",
            PrAction::Close => "Closed",
            PrAction::Reopen => "Reopened",
            PrAction::Approve => "Approved",
            PrAction::RequestChanges => "Requested",
            PrAction::Comment => "Posted",
        }
    }

    pub fn merges(self) -> bool {
        matches!(self, PrAction::Merge(_) | PrAction::AutoMerge(_))
    }

    /// Whether it asks twice (a second press confirms).
    pub fn confirms(self) -> bool {
        matches!(self, PrAction::Merge(_) | PrAction::AutoMerge(_) | PrAction::Close)
    }

    /// Whether it needs text in the review box.
    pub fn needs_body(self) -> bool {
        matches!(self, PrAction::RequestChanges | PrAction::Comment)
    }
}

#[derive(Default)]
pub struct DetailState {
    pub cache: HashMap<DetailKey, Result<PrDetail, PrError>>,
    pub pending: HashSet<DetailKey>,
    /// Reads to start over once the one under way lands: something changed since it began.
    pub again: HashSet<DetailKey>,
    /// When the one on screen is quietly read again, and the read under way.
    pub again_at: i64,
    quiet: Option<DetailKey>,
    /// The chat that just finished fixing it, and its news, until that read shows what it did.
    pub settling: Option<(usize, &'static str)>,
    /// Why the last read failed, for a pull request whose earlier copy is still on screen.
    pub stale: HashMap<DetailKey, String>,
    /// The pull request on screen, by number, in the active project.
    pub open: Option<u64>,
    /// What's open on the page: its files, its commits, and who and what it's filed under.
    pub files: bool,
    pub commits: bool,
    pub details: bool,
    /// Files whose diff is open.
    pub expanded: HashSet<String>,
    /// Whether the card shows each check.
    pub all_checks: bool,
    pub merge_method: MergeMethod,
    /// An action pressed once, waiting for its confirming press.
    pub armed: Option<PrAction>,
    /// When that was last pressed. The confirming press waits out a double press (`press_pr_action`).
    armed_at: Option<f64>,
    /// The action under way.
    pub busy: Option<(DetailKey, PrAction)>,
    /// The action that last worked. Its button says so until the page shows what it changed.
    pub done: Option<(DetailKey, PrAction)>,
    /// The pull request being handed to a chat (`pr_fix.rs`).
    pub fixing: Option<(DetailKey, crate::pr_fix::PrFix)>,
    /// The review and comment box.
    pub replies: HashMap<DetailKey, rune::TextEdit>,
}

/// How often an open pull request is read again, in seconds: while its checks run or GitHub is
/// still working out whether it can merge, and otherwise.
const SOON: i64 = 15;
const LATER: i64 = 60;

impl DetailState {
    fn finish(&mut self, key: DetailKey, detail: Result<PrDetail, PrError>) {
        self.pending.remove(&key);
        if let (Err(e), Some(Ok(_))) = (&detail, self.cache.get(&key)) {
            self.stale.insert(key, e.why());
            return;
        }
        self.stale.remove(&key);
        self.cache.insert(key, detail);
    }
}

/// What answers for the page's buttons (`icon_morph.rs`).
const ACTIONS: &str = "pr-actions-done";
/// What `perform` says of a merge that's done, rather than waiting its turn.
const MERGED: &str = "Pull request merged";

/// Whether GitHub shows that `action` was done with `body`, for one whose answer never came: said to
/// have failed, a comment would be posted twice. `d` is the pull request as it was before.
fn did_it(gh: &Path, dir: &str, action: PrAction, d: &PrDetail, body: &str) -> bool {
    let Ok((Some(0), out, _)) = run_gh(gh, &["pr", "view", &d.url, "--json", FIELDS], dir) else { return false };
    let Ok(now) = parse(&out) else { return false };
    let left = |verdict: Option<Verdict>| {
        // Without knowing who is signed in, it could be anyone's.
        let mine = |e: &&PrEvent| d.me.as_ref() == Some(&e.author);
        let same = |e: &&PrEvent| e.verdict == verdict && e.body.trim() == body.trim();
        let count = |events: &[PrEvent]| events.iter().filter(mine).filter(same).count();
        count(&now.events) > count(&d.events)
    };
    match action {
        PrAction::Merge(_) | PrAction::AutoMerge(_) => now.status == PrStatus::Merged,
        PrAction::Ready => now.status == PrStatus::Open,
        PrAction::ToDraft => now.status == PrStatus::Draft,
        PrAction::Close => now.status == PrStatus::Closed,
        PrAction::Reopen => matches!(now.status, PrStatus::Open | PrStatus::Draft),
        PrAction::Approve => left(Some(Verdict::Approved)),
        PrAction::RequestChanges => left(Some(Verdict::ChangesRequested)),
        PrAction::Comment => left(None),
    }
}

/// Runs an action and says what it did. A merge is read back: a branch with a merge queue takes it
/// without merging yet. So is anything that failed, since an answer that never came may still have
/// been a yes.
fn perform(gh: &Path, dir: &str, action: PrAction, d: &PrDetail, body: &str) -> Result<&'static str, String> {
    let (url, args) = (d.url.as_str(), action.args(d, body));
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let ran = match run_gh(gh, &refs, dir) {
        Ok((Some(0), _, _)) => Ok(()),
        Ok((code, _, err)) if known(code, &err).is_some() => Err(known(code, &err).unwrap_or_default()),
        Ok((_, _, err)) => {
            let line = err.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("gh stopped without saying why");
            Err(crate::git_actions::no_sign_in(line.trim_start_matches("GraphQL: ").trim_start_matches("gh: ")))
        }
        Err(e) => Err(e.to_string()),
    };
    if !action.merges() {
        return match ran {
            Err(why) if !did_it(gh, dir, action, d, body) => Err(why),
            _ => Ok(action.done()),
        };
    }
    let now = run_gh(gh, &["pr", "view", url, "--json", "state,autoMergeRequest"], dir)
        .ok()
        .filter(|(code, _, _)| *code == Some(0))
        .and_then(|(_, out, _)| serde_json::from_str::<serde_json::Value>(&out).ok());
    let auto = now.as_ref().is_some_and(|v| v["autoMergeRequest"].is_object());
    if now.as_ref().is_some_and(|v| v["state"] == "MERGED") {
        return Ok(MERGED);
    }
    match ran {
        Err(why) if why.contains("clean status") || why.contains("unstable status") => {
            Err("There’s nothing to wait for: GitHub can merge it now. Check where it stands, then merge.".into())
        }
        Err(why) => Err(why),
        Ok(()) if now.is_none() => Ok("GitHub took the merge. Refresh to see whether it’s done"),
        Ok(()) if auto => Ok("Auto-merge is on: it merges once checks and reviews pass"),
        Ok(()) => Ok("Added to the merge queue. GitHub merges it when its turn comes"),
    }
}

/// Reads a pull request and its diff. Runs on a worker thread.
fn fetch(dir: &str, number: u64) -> Result<PrDetail, PrError> {
    fetch_past(dir, number, None)
}

/// As [`fetch`], taking the diff from `past`, a head commit and its diff, while that's still the head.
fn fetch_past(dir: &str, number: u64, past: Option<(String, Vec<PrDiff>)>) -> Result<PrDetail, PrError> {
    let gh = gh_binary().ok_or(PrError::GhMissing)?;
    if let Some(why) = crate::project_folders::missing(dir) {
        return Err(PrError::Failed(why.to_owned()));
    }
    let n = number.to_string();
    let (code, stdout, stderr) =
        run_gh(&gh, &["pr", "view", &n, "--json", FIELDS], dir).map_err(|e| PrError::Failed(e.to_string()))?;
    if code != Some(0) {
        return Err(classify(code, &stderr));
    }
    let mut detail = parse(&stdout).map_err(|e| PrError::Failed(format!("Couldn't read gh's answer: {e}")))?;
    let (diff, threads) = std::thread::scope(|scope| {
        let threads = scope.spawn(|| read_threads(&gh, &detail, dir));
        let diff = match past {
            Some((head, diffs)) if head == detail.head_oid && !head.is_empty() => Err(diffs),
            _ => Ok(run_gh(&gh, &["pr", "diff", &n, "--color", "never"], dir)),
        };
        (diff, threads.join().unwrap_or_default())
    });
    (detail.threads, detail.mine, detail.me) = threads.unwrap_or_default();
    let diff = match diff {
        Err(same) => {
            detail.diffs = Ok(same);
            return Ok(detail);
        }
        Ok(diff) => diff,
    };
    detail.diffs = match diff {
        Ok((Some(0), diff, _)) if diff.len() > MAX_DIFF => Err(NoDiff::TooLarge),
        Ok((Some(0), diff, _)) => Ok(split_diff(&diff)),
        Ok((code, _, err)) => Err(NoDiff::read(code, &err)),
        Err(e) => Err(NoDiff::Failed(e.to_string())),
    };
    Ok(detail)
}

impl Molly {
    pub fn detail_key(&self) -> Option<DetailKey> {
        Some((self.current_project()?.path.clone(), self.pr_detail.open?))
    }

    /// Opens a pull request on the page. An earlier copy shows while it is read again.
    pub fn open_pr(&mut self, number: u64) {
        self.route = Route::PullRequests;
        self.overlay = None;
        self.pr_detail.armed = None;
        if self.pr_detail.open != Some(number) {
            (self.pr_detail.files, self.pr_detail.commits, self.pr_detail.details) = Default::default();
            self.pr_detail.expanded.clear();
            self.pr_detail.all_checks = false;
        }
        self.pr_detail.open = Some(number);
        self.refresh_pr();
    }

    /// The page came back, or its project changed: rereads the open pull request, or goes back to
    /// the list when it was another project's.
    pub(crate) fn sync_open_pr(&mut self) {
        let Some(key) = self.detail_key() else { return };
        if self.pr_detail.cache.contains_key(&key) {
            self.refresh_pr();
        } else if !self.pr_detail.pending.contains(&key) {
            self.close_pr();
        }
    }
}

/// A check's CI log, as read (or while reading).
#[derive(Clone, Debug, PartialEq)]
pub struct CiLog {
    pub url: String,
    pub request: u64,
    pub result: Option<Result<String, String>>,
}

/// The failed steps of a check's own job, or its whole log when none failed. A link without a job
/// gets its run's failed steps.
pub(crate) fn read_log(
    gh: &Path,
    run: u64,
    job: Option<u64>,
    dir: &str,
) -> std::io::Result<(Option<i32>, String, String)> {
    let Some(job) = job.map(|j| j.to_string()) else {
        return run_gh(gh, &["run", "view", &run.to_string(), "--log-failed"], dir);
    };
    let failed = run_gh(gh, &["run", "view", "--job", &job, "--log-failed"], dir)?;
    if failed.0 != Some(0) || !failed.1.trim().is_empty() {
        return Ok(failed);
    }
    run_gh(gh, &["run", "view", "--job", &job, "--log"], dir)
}

fn log_end(log: String) -> String {
    let Some(from) = log.len().checked_sub(MAX_LOG) else { return log };
    let line = log.bytes().skip(from).position(|b| b == b'\n').map_or(log.len(), |n| from + n + 1);
    format!("The start of this log is on GitHub.\n\n{}", &log[line..])
}

impl Molly {
    /// Reads a check's CI log with gh, into its dialog.
    pub fn show_check_log(&mut self, url: &str) {
        let Some(run) = crate::links::run_id(url) else {
            self.notify("This check has no workflow run to read.");
            return;
        };
        let job = crate::links::job_id(url);
        let request = self.ci_log.as_ref().map_or(1, |log| log.request + 1);
        self.ci_log = Some(CiLog { url: url.to_owned(), request, result: None });
        self.overlay = Some(crate::state::Overlay::CiLog);
        let gh = gh_binary();
        let dir = self.current_project().map(|p| p.path.clone()).unwrap_or_else(|| ".".to_owned());
        let started = self.try_spawn_job(move || {
            let result = match gh {
                None => Err("GitHub CLI isn’t installed. Open the check on GitHub to see its output.".to_owned()),
                Some(gh) => match read_log(&gh, run, job, &dir) {
                    Ok((Some(0), out, _)) => Ok(log_end(crate::pr_fix::tidy_log(&out))),
                    Ok((code, _, err)) => Err(match classify(code, &err) {
                        PrError::SignedOut => "Sign in to GitHub to read the log.".into(),
                        PrError::Failed(why) => why,
                        _ => "GitHub CLI couldn’t find this run in the current repository.".into(),
                    }),
                    Err(e) => Err(format!("Couldn’t read the run. {e}")),
                },
            };
            Box::new(move |s: &mut Molly| {
                if let Some(log) = s.ci_log.as_mut().filter(|l| l.request == request) {
                    log.result = Some(result);
                }
            })
        });
        if !started && let Some(log) = self.ci_log.as_mut() {
            log.result = Some(Err(NOT_STARTED.into()));
        }
    }

    /// Links the pull request on screen to the chat in view.
    pub fn link_open_pr(&mut self) {
        let url = self
            .pr_detail
            .cache
            .get(&match self.detail_key() {
                Some(key) => key,
                None => {
                    self.notify("Open a pull request first.");
                    return;
                }
            })
            .and_then(|r| r.as_ref().ok())
            .map(|d| d.url.clone());
        match url {
            Some(url) => self.link_item(&url),
            None => self.notify("This pull request hasn't been read yet."),
        }
    }

    /// Back to the list.
    pub fn close_pr(&mut self) {
        self.pr_detail.armed = None;
        self.pr_detail.open = None;
    }

    /// Back to the list, saying what takes the keyboard there: the pull request's row, or when the
    /// list doesn't show it any more the filter, or the first row where there are no filters.
    pub fn back_to_list(&mut self) -> String {
        let number = self.pr_detail.open;
        self.close_pr();
        let row = self.pr_listing().and_then(|listing| listing.as_ref().ok()).and_then(|rows| {
            rows.iter().find(|pr| Some(pr.number) == number && crate::pull_requests::matches(pr, &self.pr_search.text))
        });
        let first =
            || if self.prs_have_a_bar() { None } else { self.pr_rows_in_order().first().map(|(pr, _)| pr.number) };
        row.map(|pr| pr.number)
            .or_else(first)
            .map_or_else(|| crate::pull_requests::filter_key(self.pr_filter), |number| format!("pr-row-{number}"))
    }

    /// Rereads the open pull request; the last answer stays on screen until it lands.
    pub fn refresh_pr(&mut self) {
        let Some(key) = self.detail_key() else { return };
        self.pr_detail.armed = None;
        self.read_pr(key);
    }

    fn read_pr(&mut self, key: DetailKey) {
        if !self.pr_detail.pending.insert(key.clone()) {
            return;
        }
        // This one is newer than a quiet read under way.
        self.pr_detail.quiet = None;
        let (dir, number) = key.clone();
        let read = key.clone();
        let started = self.try_spawn_job(move || {
            let detail = fetch(&dir, number);
            Box::new(move |s: &mut Molly| s.land_pr(read, detail))
        });
        if !started {
            self.land_pr(key, Err(PrError::Failed(NOT_STARTED.into())));
        }
    }

    fn land_pr(&mut self, key: DetailKey, detail: Result<PrDetail, PrError>) {
        self.pr_detail.settling = None;
        self.pr_detail.finish(key.clone(), detail);
        self.pr_detail.again_at = crate::clock::now() + self.pr_wait();
        if self.pr_detail.again.remove(&key) {
            self.read_pr(key);
        }
    }

    /// How long the page can stand before it's read again.
    fn pr_wait(&self) -> i64 {
        let moving = |d: &PrDetail| d.checks_rollup() == Some(Checks::Pending) || d.mergeable == Mergeable::Unknown;
        // While an agent works on it, its fix can land any moment.
        if matches!(self.pr_shown(), Some(Ok(d)) if moving(d) || self.chat_fixing(d).is_some()) { SOON } else { LATER }
    }

    /// The open pull request on screen, while it can still change.
    pub fn watched_pr(&self) -> Option<DetailKey> {
        if self.route != Route::PullRequests || !self.molly_in_front() {
            return None;
        }
        matches!(self.pr_shown(), Some(Ok(d)) if matches!(d.status, PrStatus::Open | PrStatus::Draft))
            .then(|| self.detail_key())
            .flatten()
    }

    /// Keeps the open pull request current while you look at it (`clock::tick`): new checks,
    /// comments and commits show by themselves, with nothing on the page saying it's reading.
    pub fn watch_pr(&mut self, now: i64) -> bool {
        let Some(key) = self.watched_pr() else { return false };
        let d = &mut self.pr_detail;
        if now < d.again_at || d.quiet.is_some() || d.busy.is_some() || d.pending.contains(&key) {
            return false;
        }
        d.again_at = now + LATER;
        d.quiet = Some(key.clone());
        let past = match d.cache.get(&key) {
            Some(Ok(PrDetail { head_oid, diffs: Ok(diffs), .. })) => Some((head_oid.clone(), diffs.clone())),
            _ => None,
        };
        let (dir, number) = key.clone();
        let started = self.try_spawn_job(move || {
            let detail = fetch_past(&dir, number, past);
            Box::new(move |s: &mut Molly| s.land_quiet_pr(key, detail))
        });
        if !started {
            self.pr_detail.quiet = None;
        }
        true
    }

    fn land_quiet_pr(&mut self, key: DetailKey, detail: Result<PrDetail, PrError>) {
        let d = &mut self.pr_detail;
        // Something newer was asked for since, or an action is changing it.
        if d.quiet.as_ref() != Some(&key) {
            return;
        }
        d.quiet = None;
        let news = d.settling.take();
        if d.busy.is_some() {
            return;
        }
        let was = matches!(d.cache.get(&key), Some(Ok(old)) if detail.as_ref().is_ok_and(|new| old.head_oid == new.head_oid))
            || detail.is_err();
        // One that fails tries again later: what shows was true a moment ago.
        if let Ok(new) = detail {
            // A press that asked about other commits doesn't count for these.
            if !was {
                d.armed = None;
            }
            d.finish(key, Ok(new));
            self.pr_detail.again_at = crate::clock::now() + self.pr_wait();
        }
        // Without new commits the page looks the same, so the chat's news is told after all.
        if was && let Some((id, what)) = news {
            self.chat_toast(id, what);
        }
    }

    /// When the open pull request wants its next look, for the frame clock's wake.
    pub fn next_pr_wake(&self, now: i64) -> Option<i64> {
        self.watched_pr().map(|_| self.pr_detail.again_at.max(now + 1))
    }

    /// Rereads after an action. A read already under way may have missed it, so another follows.
    fn reread_pr(&mut self, key: DetailKey) {
        if self.pr_detail.pending.contains(&key) {
            self.pr_detail.again.insert(key);
        } else {
            self.read_pr(key);
        }
    }

    pub fn pr_shown(&self) -> Option<&Result<PrDetail, PrError>> {
        self.pr_detail.cache.get(&self.detail_key()?)
    }

    pub fn pr_detail_loading(&self) -> bool {
        self.detail_key().is_some_and(|k| self.pr_detail.pending.contains(&k))
    }

    /// Whether nothing is written in the review box.
    pub fn pr_reply_is_empty(&self) -> bool {
        self.detail_key().and_then(|key| self.pr_detail.replies.get(&key)).is_none_or(|r| r.text.trim().is_empty())
    }

    /// Shows one file's changes, from a comment on it, and says which file on the page that is.
    pub fn show_pr_file(&mut self, path: &str) -> Option<usize> {
        self.pr_detail.files = true;
        self.pr_detail.expanded.insert(path.to_owned());
        self.pr_shown()?.as_ref().ok()?.files.iter().position(|f| f.path == path)
    }

    pub fn toggle_pr_file(&mut self, path: &str) {
        if !self.pr_detail.expanded.remove(path) {
            self.pr_detail.expanded.insert(path.to_owned());
        }
    }

    /// Whether `action` just worked on the pull request that shows: for a moment, and for as long
    /// as the page is still reading what changed.
    pub fn pr_did(&self, action: PrAction) -> bool {
        let Some(key) = self.detail_key() else { return false };
        self.pr_detail.done.as_ref().is_some_and(|(k, a)| *k == key && *a == action)
            && (self.morphs.answered(ACTIONS) || self.pr_detail_loading())
    }

    /// A press on an action's button, at `now` on the window's clock. Says whether it counted.
    ///
    /// The button that confirms lies where the first press was, so a double click, or a held key,
    /// would merge or close at once. Each press too soon starts the wait again.
    pub fn press_pr_action(&mut self, action: PrAction, now: f64) -> bool {
        if action.confirms() {
            let own = crate::checkpoints::discard::on_its_own(&mut self.pr_detail.armed_at, now);
            if self.pr_detail.armed == Some(action) && !own {
                return false;
            }
        }
        self.pr_action(action);
        true
    }

    /// Runs an action on the open pull request: an action that confirms arms on the first
    /// press and runs on the second.
    pub fn pr_action(&mut self, action: PrAction) {
        let Some(key) = self.detail_key() else { return };
        if let Some(((_, number), _)) = &self.pr_detail.busy {
            self.notify(format!("Waiting for GitHub to finish the action on #{number}."));
            return;
        }
        if self.pr_detail_loading() {
            self.notify("Wait for the pull request to refresh before submitting changes.");
            return;
        }
        let body = self.pr_detail.replies.get(&key).map(|r| r.text.clone()).unwrap_or_default();
        if action.needs_body() && body.trim().is_empty() {
            self.notify(if action == PrAction::Comment {
                "Write a comment first."
            } else {
                "Say what to change first."
            });
            return;
        }
        if action.confirms() && self.pr_detail.armed != Some(action) {
            self.pr_detail.armed = Some(action);
            self.pressed.asks_anew();
            return;
        }
        self.pr_detail.armed = None;
        let Some(Ok(detail)) = self.pr_detail.cache.get(&key) else { return };
        if action.merges() && detail.head_oid.is_empty() {
            self.notify("Refresh the pull request before merging.");
            return;
        }
        let detail = detail.clone();
        self.pr_detail.busy = Some((key.clone(), action));
        self.pr_detail.done = None;
        let (dir, number) = key.clone();
        let gh = gh_binary();
        let started = self.try_spawn_job(move || {
            let result = match gh {
                None => Err("GitHub CLI isn't installed".to_owned()),
                Some(gh) => perform(&gh, &dir, action, &detail, &body),
            };
            Box::new(move |s: &mut Molly| {
                s.pr_detail.busy = None;
                match result {
                    Ok(done) => {
                        if (action.needs_body() || action == PrAction::Approve)
                            && s.pr_detail.replies.get(&key).is_some_and(|r| r.text == body)
                        {
                            s.pr_detail.replies.remove(&key);
                        }
                        let words = format!("#{number} · {done}");
                        // The page shows what changed. A merge that still waits needs its words.
                        let shows = s.detail_key().as_ref() == Some(&key) && (!action.merges() || done == MERGED);
                        if shows {
                            s.pr_now(&key, action);
                            s.pr_detail.done = Some((key.clone(), action));
                            s.morphs.answer(ACTIONS);
                            s.say(words);
                        } else {
                            s.notify_activity(words);
                        }
                    }
                    Err(why) => s.notify(format!("GitHub action failed on #{number}. {why}")),
                }
                // A failure can mean the page was out of date, so both ways show what is true now.
                if s.current_project().is_some_and(|p| p.path == dir) {
                    s.reread_pull_requests((dir, s.pr_filter));
                }
                s.reread_pr(key);
            })
        });
        if !started {
            self.pr_detail.busy = None;
            self.notify(format!("GitHub action failed on #{number}. {NOT_STARTED}"));
        }
    }

    /// Shows what an action that worked made of the pull request, before it has been read again.
    fn pr_now(&mut self, key: &DetailKey, action: PrAction) {
        let Some(Ok(d)) = self.pr_detail.cache.get_mut(key) else { return };
        d.status = match action {
            PrAction::Merge(_) | PrAction::AutoMerge(_) => PrStatus::Merged,
            PrAction::Close => PrStatus::Closed,
            PrAction::Ready | PrAction::Reopen => PrStatus::Open,
            PrAction::ToDraft => PrStatus::Draft,
            PrAction::Approve | PrAction::RequestChanges | PrAction::Comment => return,
        };
        d.ended = matches!(d.status, PrStatus::Merged | PrStatus::Closed).then(crate::pull_requests::now);
        // So do the chats it's linked to.
        let state = match d.status {
            PrStatus::Merged => "MERGED",
            PrStatus::Closed => "CLOSED",
            PrStatus::Open | PrStatus::Draft => "OPEN",
        };
        for link in self.threads.iter_mut().flat_map(|t| &mut t.links).filter(|l| l.url == d.url) {
            link.state = state.into();
        }
    }

    /// Checks the pull request's branch out in a new Terminal tab with gh's own command, so
    /// the person sees what runs. It runs in the project's folder: a chat in a worktree gives way
    /// to a new one, so its files stay as they are.
    pub fn check_out_pr(&mut self, number: u64) {
        let Some(project) = self.current_project().map(|p| p.path.clone()) else { return };
        if self.terminal_cwd().as_ref() != Some(&project) {
            self.start_new_chat();
            self.sync_draft();
        }
        self.run_in_new_terminal(format!("gh pr checkout {number}\r"));
    }

    /// Starts a new chat in the project with the pull request as a context chip.
    pub fn ask_about_pr(&mut self) {
        let Some(Ok(d)) = self.pr_shown() else { return };
        let context = d.context();
        self.start_new_chat();
        self.sync_draft();
        self.composer_context.retain(|c| c != &context);
        self.composer_context.push(context);
        self.pending_focus = Some(crate::browser::COMPOSER_KEY);
    }
}

/// A sample pull request for `--scene pr-detail`. Fixture scenes only; never default state.
/// Just after an approval went through, while its button still says so.
pub fn done_scene(s: &mut Molly) {
    scene(s);
    s.pr_detail.done = s.detail_key().map(|key| (key, PrAction::Approve));
    s.morphs.answer(ACTIONS);
}

pub fn scene(s: &mut Molly) {
    crate::pull_requests::scene(s, false);
    let now = crate::pull_requests::now();
    let detail = PrDetail {
        id: "PR_412".into(),
        head_oid: "e4f5a6b7c8d9".into(),
        auto_merge: false,
        number: 412,
        title: "Retry fetch with exponential backoff".into(),
        body: "Network blips fail the whole sync today. This retries `fetch_json` up to **3 times** with a doubling delay.\n\n- 200 ms base delay\n- Gives up on 4xx answers\n- Logs each retry".into(),
        author: "chloe".into(),
        status: PrStatus::Open,
        url: "https://github.com/acme/rocket/pull/412".into(),
        head: "retry-fetch".into(),
        base: "main".into(),
        created: Some(now - 2 * 86_400),
        updated: Some(now - 2 * 3600),
        ended: None,
        merged_by: None,
        additions: 48,
        deletions: 6,
        changed_files: 2,
        files: vec![
            PrFile { path: "src/net/fetch.rs".into(), additions: 40, deletions: 6, change: "modified".into() },
            PrFile { path: "src/net/tests.rs".into(), additions: 8, deletions: 0, change: "modified".into() },
        ],
        commits: vec![
            PrCommit { oid: "a1b2c3d".into(), headline: "Retry fetch_json with backoff".into(), author: "chloe".into(), when: Some(now - 2 * 86_400) },
            PrCommit { oid: "e4f5a6b".into(), headline: "Don't retry client errors".into(), author: "chloe".into(), when: Some(now - 3 * 3600) },
        ],
        labels: vec!["networking".into(), "reliability".into()],
        review: Some(Review::Approved),
        reviewers: vec![Reviewer { name: "sam".into(), verdict: Some(Verdict::Approved) }, Reviewer { name: "ana".into(), verdict: None }],
        assignees: vec!["chloe".into()],
        milestone: Some("v0.9".into()),
        checks: vec![
            PrCheck { name: "test (macos)".into(), workflow: "CI".into(), state: Checks::Passing, outcome: "Success".into(), url: String::new() },
            PrCheck { name: "lint".into(), workflow: "CI".into(), state: Checks::Passing, outcome: "Success".into(), url: String::new() },
        ],
        mergeable: Mergeable::Clean,
        events: vec![
            PrEvent { author: "sam".into(), when: Some(now - 5 * 3600), body: "Could we cap the total wait too?".into(), verdict: None },
            PrEvent { author: "sam".into(), when: Some(now - 2 * 3600), body: "Looks good with the cap.".into(), verdict: Some(Verdict::Approved) },
        ],
        threads: Some(Vec::new()),
        mine: Some(false),
        me: None,
        diffs: Ok(split_diff("diff --git a/src/net/fetch.rs b/src/net/fetch.rs\n@@ -10,6 +10,12 @@\n pub fn fetch_json(url: &str) -> Result<Value> {\n-    get(url)\n+    let mut delay = BASE_DELAY;\n+    for attempt in 0..3 {\n+        match get(url) {\n+            Ok(v) => return Ok(v),\n+            Err(e) if e.is_client() => return Err(e),\n+            Err(_) => sleep(delay),\n+        }\n+        delay *= 2;\n+    }\n }\n")),
    };
    s.pr_detail.cache.insert(("/fixture/rocket".into(), 412), Ok(detail));
    s.pr_detail.open = Some(412);
}

/// The sample with a failing check, or with changes asked for on lines of the code.
pub fn trouble_scene(s: &mut Molly, fix: crate::pr_fix::PrFix) {
    use crate::pr_fix::PrFix;
    scene(s);
    let now = crate::pull_requests::now();
    let Some(Ok(d)) = s.pr_detail.cache.values_mut().next() else { return };
    match fix {
        PrFix::Checks => {
            let check = &mut d.checks[0];
            (check.state, check.outcome) = (Checks::Failing, "Failure".into());
            check.url = "https://github.com/acme/rocket/actions/runs/42/job/9".into();
            d.mergeable = Mergeable::Blocked;
        }
        PrFix::Conflicts => d.mergeable = Mergeable::Conflicts,
        PrFix::Review => {
            d.mergeable = Mergeable::Blocked;
            d.review = Some(Review::ChangesRequested);
            d.reviewers[0].verdict = Some(Verdict::ChangesRequested);
            (d.events[1].body, d.events[1].verdict) =
                ("Nearly there. Two things on the code.".into(), Some(Verdict::ChangesRequested));
            let said = |author: &str, ago: i64, body: &str| PrEvent {
                author: author.into(),
                when: Some(now - ago),
                body: body.into(),
                verdict: None,
            };
            let on = |path: &str, line, resolved, code: &str, comments| PrThread {
                path: path.into(),
                line: Some(line),
                resolved,
                code: code.into(),
                comments,
            };
            d.threads = Some(vec![
                on(
                    "src/net/fetch.rs",
                    18,
                    false,
                    "+            Err(_) => sleep(delay),\n+        }\n+        delay *= 2;",
                    vec![
                        said("sam", 7300, "This can wait up to 1.4 s. Please stop after one second in total."),
                        said("chloe", 5400, "Good point, I’ll cap it."),
                    ],
                ),
                on(
                    "src/net/tests.rs",
                    31,
                    false,
                    " #[test]\n+fn gives_up_on_a_client_error() {\n+    let server = answers(&[400]);",
                    vec![said("sam", 7250, "Can you add a test for a `404`?")],
                ),
                on("src/net/fetch.rs", 11, true, "", vec![said("sam", 90_000, "Name this `BASE_DELAY`.")]),
            ]);
        }
    }
}

/// The sample at one step on its way to being merged.
pub fn journey_scene(s: &mut Molly, step: &str) {
    if step == "fixing" {
        trouble_scene(s, crate::pr_fix::PrFix::Checks);
        let mut t = crate::thread::Thread::new(90, "Fix the failing checks".into(), s.active_project);
        t.worktree_branch = Some("retry-fetch".into());
        t.status = crate::thread::ThreadStatus::Working;
        s.threads.push(t);
        return;
    }
    scene(s);
    let merge = PrAction::Merge(MergeMethod::Squash);
    match step {
        "confirm" => s.pr_detail.armed = Some(merge),
        "merging" => s.pr_detail.busy = s.detail_key().map(|key| (key, merge)),
        _ => {}
    }
    let Some(Ok(d)) = s.pr_detail.cache.values_mut().next() else { return };
    match step {
        "running" => {
            (d.checks[0].state, d.checks[0].outcome) = (Checks::Pending, "In progress".into());
            d.mergeable = Mergeable::Blocked;
        }
        "merged" => {
            (d.status, d.merged_by, d.ended) =
                (PrStatus::Merged, Some("chloe".into()), Some(crate::pull_requests::now()))
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_request_reads_with_its_reviews_checks_and_files() {
        let json = r#"{
            "number": 15306, "title": "Bump Go", "body": "Updates Go.", "author": {"login": "app/github-actions", "is_bot": true},
            "state": "MERGED", "isDraft": false, "url": "https://github.com/cli/cli/pull/15306",
            "headRefName": "bump-go", "baseRefName": "trunk", "createdAt": "2026-12-10T03:17:03Z", "updatedAt": "2026-12-10T05:35:21Z",
            "mergedAt": "2026-12-10T05:35:20Z", "closedAt": "2026-12-10T05:35:20Z", "mergedBy": {"login": "babakks", "name": "B"},
            "additions": 2, "deletions": 2, "changedFiles": 2,
            "files": [{"path": "go.mod", "additions": 1, "deletions": 1, "changeType": "MODIFIED"}],
            "commits": [{"oid": "b9fc8ef0dca7", "messageHeadline": "Bump Go to 1.27.5", "authors": [{"login": "web-flow", "name": "cli automation"}], "committedDate": "2026-12-10T03:16:59Z"}],
            "labels": [{"name": "deps", "color": "ededed"}],
            "reviewDecision": "APPROVED",
            "reviews": [
                {"author": {"login": "bot"}, "body": "Approval recommended", "state": "COMMENTED", "submittedAt": "2026-12-10T03:20:00Z"},
                {"author": {"login": "babakks"}, "body": "", "state": "APPROVED", "submittedAt": "2026-12-10T05:30:00Z"},
                {"author": {"login": "babakks"}, "body": "", "state": "COMMENTED", "submittedAt": "2026-12-10T05:31:00Z"}
            ],
            "reviewRequests": [{"__typename": "User", "login": "sergiou87"}],
            "comments": [{"author": {"login": "andy"}, "body": "Thanks!", "createdAt": "2026-12-10T04:00:00Z"}],
            "statusCheckRollup": [
                {"__typename": "CheckRun", "name": "build", "workflowName": "CI", "status": "COMPLETED", "conclusion": "SUCCESS", "detailsUrl": "https://x/1"},
                {"__typename": "StatusContext", "context": "ci/legacy", "state": "PENDING", "targetUrl": "https://x/2"}
            ],
            "mergeable": "UNKNOWN", "mergeStateStatus": "UNKNOWN", "assignees": [], "milestone": null
        }"#;
        for (state, expected) in
            [("CLEAN", Mergeable::Clean), ("UNSTABLE", Mergeable::Unstable), ("HAS_HOOKS", Mergeable::Clean)]
        {
            let data = json.replace("UNKNOWN", state).replace("APPROVED", "REVIEW_REQUIRED");
            let detail = parse(&data).unwrap();
            assert_eq!((detail.mergeable, detail.review), (expected, Some(Review::Required)));
        }
        let d = parse(json).unwrap();
        assert_eq!(
            (d.status, d.author.as_str(), d.merged_by.as_deref()),
            (PrStatus::Merged, "github-actions", Some("babakks"))
        );
        assert_eq!(d.repo(), "cli/cli");
        assert_eq!(d.commits[0].oid, "b9fc8ef");
        assert_eq!(d.commits[0].author, "cli automation");
        assert_eq!(
            d.reviewers,
            vec![
                Reviewer { name: "bot".into(), verdict: Some(Verdict::Commented) },
                Reviewer { name: "babakks".into(), verdict: Some(Verdict::Approved) },
                Reviewer { name: "sergiou87".into(), verdict: None },
            ],
            "a later plain comment doesn't undo an approval"
        );
        let said: Vec<&str> = d.events.iter().map(|e| e.author.as_str()).collect();
        assert_eq!(said, ["bot", "andy", "babakks"], "reviews and comments in time order; empty comments left out");
        assert_eq!(d.checks[0].outcome, "Success");
        assert_eq!(
            (d.checks[1].name.as_str(), d.checks[1].state, d.checks[1].outcome.as_str()),
            ("ci/legacy", Checks::Pending, "Pending")
        );
        assert_eq!(d.checks_rollup(), Some(Checks::Pending));
        assert_eq!(d.labels, ["deps"]);
        let ctx = d.context();
        assert_eq!(
            (ctx.kind, ctx.title.as_str(), ctx.source.as_str()),
            (ContextKind::PullRequest, "#15306 Bump Go", "cli/cli")
        );
        assert!(ctx.body.starts_with("Pull request #15306 in cli/cli: Bump Go (https://github.com/cli/cli/pull/15306)\nBranch: bump-go → trunk · Merged"));
    }

    #[test]
    fn actions_run_gh_with_the_right_words() {
        let url = "https://github.com/acme/rocket/pull/7";
        let d = parse(&format!(r#"{{"number": 7, "id": "PR_7", "url": "{url}", "headRefOid": "abc123"}}"#)).unwrap();
        assert_eq!(
            PrAction::Merge(MergeMethod::Squash).args(&d, "private review draft"),
            ["pr", "merge", url, "--squash", "--match-head-commit", "abc123"]
        );
        assert_eq!(
            PrAction::AutoMerge(MergeMethod::Rebase).args(&d, ""),
            [
                "api",
                "graphql",
                "--hostname",
                "github.com",
                "-f",
                AUTO_MERGE,
                "-f",
                "id=PR_7",
                "-f",
                "method=REBASE",
                "-f",
                "head=abc123"
            ]
        );
        assert_eq!(PrAction::ToDraft.args(&d, ""), ["pr", "ready", url, "--undo"]);
        assert_eq!(
            PrAction::RequestChanges.args(&d, " cap the wait "),
            ["pr", "review", url, "--request-changes", "--body", "cap the wait"]
        );
        assert_eq!(PrAction::Comment.args(&d, "thanks"), ["pr", "comment", url, "--body", "thanks"]);
        assert_eq!(PrAction::Approve.args(&d, ""), ["pr", "review", url, "--approve"]);
    }

    #[test]
    fn a_chat_knows_at_once_what_became_of_its_pull_request() {
        let mut s = crate::tests::hermetic();
        scene(&mut s);
        let (key, url) = (s.detail_key().unwrap(), s.pr_shown().unwrap().as_ref().unwrap().url.clone());
        s.threads.push(crate::thread::Thread::new(1, "Retry".into(), None));
        s.threads[0].links.push(crate::links::placeholder(
            crate::thread::LinkKind::PullRequest,
            "acme/rocket",
            412,
            &url,
        ));
        for (action, ended) in [
            (PrAction::Close, Some("Closed")),
            (PrAction::Reopen, None),
            (PrAction::Merge(MergeMethod::Squash), Some("Merged")),
        ] {
            s.pr_now(&key, action);
            assert_eq!(s.threads[0].links[0].ended(), ended);
        }
    }

    #[test]
    fn merging_and_closing_ask_twice_and_reviews_need_words() {
        let mut s = crate::tests::hermetic();
        scene(&mut s);
        s.pr_action(PrAction::Merge(MergeMethod::Squash));
        assert_eq!(
            (s.pr_detail.armed, s.pr_detail.busy.as_ref()),
            (Some(PrAction::Merge(MergeMethod::Squash)), None),
            "the first press arms"
        );
        s.pr_action(PrAction::Merge(MergeMethod::Squash));
        assert_eq!(s.pr_detail.armed, None);
        assert_eq!(
            s.toast.as_ref().map(|t| t.message.as_str()),
            Some("GitHub action failed on #412. GitHub CLI isn't installed"),
            "the second runs (no gh in tests)"
        );
        s.pr_action(PrAction::RequestChanges);
        assert_eq!(s.toast.as_ref().map(|t| t.message.as_str()), Some("Say what to change first."));
    }

    /// A stand-in for gh that logs each call and answers from files beside it: `view.json`,
    /// `list.json`, `run.log` and `job.log`. `view.err` or `act.err` makes a read or an action
    /// fail with that text, and `after.json` is what a read finds once an action has run.
    #[cfg(unix)]
    struct FakeGh(std::path::PathBuf);

    #[cfg(unix)]
    impl FakeGh {
        fn new(name: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir().join(format!("molly-gh-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let gh = Self(dir);
            gh.write(
                "gh",
                r#"#!/bin/sh
d="$(dirname "$0")"
printf '%s\n' "$*" >> "$d/calls.log"
case "$1 $2" in
  "pr view") if [ -f "$d/view.err" ]; then cat "$d/view.err" >&2; exit 1; fi; cat "$d/view.json" ;;
  "pr list") cat "$d/list.json" ;;
  "pr diff") ;;
  "api --hostname") cat "$d/threads.json" ;;
  "run view") case "$*" in *--log-failed*) cat "$d/failed.log" 2>/dev/null || true ;; *) cat "$d/job.log" ;; esac ;;
  *) if [ -f "$d/after.json" ]; then cp "$d/after.json" "$d/view.json"; fi
     if [ -f "$d/act.err" ]; then cat "$d/act.err" >&2; exit 1; fi ;;
esac
"#,
            );
            std::fs::set_permissions(gh.0.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
            gh.write("list.json", "[]");
            gh.write("view.json", &Self::view("OPEN", "CLEAN", "false"));
            crate::pull_requests::TEST_GH.set(Some(gh.0.join("gh")));
            gh
        }

        fn view(state: &str, merge: &str, auto: &str) -> String {
            let auto = if auto == "true" { r#"{"mergeMethod": "SQUASH"}"# } else { "null" };
            format!(
                r#"{{"id": "PR_node", "number": 412, "title": "Retry fetch", "state": "{state}", "url": "https://github.com/acme/rocket/pull/412",
                "headRefName": "retry-fetch", "headRefOid": "e4f5a6b7", "baseRefName": "main", "mergeable": "MERGEABLE", "mergeStateStatus": "{merge}", "autoMergeRequest": {auto}}}"#
            )
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.0.join(name), text).unwrap();
        }

        fn remove(&self, name: &str) {
            std::fs::remove_file(self.0.join(name)).unwrap();
        }

        /// The calls so far that start with `prefix`.
        fn calls(&self, prefix: &str) -> Vec<String> {
            std::fs::read_to_string(self.0.join("calls.log"))
                .unwrap_or_default()
                .lines()
                .filter(|l| l.starts_with(prefix))
                .map(str::to_owned)
                .collect()
        }

        /// Molly with a project here and #412 open on the page, read through this gh.
        fn molly(&self) -> Molly {
            let mut s = crate::tests::hermetic();
            s.projects.push(crate::state::Project {
                id: 901,
                name: "rocket".into(),
                path: self.0.to_string_lossy().into_owned(),
            });
            s.active_project = Some(901);
            s.open_pr(412);
            assert!(matches!(s.pr_shown(), Some(Ok(_))), "{:?}", s.pr_shown());
            s
        }
    }

    #[cfg(unix)]
    impl Drop for FakeGh {
        fn drop(&mut self) {
            crate::pull_requests::TEST_GH.set(None);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    fn twice(s: &mut Molly, action: PrAction) -> String {
        (s.toast, s.said) = (None, None);
        s.pr_action(action);
        s.pr_action(action);
        s.said.clone().or_else(|| s.toast.as_ref().map(|t| t.message.clone())).unwrap_or_default()
    }

    #[cfg(unix)]
    #[test]
    fn a_merge_names_the_pull_request_and_the_commit_that_was_read() {
        let gh = FakeGh::new("merge");
        let mut s = gh.molly();
        gh.write("after.json", &FakeGh::view("MERGED", "UNKNOWN", "false"));
        let said = twice(&mut s, PrAction::Merge(MergeMethod::Squash));
        assert_eq!(
            gh.calls("pr merge"),
            ["pr merge https://github.com/acme/rocket/pull/412 --squash --match-head-commit e4f5a6b7"]
        );
        assert_eq!(said, "#412 · Pull request merged");
        assert!(s.toast.is_none() && s.pr_did(PrAction::Merge(MergeMethod::Squash)), "the page says so");
        assert_eq!(s.pr_shown().unwrap().as_ref().unwrap().status, PrStatus::Merged);
    }

    #[cfg(unix)]
    #[test]
    fn merge_when_ready_never_merges_at_once() {
        let gh = FakeGh::new("auto");
        gh.write("view.json", &FakeGh::view("OPEN", "BLOCKED", "false"));
        let mut s = gh.molly();
        gh.write("after.json", &FakeGh::view("OPEN", "BLOCKED", "true"));
        let said = twice(&mut s, PrAction::AutoMerge(MergeMethod::Rebase));
        assert!(
            gh.calls("pr merge").is_empty(),
            "`gh pr merge --auto` merges at once when no required check is missing"
        );
        let asked = gh.calls("api graphql");
        assert!(
            asked.len() == 1
                && [
                    "enablePullRequestAutoMerge",
                    "id=PR_node",
                    "method=REBASE",
                    "head=e4f5a6b7",
                    "--hostname github.com"
                ]
                .iter()
                .all(|w| asked[0].contains(w)),
            "{asked:?}"
        );
        assert!(said.contains("Auto-merge is on"), "{said}");

        // GitHub has nothing to wait for: Molly says so and shows where it stands, unmerged.
        gh.write("after.json", &FakeGh::view("OPEN", "UNSTABLE", "false"));
        gh.write("act.err", "gh: Pull request Pull request is in unstable status\n");
        let said = twice(&mut s, PrAction::AutoMerge(MergeMethod::Rebase));
        assert!(said.contains("nothing to wait for"), "{said}");
        assert!(gh.calls("pr merge").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn what_a_merge_did_is_read_back_from_github() {
        let gh = FakeGh::new("outcome");
        let mut s = gh.molly();
        // A queued pull request isn't merged yet.
        gh.write("after.json", &FakeGh::view("OPEN", "CLEAN", "false"));
        let said = twice(&mut s, PrAction::Merge(MergeMethod::Merge));
        assert!(said.contains("merge queue") && !said.contains("Pull request merged"), "{said}");
        assert!(s.toast.is_some(), "the page can't show that it waits");
        // An answer that got lost can still have merged.
        gh.write("act.err", "GitHub didn't answer in time.");
        gh.write("after.json", &FakeGh::view("MERGED", "UNKNOWN", "false"));
        assert_eq!(twice(&mut s, PrAction::Merge(MergeMethod::Merge)), "#412 · Pull request merged");
        // A refusal is a failure, and the page shows what is true now.
        gh.write("view.json", &FakeGh::view("OPEN", "CLEAN", "false"));
        s.refresh_pr();
        gh.write("act.err", "GraphQL: Head branch was modified. Review and try the merge again. (mergePullRequest)");
        gh.write("after.json", &FakeGh::view("OPEN", "BLOCKED", "false"));
        assert_eq!(
            twice(&mut s, PrAction::Merge(MergeMethod::Merge)),
            "GitHub action failed on #412. Head branch was modified. Review and try the merge again. (mergePullRequest)"
        );
        assert_eq!(s.pr_shown().unwrap().as_ref().unwrap().mergeable, Mergeable::Blocked);
    }

    #[cfg(unix)]
    #[test]
    fn what_github_did_without_answering_isnt_called_a_failure() {
        let gh = FakeGh::new("unanswered");
        gh.write("threads.json", r#"{"data": {"viewer": {"login": "chloe"}}}"#);
        let mut s = gh.molly();
        let key = s.detail_key().unwrap();
        let with =
            |state: &str, more: &str| FakeGh::view(state, "CLEAN", "false").replacen('{', &format!("{{{more}"), 1);
        gh.write("act.err", "Post \"https://api.github.com/graphql\": unexpected EOF\n");
        let said = |s: &mut Molly, action| {
            (s.toast, s.said) = (None, None);
            s.pr_action(action);
            s.said.clone().or_else(|| s.toast.as_ref().map(|t| t.message.clone())).unwrap_or_default()
        };
        // The same words from before, or from someone else, aren't the comment just sent.
        let old =
            r#""comments": [{"author": {"login": "chloe"}, "body": "Thanks", "createdAt": "2026-12-09T10:00:00Z"}"#;
        gh.write("view.json", &with("OPEN", &format!("{old}],")));
        s.refresh_pr();
        s.pr_detail.replies.insert(key.clone(), rune::TextEdit::new("Thanks\n"));
        assert!(said(&mut s, PrAction::Comment).contains("failed"));
        assert_eq!(s.pr_detail.replies[&key].text, "Thanks\n", "still there to send");
        let theirs = format!("{old}, {{\"author\": {{\"login\": \"sam\"}}, \"body\": \"Thanks\"}}],");
        gh.write("after.json", &with("OPEN", &theirs));
        assert!(said(&mut s, PrAction::Comment).contains("failed"), "someone else's");
        let sent = format!("{old}, {{\"author\": {{\"login\": \"chloe\"}}, \"body\": \"Thanks\"}}],");
        gh.write("after.json", &with("OPEN", &sent));
        assert_eq!(said(&mut s, PrAction::Comment), "#412 · Comment posted");
        assert!(!s.pr_detail.replies.contains_key(&key), "sending it again would post it twice");
        let approved = r#""reviews": [{"author": {"login": "chloe"}, "state": "APPROVED", "body": ""}],"#;
        gh.write("after.json", &with("OPEN", approved));
        assert_eq!(said(&mut s, PrAction::Approve), "#412 · Approved");
        assert!(said(&mut s, PrAction::Approve).contains("failed"), "that was the one before");
        gh.write("after.json", &with("CLOSED", ""));
        s.pr_action(PrAction::Close);
        assert_eq!(said(&mut s, PrAction::Close), "#412 · Pull request closed");
        assert!(said(&mut s, PrAction::Reopen).contains("failed"));
    }

    #[cfg(unix)]
    #[test]
    fn an_action_that_cant_reach_github_says_so_plainly() {
        let gh = FakeGh::new("plain");
        let mut s = gh.molly();
        for (said, words) in [
            (
                "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com",
                "Can’t reach GitHub. Check your connection or VPN and try again.",
            ),
            ("HTTP 401: Bad credentials (https://api.github.com/graphql)", "Sign in to GitHub, then try again."),
            (
                "unknown flag: --match-head-commit\n\nUsage:  gh pr merge",
                "Your GitHub CLI is too old for this. Install a newer one from cli.github.com, then try again.",
            ),
            ("GraphQL: Not allowed (approve)", "Not allowed (approve)"),
            ("Not at https://me:TOKEN123@example.com/a", "Not at https://example.com/a"),
            ("Not at https://me:TOK/EN123@example.com/a", "Not at https://example.com/a"),
            ("Not at https://example.com/a?private_token=TOKEN123", "Not at https://example.com/a"),
        ] {
            gh.write("act.err", said);
            s.pr_action(PrAction::Approve);
            let toast = s.toast.as_ref().map(|t| t.message.clone()).unwrap_or_default();
            assert_eq!(toast, format!("GitHub action failed on #412. {words}"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn reopening_reads_again_and_a_failed_read_keeps_the_last_copy() {
        let gh = FakeGh::new("reopen");
        let mut s = gh.molly();
        s.close_pr();
        gh.write("view.json", &FakeGh::view("MERGED", "UNKNOWN", "false"));
        s.open_pr(412);
        assert_eq!(s.pr_shown().unwrap().as_ref().unwrap().status, PrStatus::Merged);
        gh.write("view.err", "error connecting to api.github.com");
        s.refresh_pr();
        assert_eq!(s.pr_shown().unwrap().as_ref().map(|d| d.status), Ok(PrStatus::Merged), "the last copy stays");
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1100.0, 760.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        let banner = rt
            .elements()
            .into_iter()
            .filter_map(|e| e.text.clone())
            .find(|t| t.contains("previous version"))
            .expect("it says the copy is old");
        assert!(banner.contains("Can’t reach GitHub"), "{banner}");
        crate::tests::snap_window(&mut rt, "pr-stale");
        // Coming back to the page reads it again too.
        gh.remove("view.err");
        gh.write("view.json", &FakeGh::view("CLOSED", "UNKNOWN", "false"));
        rt.update(|s, _| {
            s.route = Route::Chat;
            s.sync_pull_requests();
            s.route = Route::PullRequests;
            s.sync_pull_requests();
        });
        assert_eq!(rt.state.pr_shown().unwrap().as_ref().unwrap().status, PrStatus::Closed);
    }

    #[cfg(unix)]
    #[test]
    fn a_read_asked_for_after_an_action_isnt_lost_to_one_already_under_way() {
        let gh = FakeGh::new("reread");
        let mut s = gh.molly();
        gh.write("after.json", &FakeGh::view("MERGED", "UNKNOWN", "false"));
        s.pr_action(PrAction::Merge(MergeMethod::Squash));
        s.defer_jobs();
        s.pr_action(PrAction::Merge(MergeMethod::Squash));
        // Both reads start while the merge is still running.
        s.refresh_pull_requests();
        s.refresh_pr();
        let (lists, views) = (gh.calls("pr list").len(), gh.calls("pr view").len());
        s.finish_jobs();
        s.finish_jobs();
        assert_eq!(gh.calls("pr list").len(), lists + 2, "one that was under way, and one after the merge");
        assert!(gh.calls("pr view").len() >= views + 2);
        assert_eq!(s.pr_shown().unwrap().as_ref().unwrap().status, PrStatus::Merged);
        assert!(!s.pr_loading() && !s.pr_detail_loading());
    }

    #[cfg(unix)]
    #[test]
    fn a_checks_log_is_its_own_jobs_and_shows_when_it_passed() {
        let gh = FakeGh::new("log");
        gh.write("job.log", "all good");
        let mut s = gh.molly();
        s.show_check_log("https://github.com/acme/rocket/actions/runs/42/job/9?pr=412");
        assert_eq!(
            s.ci_log.as_ref().unwrap().result,
            Some(Ok("all good".into())),
            "a passing check has no failed steps, so all of it shows"
        );
        assert!(gh.calls("run view").iter().all(|c| c.contains("--job 9")), "{:?}", gh.calls("run view"));
    }

    #[cfg(unix)]
    #[test]
    fn an_open_pull_request_keeps_itself_current_while_you_look_at_it() {
        let gh = FakeGh::new("live");
        let checks = |state: &str, merge: &str| {
            FakeGh::view("OPEN", merge, "false").replacen(
                '{',
                &format!(
                    r#"{{"statusCheckRollup": [
            {{"name": "test", "status": "{state}", "conclusion": "{}"}}], "#,
                    if state == "COMPLETED" { "SUCCESS" } else { "" }
                ),
                1,
            )
        };
        gh.write("view.json", &checks("IN_PROGRESS", "BLOCKED"));
        let mut s = gh.molly();
        let due = s.pr_detail.again_at;
        s.window_focused(None, false);
        assert_eq!(s.next_pr_wake(due), None, "another app is in front");
        assert!(!s.watch_pr(due));
        s.window_focused(None, true);
        assert!((1..=SOON + 1).contains(&(due - crate::clock::now())), "running checks are looked at soon");
        assert!(!s.watch_pr(due - 1));

        // The answer that lands changes the page, and only a new commit needs its diff again.
        gh.write("view.json", &checks("COMPLETED", "CLEAN"));
        s.defer_jobs();
        assert!(s.watch_pr(due) && !s.watch_pr(due + LATER), "one read at a time");
        assert!(!s.pr_detail_loading(), "the page doesn't say it's reading");
        s.pr_detail.armed = Some(PrAction::Close);
        s.finish_jobs();
        let shown = |s: &Molly| s.pr_shown().unwrap().as_ref().unwrap().clone();
        assert_eq!(
            (shown(&s).mergeable, s.pr_detail.armed, gh.calls("pr diff").len()),
            (Mergeable::Clean, Some(PrAction::Close), 1)
        );
        assert!(s.pr_detail.again_at > crate::clock::now() + SOON, "nothing is moving now");
        gh.write("view.json", &checks("COMPLETED", "CLEAN").replace("e4f5a6b7", "11112222"));
        s.pr_detail.again_at = 0;
        s.defer_jobs();
        assert!(s.watch_pr(1));
        s.finish_jobs();
        assert_eq!(
            (s.pr_detail.armed, gh.calls("pr diff").len()),
            (None, 2),
            "a press about other commits doesn't count for these"
        );

        // A read that fails says nothing, and one overtaken by an action is dropped.
        gh.write("view.err", "HTTP 502\n");
        s.pr_detail.again_at = 0;
        s.defer_jobs();
        assert!(s.watch_pr(1));
        s.finish_jobs();
        assert!(s.pr_detail.stale.is_empty() && matches!(s.pr_shown(), Some(Ok(_))));
        gh.remove("view.err");
        let key = s.detail_key().unwrap();
        s.pr_detail.quiet = Some(key.clone());
        s.refresh_pr();
        s.land_quiet_pr(key, Ok(PrDetail { title: "Older".into(), ..shown(&s) }));
        assert_eq!(shown(&s).title, "Retry fetch");
        gh.write("view.json", &FakeGh::view("MERGED", "UNKNOWN", "false"));
        s.pr_detail.again_at = 0;
        s.defer_jobs();
        assert!(s.watch_pr(1));
        s.finish_jobs();
        assert_eq!(shown(&s).status, PrStatus::Merged);
        assert_eq!(s.next_pr_wake(1), None, "a merged one is done changing");
    }

    #[cfg(unix)]
    #[test]
    fn a_finished_fix_shows_on_the_page_or_is_told() {
        let gh = FakeGh::new("settling");
        let failed = FakeGh::view("OPEN", "BLOCKED", "false").replacen(
            '{',
            r#"{"statusCheckRollup": [{"name": "test", "status": "COMPLETED", "conclusion": "FAILURE"}], "#,
            1,
        );
        for (commit, told) in [("11112222", false), ("e4f5a6b7", true)] {
            gh.write("view.json", &failed);
            let mut s = gh.molly();
            let mut chat = crate::thread::Thread::new(90, "Fix the failing checks".into(), s.active_project);
            chat.worktree_branch = Some(s.pr_shown().unwrap().as_ref().unwrap().head.clone());
            s.threads.push(chat);
            let working = |s: &Molly| s.chat_fixing(s.pr_shown().unwrap().as_ref().unwrap()).is_some();
            assert!(!working(&s));
            gh.write("view.json", &failed.replace("e4f5a6b7", commit));
            s.notify_chat(90, "is ready");
            assert!(working(&s) && s.toast.is_none(), "the page is about to say what it did");
            s.defer_jobs();
            assert!(s.watch_pr(1), "it's read at once");
            s.finish_jobs();
            assert!(!working(&s));
            assert_eq!(s.toast.is_some(), told, "without a new commit, the notice tells you");
        }
    }

    #[cfg(unix)]
    #[test]
    fn comments_on_the_code_and_failing_logs_come_from_github() {
        let gh = FakeGh::new("fix");
        gh.write("threads.json", r#"{"data": {"repository": {"pullRequest": {"reviewThreads": {"nodes": [
            {"isResolved": false, "path": "src/a.rs", "line": null, "originalLine": 4, "comments": {"nodes": [{"author": null, "body": "Why?", "createdAt": "2026-12-09T10:00:00Z", "diffHunk": "@@ -1,3 +1,4 @@ fn a\n one\n-two\n+2\n+3\n\\ No newline at end of file"}]}},
            {"isResolved": true, "path": "src/b.rs", "line": 9, "comments": {"nodes": [{"author": {"login": "sam"}, "body": "Done", "createdAt": ""}]}},
            {"isResolved": false, "path": "src/c.rs", "comments": {"nodes": []}}]}}}}}"#);
        gh.write("failed.log", "test\tRun tests\t2026-12-09T10:00:00.1Z assertion failed\n");
        gh.write("view.json", &FakeGh::view("OPEN", "BLOCKED", "false").replacen('{', r#"{"statusCheckRollup": [
            {"name": "test", "workflowName": "CI", "status": "COMPLETED", "conclusion": "FAILURE", "detailsUrl": "https://github.com/acme/rocket/actions/runs/42/job/9"},
            {"context": "deploy", "state": "FAILURE", "targetUrl": "https://deploys.example/1"}], "#, 1));
        let mut s = gh.molly();
        let d = s.pr_shown().unwrap().as_ref().unwrap();
        let threads = d.threads.as_ref().unwrap();
        assert_eq!(
            (threads.len(), threads[0].place().as_str(), threads[0].comments[0].author.as_str()),
            (2, "src/a.rs:4", "ghost")
        );
        assert_eq!(
            (threads[0].code.as_str(), threads[1].code.as_str()),
            ("-two\n+2\n+3", ""),
            "the lines it's about, up to the one it's on"
        );
        assert_eq!(d.open_threads().count(), 1);
        let asked = gh.calls("api --hostname github.com graphql");
        assert!(["owner=acme", "name=rocket", "number=412"].iter().all(|w| asked[0].contains(w)), "{asked:?}");
        s.fix_pr(crate::pr_fix::PrFix::Checks);
        let log = &s.composer_context[1];
        assert_eq!(
            (s.composer_context.len(), log.kind, log.title.as_str(), log.source.as_str(), log.body.as_str()),
            (2, ContextKind::Log, "CI / test", "2 lines", "Run tests\nassertion failed")
        );
        assert!(
            s.composer_context[0].body.contains("- deploy: Failure https://deploys.example/1"),
            "one without a log is still named"
        );
        // Without an answer the page says so rather than showing none.
        gh.remove("threads.json");
        s.open_pr(412);
        assert_eq!(s.pr_shown().unwrap().as_ref().unwrap().threads, None);
    }

    #[test]
    fn checking_out_a_branch_runs_in_the_pull_requests_own_project() {
        let mut s = crate::tests::hermetic();
        let base = std::env::temp_dir().join(format!("molly-pr-checkout-{}", std::process::id()));
        let (project, worktree) = (base.join("rocket"), base.join("other-worktree"));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        let path = |p: &std::path::Path| p.to_string_lossy().into_owned();
        s.projects.push(crate::state::Project { id: 1, name: "rocket".into(), path: path(&project) });
        s.projects.push(crate::state::Project { id: 2, name: "other".into(), path: path(&base) });
        let mut t = crate::thread::Thread::new(1, "Other project's chat".into(), Some(2));
        t.cwd = Some(path(&worktree));
        t.worktree_branch = Some("side".into());
        assert!(t.in_worktree());
        s.threads.push(t);
        s.active_thread = Some(1);
        s.active_project = Some(1);
        s.route = Route::PullRequests;
        s.check_out_pr(412);
        assert_eq!(s.shells.iter().map(|t| t.cwd.clone()).collect::<Vec<_>>(), [path(&project)]);
        assert!(s.visible_shell().is_some(), "the terminal it runs in is on screen");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_failing_check_that_isnt_required_is_named_and_merging_asks_plainly() {
        let mut s = crate::tests::hermetic();
        scene(&mut s);
        let d = s.pr_detail.cache.values_mut().next().unwrap().as_mut().unwrap();
        d.checks[1].state = Checks::Failing;
        d.mergeable = parse(r#"{"mergeable": "MERGEABLE", "mergeStateStatus": "UNSTABLE"}"#).unwrap().mergeable;
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1100.0, 1200.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        let said: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text.clone()).collect();
        assert!(
            said.iter().any(|t| t == "lint failed") && said.iter().any(|t| t == "Not required to merge"),
            "{said:?}"
        );
        assert!(said.iter().any(|t| t == "Merge anyway") && !said.iter().any(|t| t == "Merge when ready"));
        rt.update(|s, _| {
            s.pr_detail.cache.values_mut().next().unwrap().as_mut().unwrap().checks[0].state = Checks::Skipped
        });
        rt.frame(0.0);
        crate::tests::snap_window(&mut rt, "pr-unstable");
        // Auto-merge is already on: nothing offers to turn it on again.
        rt.update(|s, _| {
            let d = s.pr_detail.cache.values_mut().next().unwrap().as_mut().unwrap();
            (d.mergeable, d.auto_merge) = (Mergeable::Blocked, true);
            d.checks[1].state = Checks::Passing;
        });
        rt.frame(0.0);
        let said: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text.clone()).collect();
        assert!(
            said.iter().any(|t| t == "GitHub merges it when it’s ready") && rt.find("pr-merge").is_none(),
            "{said:?}"
        );
        crate::tests::snap_window(&mut rt, "pr-auto");
    }

    #[test]
    fn your_own_unsent_review_isnt_a_request() {
        let d = parse(r#"{"reviews": [{"author": {"login": "chloe"}, "state": "PENDING"}, {"author": {"login": "sam"}, "state": "APPROVED"}, {"author": {"login": "sam"}, "state": "PENDING"}]}"#).unwrap();
        assert_eq!(d.reviewers, [Reviewer { name: "sam".into(), verdict: Some(Verdict::Approved) }]);
    }

    #[test]
    fn the_open_pull_request_links_to_the_chat() {
        let mut s = crate::tests::hermetic();
        scene(&mut s);
        s.pr_detail.open = Some(412);
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), None));
        s.active_thread = Some(1);
        s.link_open_pr();
        assert_eq!(s.threads[0].links.len(), 1, "the PR is linked to the chat");
        assert_eq!(s.threads[0].links[0].kind, crate::thread::LinkKind::PullRequest);
        assert_eq!(s.threads[0].links[0].number, 412);
        // With no chat open, it says so instead of dropping it.
        s.active_thread = None;
        s.link_open_pr();
        assert!(s.toast.as_ref().is_some_and(|t| t.message.contains("Open a chat first")));
    }

    #[test]
    fn navigating_between_reviews_isolates_drafts_confirmations_and_log_reads() {
        let mut s = crate::tests::hermetic();
        scene(&mut s);
        s.defer_jobs();
        let key = s.detail_key().unwrap();
        s.pr_detail.replies.insert(key.clone(), rune::TextEdit::new("Only for 412"));
        s.pr_action(PrAction::Close);
        assert!(s.pr_detail.armed.is_some());
        s.close_pr();
        s.open_pr(413);
        assert!(s.pr_detail.armed.is_none());
        assert!(!s.pr_detail.replies.contains_key(&s.detail_key().unwrap()));
        s.open_pr(412);
        assert_eq!(s.pr_detail.replies[&key].text, "Only for 412");
        s.finish_jobs();
        s.defer_jobs();
        s.show_check_log("https://github.com/o/r/actions/runs/42");
        s.show_check_log("https://github.com/o/r/actions/runs/43");
        s.finish_first_job();
        assert!(s.ci_log.as_ref().unwrap().result.is_none());
        s.finish_jobs();
        assert!(s.ci_log.unwrap().result.is_some());
    }

    #[test]
    fn a_check_with_a_run_reads_its_log() {
        let mut s = crate::tests::hermetic();
        s.show_check_log("https://github.com/o/r/actions/runs/42/job/9");
        assert_eq!(s.overlay, Some(crate::state::Overlay::CiLog));
        assert!(
            s.ci_log
                .as_ref()
                .is_some_and(|l| l.url.contains("42") && matches!(&l.result, Some(Err(e)) if e.contains("GitHub CLI"))),
            "no gh in tests"
        );
        s.show_check_log("https://example.com/no-run");
        assert!(s.toast.as_ref().is_some_and(|t| t.message.contains("no workflow run")));
    }

    #[test]
    fn a_diff_matches_quoted_and_space_containing_file_paths() {
        let diff = r#"diff --git "a/caf\303\251.txt" "b/caf\303\251.txt"
--- /dev/null
+++ "b/caf\303\251.txt"
@@ -0,0 +1 @@
+hello
diff --git a/with b/space.txt b/with b/space.txt
--- a/with b/space.txt
+++ b/with b/space.txt
@@ -1 +1 @@
-old
+new
diff --git a/gone.txt b/gone.txt
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-gone
"#;
        let files = split_diff(diff);
        assert_eq!(
            files.iter().map(|f| f.lines.path.as_str()).collect::<Vec<_>>(),
            ["café.txt", "with b/space.txt", "gone.txt"]
        );
        assert_eq!(files.iter().map(|f| f.lines.stats()).collect::<Vec<_>>(), [(1, 0), (1, 1), (0, 1)]);
    }

    /// Files whose diff has a header and no lines.
    const LINELESS: &str = r#"diff --git a/src/old b/name.rs b/src/new b/name.rs
similarity index 100%
rename from src/old b/name.rs
rename to src/new b/name.rs
diff --git "a/caf\303\251.txt" b/tea room.txt
similarity index 90%
rename from "caf\303\251.txt"
rename to tea room.txt
--- "a/caf\303\251.txt"
+++ b/tea room.txt
@@ -1 +1 @@
-café
+tea
diff --git a/a b/logo.png b/a b/logo.png
index 1111111..2222222 100644
Binary files a/a b/logo.png and b/a b/logo.png differ
diff --git "a/\303\251.sh" "b/\303\251.sh"
old mode 100644
new mode 100755
diff --git a/src/.keep b/src/.keep
new file mode 100644
index 0000000..e69de29
diff --git a/big.lock b/big.lock
index 1111111..2222222 100644
diff --git a/one.txt b/two.txt
similarity index 100%
copy from one.txt
copy to two.txt
"#;

    #[test]
    fn renamed_binary_and_empty_files_keep_their_names_and_say_why_they_show_no_lines() {
        // git ends a spaced name with a tab here.
        let files = split_diff(&LINELESS.replace("+++ b/tea room.txt", "+++ b/tea room.txt\t"));
        let names: Vec<(&str, Option<&str>)> =
            files.iter().map(|f| (f.lines.path.as_str(), f.from.as_deref())).collect();
        assert_eq!(
            names,
            [
                ("src/new b/name.rs", Some("src/old b/name.rs")),
                ("tea room.txt", Some("café.txt")),
                ("a b/logo.png", None),
                ("é.sh", None),
                ("src/.keep", None),
                ("big.lock", None),
                ("two.txt", Some("one.txt")),
            ]
        );
        let why = |at: usize, change: &str, additions: u64| {
            let file = PrFile { path: files[at].lines.path.clone(), additions, deletions: 0, change: change.into() };
            no_lines(&file, Some(&files[at])).map_or("", |(_, why)| why)
        };
        assert_eq!(why(0, "renamed", 0), "Renamed without changes to its contents.");
        assert_eq!(why(1, "renamed", 1), "", "it has lines to show");
        assert_eq!(why(2, "modified", 0), "This is a binary file, so it has no lines to compare.");
        assert_eq!(why(3, "modified", 0), "Only this file’s permissions changed.");
        assert_eq!(why(4, "added", 0), "This file is empty.");
        assert_eq!(why(5, "modified", 9000), "GitHub left this file’s lines out of the diff.");
        assert_eq!(why(6, "copied", 0), "Copied without changes to its contents.");
        let left_out = PrFile { path: "gone".into(), additions: 1, deletions: 0, change: "modified".into() };
        assert_eq!(no_lines(&left_out, None), Some(("Not shown", "GitHub left this file out of the diff.")));
    }

    #[test]
    fn a_missing_diff_says_whether_it_was_too_large_or_failed() {
        let refused =
            "could not find pull request diff: HTTP 406: Sorry, the diff exceeded the maximum number of files (300).";
        assert_eq!(NoDiff::read(Some(1), refused), NoDiff::TooLarge);
        let NoDiff::Failed(why) = NoDiff::read(Some(1), "error connecting to api.github.com") else { panic!() };
        assert!(why.contains("Can’t reach GitHub"), "{why}");
        for (missing, says) in [(NoDiff::TooLarge, "too large"), (NoDiff::Failed("Offline.".into()), "Offline.")] {
            let mut s = crate::tests::hermetic();
            scene(&mut s);
            s.pr_detail.files = true;
            s.pr_detail.cache.values_mut().next().unwrap().as_mut().unwrap().diffs = Err(missing);
            let mut rt = rune::Runtime::new(s, crate::shell::view, (1100.0, 760.0), rune::Env::new(false, 1.0));
            rt.frame(0.0);
            assert!(rt.find("pr-files-web").is_some());
            assert!(rt.elements().into_iter().filter_map(|e| e.text.clone()).any(|t| t.contains(says)));
        }
    }

    #[test]
    fn a_pull_request_on_github_enterprise_keeps_its_server() {
        let d = parse(r#"{"number": 7, "id": "PR_7", "url": "https://git.acme.dev/team/rocket/pull/7"}"#).unwrap();
        assert_eq!(d.repo(), "git.acme.dev/team/rocket");
        let args = PrAction::AutoMerge(MergeMethod::Squash).args(&d, "");
        assert!(args.windows(2).any(|a| a == ["--hostname", "git.acme.dev"]), "{args:?}");
    }

    #[test]
    fn going_back_lands_on_the_row_that_was_open() {
        use rune::{Key, KeyEvent, Mods};
        let mut s = crate::tests::hermetic();
        scene(&mut s);
        s.pr_detail.open = None;
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1100.0, 760.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("pr-row-412", true));
        rt.frame(0.0);
        rt.key(KeyEvent { key: Key::Enter, mods: Mods::default() });
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(rt.state.pr_detail.open, Some(412));
        assert_eq!(rt.presented_focus_key(), Some("pr-back"));
        rt.key(KeyEvent { key: Key::Text(" ".into()), mods: Mods::default() });
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(rt.state.pr_detail.open, None);
        assert_eq!(rt.presented_focus_key(), Some("pr-row-412"));
        // Merged since, so it left the list: the first row takes the keyboard, or the filter where there is one.
        rt.update(|s, _| {
            s.pr_detail.open = Some(9);
            assert_eq!(s.back_to_list(), "pr-row-412");
            s.pr_detail.open = Some(9);
            s.pr_search = rune::TextEdit::new("retry");
            assert_eq!(s.back_to_list(), "pr-filter-all");
        });
    }

    #[test]
    fn a_long_diff_draws_only_the_part_on_screen() {
        let body: String = (0..6000).map(|n| format!("+line {n}\n")).collect();
        let diff = format!(
            "diff --git a/src/net/fetch.rs b/src/net/fetch.rs\n--- a/src/net/fetch.rs\n+++ b/src/net/fetch.rs\n@@ -0,0 +1,6000 @@\n{body}"
        );
        let mut s = crate::tests::hermetic();
        scene(&mut s);
        s.pr_detail.files = true;
        s.pr_detail.expanded.insert("src/net/fetch.rs".into());
        s.pr_detail.cache.values_mut().next().unwrap().as_mut().unwrap().diffs = Ok(split_diff(&diff));
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1100.0, 760.0), rune::Env::new(false, 1.0));
        for _ in 0..3 {
            rt.frame(0.0);
        }
        let drawn: usize = rt
            .elements()
            .into_iter()
            .filter_map(|e| e.text.clone())
            .filter(|t| t.starts_with("line "))
            .map(|t| t.lines().count())
            .sum();
        assert!((38..2000).contains(&drawn), "{drawn} of 6000 lines are built");
        let height = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("pr-diff-0")).unwrap().rect[3];
        assert!(height > 6000.0 * 19.0, "the page still scrolls through all of it: {height}");
    }

    #[test]
    fn a_diff_splits_into_files() {
        let diff = "diff --git a/go.mod b/go.mod\nindex a..b 100644\n--- a/go.mod\n+++ b/go.mod\n@@ -2,3 +2,3 @@\n go 1.27\n-toolchain a\n+toolchain b\n@@ -9 +9 @@\n-x\n+y\ndiff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+hello\n";
        let files = split_diff(diff);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].lines.path, "go.mod");
        assert_eq!(files[0].lines.patch, " go 1.27\n-toolchain a\n+toolchain b\n…\n-x\n+y\n");
        assert_eq!(files[1].lines.stats(), (1, 0));
    }
}
