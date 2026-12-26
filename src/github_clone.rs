//! Clone a repository from GitHub (by picking from `gh repo list` or pasting `owner/repo` / URL)
//! into a local folder with live streaming git progress, then register it as a Molly project.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune::TextEdit;
use serde::Deserialize;

use crate::pull_requests::{gh_binary, known, run_gh};
use crate::state::{Molly, Overlay};

/// How long Git may say nothing. A large project takes as long as it takes.
const SILENCE: Duration = Duration::from_secs(180);

/// One GitHub repository returned by `gh repo list`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoEntry {
    pub name_with_owner: String,
    pub description: String,
    pub is_private: bool,
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RepoListState {
    #[default]
    Idle,
    Loading,
    Ready(Vec<RepoEntry>),
    Unavailable(String),
}

/// Parsed clone target from a GitHub slug (`owner/repo`) or git URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloneTarget {
    /// Human-readable label shown in the UI (`owner/repo` or URL).
    pub label: String,
    /// Argument passed to `git clone -- <spec> <dest>`.
    pub git_url: String,
    /// `owner/repo` when the target is on github.com, so `gh repo clone` can use `gh` auth.
    pub github_slug: Option<String>,
    /// Safe single directory name created inside the clone root.
    pub folder_name: String,
}

/// One selectable row in the Clone from GitHub dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloneChoice {
    Direct(CloneTarget),
    Repo(RepoEntry),
}

impl CloneChoice {
    pub fn key(&self) -> String {
        match self {
            Self::Direct(t) => format!("clone-direct-{}", t.label),
            Self::Repo(r) => format!("clone-repo-{}", r.name_with_owner),
        }
    }

    pub fn target(&self) -> Option<CloneTarget> {
        match self {
            Self::Direct(t) => Some(t.clone()),
            Self::Repo(r) => parse_target(&r.name_with_owner).or_else(|| parse_target(&r.url)),
        }
    }
}

/// Live state for an in-flight clone, updated from `git --progress` stderr lines.
#[derive(Clone, Debug)]
pub struct CloneProgress {
    pub id: u64,
    pub label: String,
    pub dest: PathBuf,
    pub phase: String,
    pub detail: String,
    /// Overall `0.0..=1.0` completion once git starts reporting stages; `None` while connecting.
    pub fraction: Option<f32>,
    pub cancel: Arc<AtomicBool>,
}

/// Parsed progress snapshot from a single git stderr line.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgressTick {
    pub phase: String,
    pub detail: String,
    pub fraction: f32,
}

pub enum CloneOutcome {
    Done(PathBuf),
    Cancelled,
    Failed(String),
}

pub struct CloneState {
    pub query: TextEdit,
    pub repos: RepoListState,
    pub refreshing: bool,
    pub sel: usize,
    pub cloning: Option<CloneProgress>,
    pub error: Option<String>,
    pub existing_path: Option<PathBuf>,
    pub list_request: u64,
    pub clone_request: u64,
}

impl Default for CloneState {
    fn default() -> Self {
        Self {
            query: TextEdit::new(""),
            repos: RepoListState::Idle,
            refreshing: false,
            sel: 0,
            cloning: None,
            error: None,
            existing_path: None,
            list_request: 0,
            clone_request: 0,
        }
    }
}

#[derive(Deserialize)]
struct GhRepoRow {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(rename = "isPrivate", default)]
    is_private: bool,
    #[serde(default)]
    url: String,
}

pub fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let var = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let var = std::env::var_os("HOME");
    var.filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// Where cloned repositories go when the user hasn't picked a custom folder yet.
pub fn default_clone_dir() -> PathBuf {
    home_dir()
        .map(|h| h.join("Projects"))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn effective_clone_dir(configured: &str) -> PathBuf {
    let trimmed = configured.trim();
    if trimmed.is_empty() { default_clone_dir() } else { PathBuf::from(trimmed) }
}

/// Shortens `$HOME/...` to `~/...` for display in the dialog.
pub fn display_path(path: &Path) -> String {
    if let Some(home) = home_dir()
        && let Ok(rel) = path.strip_prefix(&home)
    {
        return if rel.as_os_str().is_empty() { "~".to_owned() } else { format!("~/{}", rel.to_string_lossy()) };
    }
    path.to_string_lossy().into_owned()
}

fn valid_github_part(s: &str, allow_leading_dot: bool) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && (allow_leading_dot || !s.starts_with('.'))
        && !s.starts_with('-')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn safe_folder_name(raw: &str) -> Option<String> {
    let name = raw.trim().strip_suffix(".git").unwrap_or(raw.trim());
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.starts_with('.')
        || name.starts_with('-')
        || name.contains(['/', '\\', ':', '\0'])
    {
        return None;
    }
    Some(name.to_owned())
}

fn github_target(owner: &str, repo_raw: &str) -> Option<CloneTarget> {
    let repo = repo_raw.strip_suffix(".git").unwrap_or(repo_raw);
    if !valid_github_part(owner, false) || !valid_github_part(repo, false) {
        return None;
    }
    let folder_name = safe_folder_name(repo)?;
    let slug = format!("{owner}/{repo}");
    Some(CloneTarget {
        label: slug.clone(),
        git_url: format!("https://github.com/{slug}.git"),
        github_slug: Some(slug),
        folder_name,
    })
}

/// Parses a GitHub `owner/repo` shorthand, GitHub web/git URL, or general git clone URL.
pub fn parse_target(raw: &str) -> Option<CloneTarget> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with('-') || s.chars().any(char::is_whitespace) {
        return None;
    }

    if let Some(rest) = s.strip_prefix("git@github.com:") {
        let mut parts = rest.trim_matches('/').split('/');
        let owner = parts.next()?;
        let repo = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        return github_target(owner, repo);
    }

    let gh_path = s
        .strip_prefix("https://github.com/")
        .or_else(|| s.strip_prefix("http://github.com/"))
        .or_else(|| s.strip_prefix("https://www.github.com/"))
        .or_else(|| s.strip_prefix("http://www.github.com/"))
        .or_else(|| s.strip_prefix("ssh://git@github.com/"))
        .or_else(|| s.strip_prefix("github.com/"));
    if let Some(rest) = gh_path {
        let clean = rest.split(['?', '#']).next().unwrap_or("");
        let mut parts = clean.trim_matches('/').split('/');
        let owner = parts.next()?;
        let repo = parts.next()?;
        return github_target(owner, repo);
    }

    if s.starts_with("https://")
        || s.starts_with("http://")
        || s.starts_with("ssh://")
        || s.starts_with("file://")
        || (s.starts_with("git@") && s.contains(':'))
    {
        let cut = |at: &str| at.split(['?', '#']).next().unwrap_or(at).trim_end_matches('/').to_owned();
        let shown = if s.contains('@') { crate::git_actions::no_sign_in(s) } else { s.to_owned() };
        // The folder's name comes from the address itself, since hiding a password can take an `@` in
        // the name along. A `?` or `#` before the server is the password's own.
        let clean = cut(s);
        let served = clean.split_once('@').is_some_and(|(_, to)| to.contains('/')) || shown.starts_with(&clean);
        let clean = match s[clean.len()..].split_once('@') {
            Some((_, to)) if !served => cut(to),
            _ => clean,
        };
        let tail = clean.rsplit(['/', ':']).next()?;
        let folder_name = safe_folder_name(tail)?;
        return Some(CloneTarget { label: cut(&shown), git_url: s.to_owned(), github_slug: None, folder_name });
    }

    let mut parts = s.trim_matches('/').split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    github_target(owner, repo)
}

/// Parses one `git clone --progress` stderr line into a weighted phase, clean detail, and
/// overall `0.0..=1.0` fraction.
pub fn parse_git_progress(raw: &str) -> Option<ProgressTick> {
    let line = raw.trim();
    let line = line.strip_prefix("remote:").map_or(line, str::trim);

    if let Some(rest) = line.strip_prefix("Enumerating objects:") {
        let count = rest.trim().trim_end_matches(", done.").trim();
        let detail = if count.is_empty() { String::new() } else { format!("{count} objects") };
        return Some(ProgressTick { phase: "Enumerating objects".to_owned(), detail, fraction: 0.06 });
    }

    let stages: &[(&str, &str, f32, f32)] = &[
        ("Counting objects:", "Counting objects", 0.06, 0.16),
        ("Compressing objects:", "Compressing objects", 0.16, 0.26),
        ("Receiving objects:", "Receiving objects", 0.26, 0.82),
        ("Resolving deltas:", "Resolving deltas", 0.82, 0.94),
        ("Updating files:", "Checking out files", 0.94, 1.00),
        ("Checking out files:", "Checking out files", 0.94, 1.00),
    ];

    for &(prefix, label, start, end) in stages {
        let Some(rest) = line.strip_prefix(prefix) else { continue };
        let pct_pos = rest.find('%')?;
        let pct_num: f32 = rest[..pct_pos].trim().parse().ok()?;
        let pct = (pct_num / 100.0).clamp(0.0, 1.0);
        let after_pct = rest[pct_pos + 1..].trim().trim_end_matches(", done.").trim();
        let detail = format_progress_detail(after_pct);
        return Some(ProgressTick { phase: label.to_owned(), detail, fraction: start + (end - start) * pct });
    }
    None
}

fn format_progress_detail(after_pct: &str) -> String {
    if after_pct.is_empty() {
        return String::new();
    }
    // Prefer transfer size & speed (e.g. "(256/412), 1.42 MiB | 3.20 MiB/s" -> "1.42 MiB · 3.20 MiB/s").
    if let Some(comma) = after_pct.find(',') {
        let tail = after_pct[comma + 1..].trim();
        if !tail.is_empty() {
            return tail.replace(" | ", " · ").replace('|', " · ");
        }
    }
    // Otherwise show clean object count without outer parens ("(185/412)" -> "185/412").
    after_pct.trim_start_matches('(').trim_end_matches(')').trim().to_owned()
}

pub fn parse_gh_repo_list(json: &str) -> Result<Vec<RepoEntry>, String> {
    let rows: Vec<GhRepoRow> = serde_json::from_str(json).map_err(|e| format!("Couldn't read gh's answer: {e}"))?;
    Ok(rows
        .into_iter()
        .filter(|r| !r.name_with_owner.trim().is_empty())
        .map(|r| RepoEntry {
            name_with_owner: r.name_with_owner,
            description: r.description.unwrap_or_default().trim().to_owned(),
            is_private: r.is_private,
            url: r.url,
        })
        .collect())
}

/// Matching selectable rows for the current query.
pub fn matching_choices(state: &CloneState) -> Vec<CloneChoice> {
    let query = state.query.text.trim();
    let needle = query.to_lowercase();
    let mut out = Vec::new();
    let direct = parse_target(query);

    let mut matched_repos: Vec<RepoEntry> = match &state.repos {
        RepoListState::Ready(repos) => repos
            .iter()
            .filter(|r| {
                needle.is_empty()
                    || r.name_with_owner.to_lowercase().contains(&needle)
                    || r.description.to_lowercase().contains(&needle)
            })
            .cloned()
            .collect(),
        _ => Vec::new(),
    };

    if let Some(target) = direct {
        let exact = target
            .github_slug
            .as_deref()
            .is_some_and(|slug| matched_repos.iter().any(|r| r.name_with_owner.eq_ignore_ascii_case(slug)));
        if exact {
            if let Some(pos) = matched_repos
                .iter()
                .position(|r| target.github_slug.as_deref().is_some_and(|s| r.name_with_owner.eq_ignore_ascii_case(s)))
            {
                let top = matched_repos.remove(pos);
                matched_repos.insert(0, top);
            }
        } else {
            out.push(CloneChoice::Direct(target));
        }
    }

    out.extend(matched_repos.into_iter().map(CloneChoice::Repo));
    out
}

/// The target that pressing Enter or "Clone" will clone right now.
pub fn active_target(state: &CloneState) -> Option<CloneTarget> {
    let choices = matching_choices(state);
    if let Some(choice) = choices.get(state.sel.min(choices.len().saturating_sub(1))) {
        return choice.target();
    }
    parse_target(&state.query.text)
}

fn fetch_repos() -> RepoListState {
    let Some(gh) = gh_binary() else {
        return RepoListState::Unavailable(
            "Install GitHub CLI (gh) to see your repositories, or paste a repository’s URL above.".to_owned(),
        );
    };
    let dir =
        home_dir().filter(|p| p.is_dir()).or_else(|| std::env::current_dir().ok()).unwrap_or_else(std::env::temp_dir);
    let args = ["repo", "list", "--limit", "100", "--json", "nameWithOwner,description,isPrivate,url"];
    let (code, stdout, stderr) = match run_gh(&gh, &args, &dir.to_string_lossy()) {
        Ok(res) => res,
        Err(e) => return RepoListState::Unavailable(format!("Couldn't reach GitHub: {e}")),
    };
    if code != Some(0) {
        let lower = stderr.to_lowercase();
        let why = if lower.contains("not logged") || lower.contains("gh auth login") || lower.contains("authentication")
        {
            "Sign in with `gh auth login` to see your repositories, or paste a public one’s URL above.".to_owned()
        } else {
            known(code, &stderr)
                .or_else(|| first_error_line(&stderr))
                .unwrap_or_else(|| "Couldn't load your GitHub repositories.".to_owned())
        };
        return RepoListState::Unavailable(why);
    }
    match parse_gh_repo_list(&stdout) {
        Ok(repos) => RepoListState::Ready(repos),
        Err(why) => RepoListState::Unavailable(why),
    }
}

/// How many characters of a failed clone's reason are shown.
const ROOM: usize = 400;

/// `why` with its middle left out when it's too long. Git says what went wrong at the end, after
/// the folder.
fn shortened(why: &str) -> String {
    const START: usize = 100;
    let long = why.chars().count();
    if long <= ROOM {
        return why.to_owned();
    }
    let end = why.chars().skip(long - (ROOM - START - 1));
    why.chars().take(START).chain(std::iter::once('…')).chain(end).collect()
}

/// Why the server turned a clone down, in its own words: Git itself only gives a number. A page to
/// visit goes along if there's room, since an address that's cut leads nowhere.
fn refused(stderr: &str) -> Option<String> {
    let mut lines = stderr.lines().map(str::trim);
    lines.find(|l| l.starts_with("fatal: unable to access ") && l.contains("The requested URL returned error"))?;
    let stderr = crate::git_actions::no_sign_in(stderr);
    let mut said = stderr
        .lines()
        .filter_map(|line| Some(line.trim().strip_prefix("remote:")?.trim().trim_start_matches("ERROR:").trim()))
        .filter(|line| line.contains(char::is_alphanumeric) && parse_git_progress(line).is_none());
    let why = said.next()?;
    let page = said.find(|line| line.contains("://")).filter(|_| !why.contains("://"));
    let whole = page.map(|page| format!("{why} {page}")).filter(|whole| whole.chars().count() <= ROOM);
    Some(whole.unwrap_or_else(|| why.chars().take(ROOM).collect()))
}

fn first_error_line(stderr: &str) -> Option<String> {
    if let Some(why) = crate::git_actions::no_room(stderr) {
        return Some(why.to_owned());
    }
    if stderr.contains("Host key verification failed") && crate::git_actions::posing(stderr).is_none() {
        return Some(
            "SSH doesn’t know this server yet. Connect to it once in Terminal to accept its key, then try again."
                .into(),
        );
    }
    if let Some(why) = refused(stderr) {
        return Some(why);
    }
    // Git adds these after the server has said why.
    let after = [
        "fatal: Could not read from remote repository.",
        "Please make sure you have the correct access rights",
        "and the repository exists.",
    ];
    let said = |all: bool| {
        let lines = stderr
            .lines()
            .map(|line| line.trim().trim_start_matches("remote:").trim().trim_start_matches("ERROR:").trim())
            .filter(|line| !line.is_empty() && !line.starts_with("Cloning into") && parse_git_progress(line).is_none())
            .filter(|line| all || !after.contains(line) && line.contains(char::is_alphanumeric));
        lines.collect::<Vec<_>>().join("\n")
    };
    let said = Some(said(false)).filter(|said| !said.is_empty()).unwrap_or_else(|| said(true));
    (!said.is_empty()).then(|| shortened(&crate::git_actions::first_error_in(&said, usize::MAX)))
}

enum StreamStatus {
    Exited(Option<i32>),
    Cancelled,
    TimedOut,
}

fn run_command_streaming<F>(
    bin: &Path,
    args: &[&str],
    dir: &Path,
    extra_env: &[(&str, &str)],
    silence: Duration,
    cancel: &Arc<AtomicBool>,
    mut on_progress: F,
) -> std::io::Result<(StreamStatus, String)>
where
    F: FnMut(ProgressTick) + Send + 'static,
{
    let mut cmd = crate::desktop::command(bin);
    crate::agent::tool_env(&mut cmd);
    cmd.args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for &(k, v) in extra_env {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    crate::git_process::ask_elsewhere(&mut cmd);
    // With all it starts: gh leaves the work to a Git of its own.
    let mut child = crate::agent::conn::ProbeChild::spawn(&mut cmd)?;
    let stderr_pipe = child.0.stderr.take();
    let heard = Arc::new(AtomicU64::new(0));
    let (since, hears) = (Instant::now(), heard.clone());
    let said = Arc::new(Mutex::new(String::new()));
    let all = said.clone();
    let reader = std::thread::spawn(move || {
        let Some(mut pipe) = stderr_pipe else { return };
        let mut buf = [0u8; 512];
        let mut pending = String::new();
        let mut max_frac = 0.0f32;
        let mut emit = |segment: &str| {
            if let Some(mut tick) = parse_git_progress(segment) {
                tick.fraction = tick.fraction.max(max_frac);
                max_frac = tick.fraction;
                on_progress(tick);
            } else if !segment.trim().is_empty() {
                let mut all = all.lock().unwrap_or_else(|e| e.into_inner());
                all.push_str(segment);
                all.push('\n');
            }
        };
        while let Ok(n) = pipe.read(&mut buf) {
            if n == 0 {
                break;
            }
            hears.store(since.elapsed().as_millis() as u64, Ordering::Relaxed);
            pending.push_str(&String::from_utf8_lossy(&buf[..n]));
            while let Some(pos) = pending.find(['\r', '\n']) {
                let seg = pending[..pos].to_owned();
                pending.drain(..=pos);
                emit(&seg);
            }
        }
        if !pending.is_empty() {
            emit(&pending);
        }
    });

    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            break StreamStatus::Cancelled;
        }
        if let Some(st) = child.0.try_wait()? {
            break StreamStatus::Exited(st.code());
        }
        if since.elapsed() > Duration::from_millis(heard.load(Ordering::Relaxed)) + silence {
            break StreamStatus::TimedOut;
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    drop(child);
    // Something a hook left running can hold on to where Git spoke. What Git said is there by then.
    let ended = Instant::now();
    while !reader.is_finished() && ended.elapsed() < crate::git_process::LAST_WORDS {
        std::thread::sleep(Duration::from_millis(10));
    }
    let stderr = std::mem::take(&mut *said.lock().unwrap_or_else(|e| e.into_inner()));
    Ok((status, stderr))
}

/// Where `dest` is filled until it's whole, so a folder with its name never holds half a project.
/// One canceled a moment ago may still be clearing its own away, so each has its own.
fn partial_of(dest: &Path) -> Option<PathBuf> {
    Some(dest.with_file_name(format!(
        ".{}-{}{PARTIAL}",
        dest.file_name()?.to_string_lossy(),
        uuid::Uuid::now_v7().simple()
    )))
}

const PARTIAL: &str = ".molly-clone";

/// Removes what Molly was closed in the middle of cloning.
pub(crate) fn sweep(parent: &Path) {
    for entry in std::fs::read_dir(parent).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if name.to_str().is_some_and(|n| n.starts_with('.') && n.ends_with(PARTIAL)) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Clones beside `dest` and moves it there once it's whole.
pub(crate) fn run_clone_into<F>(
    target: &CloneTarget,
    parent: &Path,
    dest: &Path,
    cancel: &Arc<AtomicBool>,
    on_progress: F,
) -> CloneOutcome
where
    F: Fn(ProgressTick) + Send + Sync + 'static,
{
    let Some(partial) = partial_of(dest) else {
        return CloneOutcome::Failed("The repository has no name for its folder.".to_owned());
    };
    let outcome = match clone_to(target, parent, &partial, cancel, on_progress) {
        CloneOutcome::Done(_) if dest.exists() => {
            CloneOutcome::Failed(format!("A folder already exists at {}.", display_path(dest)))
        }
        CloneOutcome::Done(_) => match put_in_place(&partial, dest) {
            Ok(()) => CloneOutcome::Done(dest.to_path_buf()),
            Err(e) => CloneOutcome::Failed(format!("Couldn't create {}: {e}", display_path(dest))),
        },
        outcome => outcome,
    };
    let _ = std::fs::remove_dir_all(&partial);
    outcome
}

/// On Windows a virus scanner can hold new files for a moment.
fn put_in_place(partial: &Path, dest: &Path) -> std::io::Result<()> {
    let mut tries = if cfg!(windows) { 20 } else { 0 };
    loop {
        match std::fs::rename(partial, dest) {
            Err(_) if tries > 0 => tries -= 1,
            done => return done,
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Runs the clone with streaming `--progress` callbacks and cooperative cancellation.
fn clone_to<F>(
    target: &CloneTarget,
    parent: &Path,
    dest: &Path,
    cancel: &Arc<AtomicBool>,
    on_progress: F,
) -> CloneOutcome
where
    F: Fn(ProgressTick) + Send + Sync + 'static,
{
    if let Err(e) = std::fs::create_dir_all(parent) {
        return CloneOutcome::Failed(format!("Couldn't create {}: {e}", display_path(parent)));
    }
    let dest_str = dest.to_string_lossy().into_owned();
    let on_progress = Arc::new(on_progress);

    if let Some(slug) = &target.github_slug
        && let Some(gh) = gh_binary()
    {
        let cb = on_progress.clone();
        match run_command_streaming(
            &gh,
            &["repo", "clone", slug, &dest_str, "--", "--progress"],
            parent,
            &[("GH_PROMPT_DISABLED", "1"), ("GH_NO_UPDATE_NOTIFIER", "1"), ("GIT_TERMINAL_PROMPT", "0")],
            SILENCE,
            cancel,
            move |tick| cb(tick),
        ) {
            Ok((StreamStatus::Exited(Some(0)), _)) => return CloneOutcome::Done(dest.to_path_buf()),
            Ok((StreamStatus::Cancelled, _)) => return CloneOutcome::Cancelled,
            Ok((StreamStatus::TimedOut, _)) => {
                return CloneOutcome::Failed("Cloning took too long and timed out.".to_owned());
            }
            Ok((StreamStatus::Exited(code), stderr)) => {
                let lower = stderr.to_lowercase();
                let auth_err = lower.contains("not logged") || lower.contains("gh auth login");
                if !auth_err {
                    return CloneOutcome::Failed(
                        known(code, &stderr)
                            .or_else(|| first_error_line(&stderr))
                            .unwrap_or_else(|| "GitHub couldn't clone that repository.".to_owned()),
                    );
                }
                let _ = std::fs::remove_dir_all(dest);
            }
            Err(e) => return CloneOutcome::Failed(format!("Couldn't run gh: {e}")),
        }
    }

    let Some(git) = crate::agent::find_tool("git") else {
        return CloneOutcome::Failed("Git isn't installed or isn't on PATH.".to_owned());
    };
    let cb = on_progress.clone();
    match run_command_streaming(
        &git,
        &["clone", "--progress", "--", &target.git_url, &dest_str],
        parent,
        &[("GIT_TERMINAL_PROMPT", "0")],
        SILENCE,
        cancel,
        move |tick| cb(tick),
    ) {
        Ok((StreamStatus::Exited(Some(0)), _)) => CloneOutcome::Done(dest.to_path_buf()),
        Ok((StreamStatus::Cancelled, _)) => CloneOutcome::Cancelled,
        Ok((StreamStatus::TimedOut, _)) => CloneOutcome::Failed("Cloning took too long and timed out.".to_owned()),
        Ok((StreamStatus::Exited(_), stderr)) => CloneOutcome::Failed(
            first_error_line(&stderr).unwrap_or_else(|| "Git couldn't clone that repository.".to_owned()),
        ),
        Err(e) => CloneOutcome::Failed(format!("Couldn't run git: {e}")),
    }
}

fn finish_clone(s: &mut Molly, id: u64, folder_name: String, outcome: CloneOutcome) {
    let still_active = s.clone_repo.cloning.as_ref().is_some_and(|c| c.id == id);
    if still_active {
        s.clone_repo.cloning = None;
    }
    match outcome {
        CloneOutcome::Done(path) => {
            s.clone_repo.query.clear();
            s.clone_repo.sel = 0;
            s.clone_repo.error = None;
            s.clone_repo.existing_path = None;
            // Closing the window meant carrying on with something else, so then it's news.
            let watched = s.overlay == Some(Overlay::CloneRepo);
            if watched {
                s.overlay = None;
            }
            s.open_project_folder(&path);
            let cloned = format!("Cloned {folder_name}");
            if watched {
                s.say(cloned);
            } else {
                s.notify_activity(cloned);
            }
        }
        CloneOutcome::Cancelled => {}
        CloneOutcome::Failed(why) => {
            if s.overlay == Some(Overlay::CloneRepo) {
                s.clone_repo.error = Some(why);
            } else {
                s.notify(format!("Couldn't clone {folder_name}: {why}"));
            }
        }
    }
}

impl Molly {
    /// Opens the Clone from GitHub palette and fetches the user's repos via `gh` when needed.
    pub fn open_clone_github(&mut self) {
        self.overlay = Some(Overlay::CloneRepo);
        self.clone_repo.error = None;
        self.clone_repo.existing_path = None;
        self.clone_repo.sel = 0;
        if self.clone_repo.cloning.is_none() {
            self.pending_focus = Some("clone-repo-input");
        }
        if matches!(self.clone_repo.repos, RepoListState::Idle | RepoListState::Unavailable(_)) {
            self.refresh_github_repos();
        }
    }

    /// Re-fetches the signed-in user's GitHub repositories in the background.
    /// Keeps existing rows visible while refreshing so the list never flashes.
    pub fn refresh_github_repos(&mut self) {
        self.clone_repo.list_request += 1;
        let req = self.clone_repo.list_request;
        self.clone_repo.refreshing = true;
        if !matches!(self.clone_repo.repos, RepoListState::Ready(_)) {
            self.clone_repo.repos = RepoListState::Loading;
        }
        self.spawn_job(move || {
            let state = fetch_repos();
            Box::new(move |s: &mut Molly| {
                if s.clone_repo.list_request != req {
                    return;
                }
                s.clone_repo.refreshing = false;
                s.clone_repo.repos = state;
                let n = matching_choices(&s.clone_repo).len();
                if n == 0 {
                    s.clone_repo.sel = 0;
                } else {
                    s.clone_repo.sel = s.clone_repo.sel.min(n - 1);
                }
            })
        });
    }

    pub fn set_clone_dir(&mut self, path: &Path) {
        self.settings.clone_dir = path.to_string_lossy().into_owned();
        self.clone_repo.error = None;
        self.clone_repo.existing_path = None;
    }

    /// Cancels an active clone, stopping the child process and cleaning up the partial folder.
    pub fn cancel_clone_github(&mut self) {
        if let Some(active) = self.clone_repo.cloning.take() {
            active.cancel.store(true, Ordering::Relaxed);
            self.clone_repo.error = None;
            self.pending_focus = Some("clone-repo-input");
        }
    }

    /// Starts cloning the currently selected repo or typed URL/slug.
    pub fn submit_clone_github(&mut self) {
        if self.clone_repo.cloning.is_some() {
            return;
        }
        let Some(target) = active_target(&self.clone_repo) else {
            self.clone_repo.error = Some("Pick a repository or enter owner/repo or a GitHub URL.".to_owned());
            self.clone_repo.existing_path = None;
            return;
        };
        self.start_clone_target(target);
    }

    pub fn start_clone_target(&mut self, target: CloneTarget) {
        if self.clone_repo.cloning.is_some() {
            return;
        }
        let parent = effective_clone_dir(&self.settings.clone_dir);
        let dest = parent.join(&target.folder_name);
        if dest.exists() {
            self.clone_repo.error = Some(format!("A folder already exists at {}.", display_path(&dest)));
            self.clone_repo.existing_path = dest.is_dir().then_some(dest);
            return;
        }
        self.clone_repo.error = None;
        self.clone_repo.existing_path = None;
        self.clone_repo.clone_request += 1;
        let id = self.clone_repo.clone_request;
        let cancel = Arc::new(AtomicBool::new(false));
        self.clone_repo.cloning = Some(CloneProgress {
            id,
            label: target.label.clone(),
            dest: dest.clone(),
            phase: "Connecting to GitHub".to_owned(),
            detail: String::new(),
            fraction: None,
            cancel: cancel.clone(),
        });

        let folder_name = target.folder_name.clone();
        if cfg!(test) || rune::is_headless() {
            self.spawn_job(move || {
                let outcome = run_clone_into(&target, &parent, &dest, &cancel, |_| {});
                Box::new(move |s: &mut Molly| finish_clone(s, id, folder_name, outcome))
            });
            return;
        }

        let (tx, waker) = self.jobs.sender();
        let started = std::thread::Builder::new()
            .name("molly-clone".into())
            .spawn(move || {
                let (ptx, pwaker) = (tx.clone(), waker.clone());
                let outcome = run_clone_into(&target, &parent, &dest, &cancel, move |tick| {
                    let _ = crate::jobs::deliver(
                        &ptx,
                        &pwaker,
                        Box::new(move |s: &mut Molly| {
                            if let Some(active) = s.clone_repo.cloning.as_mut().filter(|c| c.id == id) {
                                active.phase = tick.phase;
                                active.detail = tick.detail;
                                active.fraction = Some(tick.fraction);
                            }
                        }),
                    );
                });
                let _ = crate::jobs::deliver(
                    &tx,
                    &waker,
                    Box::new(move |s: &mut Molly| finish_clone(s, id, folder_name, outcome)),
                );
            })
            .is_ok();
        if !started {
            self.clone_repo.cloning = None;
            self.notify("Molly couldn't start cloning that repository.");
        }
    }

    pub fn open_existing_clone_folder(&mut self) {
        let Some(path) = self.clone_repo.existing_path.take() else { return };
        self.clone_repo.error = None;
        self.overlay = None;
        self.open_project_folder(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_shorthand_and_urls() {
        let slug = parse_target("ChloeVPin/Wat").unwrap();
        assert_eq!(slug.label, "ChloeVPin/Wat");
        assert_eq!(slug.github_slug.as_deref(), Some("ChloeVPin/Wat"));
        assert_eq!(slug.git_url, "https://github.com/ChloeVPin/Wat.git");
        assert_eq!(slug.folder_name, "Wat");

        let https = parse_target("https://github.com/anomalyco/rune/tree/main").unwrap();
        assert_eq!(https.github_slug.as_deref(), Some("anomalyco/rune"));
        assert_eq!(https.folder_name, "rune");

        let ssh = parse_target("git@github.com:trymolly-ai/Molly.git").unwrap();
        assert_eq!(ssh.github_slug.as_deref(), Some("trymolly-ai/Molly"));
        assert_eq!(ssh.folder_name, "Molly");

        let bare_host = parse_target("github.com/owner/repo.git").unwrap();
        assert_eq!(bare_host.github_slug.as_deref(), Some("owner/repo"));
        assert_eq!(bare_host.folder_name, "repo");

        let generic = parse_target("https://gitlab.com/group/my-app.git").unwrap();
        assert_eq!(generic.github_slug, None);
        assert_eq!(generic.folder_name, "my-app");
    }

    #[test]
    fn parses_git_clone_progress_stages_monotonically() {
        let s1 = parse_git_progress("remote: Enumerating objects: 412, done.").unwrap();
        assert_eq!(s1.phase, "Enumerating objects");
        assert_eq!(s1.detail, "412 objects");

        let s2 = parse_git_progress("remote: Counting objects:  50% (206/412)").unwrap();
        assert_eq!(s2.phase, "Counting objects");
        assert_eq!(s2.detail, "206/412");
        assert!(s2.fraction > s1.fraction);

        let s3 = parse_git_progress("Receiving objects:  62% (256/412), 1.42 MiB | 3.20 MiB/s").unwrap();
        assert_eq!(s3.phase, "Receiving objects");
        assert_eq!(s3.detail, "1.42 MiB · 3.20 MiB/s");
        assert!(s3.fraction > s2.fraction);

        let s4 = parse_git_progress("Resolving deltas:  90% (180/200)").unwrap();
        assert_eq!(s4.phase, "Resolving deltas");
        assert_eq!(s4.detail, "180/200");
        assert!(s4.fraction > s3.fraction);

        let s5 = parse_git_progress("Updating files: 100% (95/95), done.").unwrap();
        assert_eq!(s5.phase, "Checking out files");
        assert_eq!(s5.detail, "95/95");
        assert!((s5.fraction - 1.0).abs() < 0.001);
    }

    #[test]
    fn a_pasted_password_is_used_but_never_shown() {
        for pasted in [
            "https://me:TOKEN123@example.com/team/kiln.git",
            "https://me:TOK/EN123@example.com/team/kiln.git",
            "https://me:TOK?EN#123@example.com/team/kiln.git",
            "https://TOKEN123@example.com/team/kiln.git?private_token=TOKEN123",
        ] {
            let target = parse_target(pasted).unwrap();
            assert_eq!(target.git_url, pasted, "Git gets the whole address");
            assert_eq!(
                (target.label.as_str(), target.folder_name.as_str()),
                ("https://example.com/team/kiln.git", "kiln")
            );
        }
        // Hiding too much is fine for what's shown, but not for the folder.
        for (pasted, folder) in [
            ("https://me:TOKEN123@example.com/team/kiln@2.git", "kiln@2"),
            ("https://me:TOK/EN123@example.com/team/forge@2.git", "forge@2"),
            ("https://me:TOK?EN123@example.com/team/kiln@2.git?token=TOKEN123", "kiln@2"),
            ("https://me:T@K#EN123@example.com/team/kiln", "kiln"),
            ("https://me@example.com/team/kiln@2", "kiln@2"),
            ("https://example.com/team/kiln?who=me@example.com/other", "kiln"),
            ("https://me:TOKEN123@example.com/team/kiln?who=me@example.com/other", "kiln"),
        ] {
            let target = parse_target(pasted).unwrap();
            assert_eq!((target.folder_name.as_str(), target.git_url.as_str()), (folder, pasted));
            assert!(!target.label.contains("TOK") && !target.label.contains("EN123"), "{}", target.label);
        }
        for plain in ["https://example.com:8443/team/kiln", "git@example.com:team/kiln.git", "file:///srv/kiln@2"] {
            assert_eq!(parse_target(plain).unwrap().label, plain);
        }
    }

    #[test]
    fn rejects_unsafe_or_empty_targets() {
        for bad in ["", "   ", "-flag/repo", "owner/..", "owner/.hidden", "not a repo", "just-one-word"] {
            assert!(parse_target(bad).is_none(), "should reject {bad:?}");
        }
    }

    #[test]
    fn parses_gh_repo_list_json_and_filters_choices() {
        let repos = parse_gh_repo_list(
            r#"[{"nameWithOwner":"ChloeVPin/Wat","description":"Hand-drawn panel","isPrivate":false,"url":"https://github.com/ChloeVPin/Wat"},{"nameWithOwner":"ChloeVPin/Secret","description":null,"isPrivate":true,"url":"https://github.com/ChloeVPin/Secret"}]"#,
        )
        .unwrap();
        assert_eq!(repos.len(), 2);
        assert!(repos[1].is_private);
        assert_eq!(repos[1].description, "");

        let mut state = CloneState { repos: RepoListState::Ready(repos), ..Default::default() };
        assert_eq!(matching_choices(&state).len(), 2);

        state.query = TextEdit::new("wat");
        let hits = matching_choices(&state);
        assert_eq!(hits.len(), 1);
        assert!(matches!(&hits[0], CloneChoice::Repo(r) if r.name_with_owner == "ChloeVPin/Wat"));

        state.query = TextEdit::new("anomalyco/rune");
        let direct = matching_choices(&state);
        assert_eq!(direct.len(), 1);
        assert!(matches!(&direct[0], CloneChoice::Direct(t) if t.label == "anomalyco/rune"));
    }

    #[cfg(unix)]
    #[test]
    fn a_clone_ends_with_all_it_started_and_only_after_silence() {
        let run = |script: &str, cancel: bool| {
            let since = Instant::now();
            let (status, _) = run_command_streaming(
                Path::new("/bin/sh"),
                &["-c", script],
                Path::new("/"),
                &[],
                Duration::from_millis(400),
                &Arc::new(AtomicBool::new(cancel)),
                |_| {},
            )
            .unwrap();
            (status, since.elapsed())
        };
        let (status, took) = run("for i in 1 2 3 4 5; do echo still at it >&2; sleep 0.2; done", false);
        assert!(
            matches!(status, StreamStatus::Exited(Some(0))) && took > Duration::from_millis(900),
            "at work, it may take its time"
        );
        // gh leaves the work to a Git that would go on without it.
        for cancel in [true, false] {
            let (status, took) = run("sleep 20 & wait", cancel);
            assert!(
                matches!(status, StreamStatus::Cancelled | StreamStatus::TimedOut) && took < Duration::from_secs(5),
                "{took:?}"
            );
        }
    }

    /// macOS has no `setsid` to leave something running with.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_clone_is_done_when_git_is_whatever_it_left_running() {
        let since = Instant::now();
        let (status, said) = run_command_streaming(
            Path::new("/bin/sh"),
            &["-c", "setsid sleep 15 & sleep 0.3; echo fatal: no >&2; exit 1"],
            Path::new("/"),
            &[],
            SILENCE,
            &Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .unwrap();
        assert!(matches!(status, StreamStatus::Exited(Some(1))) && since.elapsed() < Duration::from_secs(10));
        assert_eq!(said, "fatal: no\n");
    }

    #[test]
    fn why_a_clone_failed_is_said_in_plain_words() {
        let into = "Cloning into '/home/me/.kiln.molly-clone'...\n";
        for (said, words) in [
            (
                "fatal: could not read Username for 'https://git.example.com': terminal prompts disabled",
                "Git isn’t signed in to git.example.com.",
            ),
            (
                "fatal: unable to access 'https://git.example.com/a/b.git/': Could not resolve host: git.example.com",
                "You seem to be offline. Try again once you’re connected.",
            ),
            (
                "remote: Not here\nfatal: repository 'https://git.example.com/a/b.git/' not found",
                "Repository 'https://git.example.com/a/b.git/' not found",
            ),
            (
                "ERROR: Repository not found.\nfatal: Could not read from remote repository.\n\nPlease make sure you have the correct access rights\nand the repository exists.",
                "Repository not found.",
            ),
            (
                "remote: \nremote: ========\nremote: \nremote: ERROR: The project you were looking for could not be found.\nfatal: Could not read from remote repository.",
                "The project you were looking for could not be found.",
            ),
            (
                "Host key verification failed.\nfatal: Could not read from remote repository.",
                "SSH doesn’t know this server yet. Connect to it once in Terminal to accept its key, then try again.",
            ),
            (
                "remote: ERROR: No access to https://me:TOKEN123@example.com/a.git\nfatal: Could not read from remote repository.",
                "No access to https://example.com/a.git",
            ),
            (
                "@       WARNING: REVOKED HOST KEY DETECTED!               @\nHost key verification failed.\nfatal: Could not read from remote repository.",
                "This server’s SSH key is no longer trusted, so someone could be posing as it. Ask whoever runs the server before you connect again.",
            ),
            // As Git says them for a password with a `/` in it, and a token after `?`.
            (
                "fatal: unable to access 'https://me:TOK/EN123@example.com/a.git/': URL rejected: Port number was not a decimal number between 0 and 65535",
                "Unable to access 'https://example.com/a.git/': URL rejected: Port number was not a decimal number between 0 and 65535",
            ),
            (
                "fatal: repository 'https://example.com/a/b?private_token=TOKEN123/' not found",
                "Repository 'https://example.com/a/b' not found",
            ),
            (
                "fatal: unable to access 'https://example.com/a/b?private_token=TOKEN123/': The requested URL returned error: 403",
                "Unable to access 'https://example.com/a/b': The requested URL returned error: 403",
            ),
            ("fatal: Could not read from remote repository.", "Could not read from remote repository."),
        ] {
            assert_eq!(first_error_line(&format!("{into}{said}\n")).as_deref(), Some(words));
        }
        assert_eq!(first_error_line(into), None);
        // Turned down with a 403, after the server's own reason.
        let number =
            "fatal: unable to access 'https://github.com/acme/kiln.git/': The requested URL returned error: 403";
        let sso = "The 'acme' organization has enabled or enforced SAML SSO.";
        let visit = "To access this repository, visit https://github.com/orgs/acme/sso?authorization_request=A1B2 and try your request again.";
        for (said, words) in [
            (format!("remote: {sso}\nremote: {visit}\n"), format!("{sso} {visit}")),
            (format!("remote: {sso}\nremote: Visit https://github.com/{}\n", "a".repeat(500)), sso.to_owned()),
            (
                "remote: Your account is suspended. Please visit https://support.github.com for more information.\nremote: See https://example.com\n".into(),
                "Your account is suspended. Please visit https://support.github.com for more information.".into(),
            ),
            ("remote: Write access to repository not granted.\n".into(), "Write access to repository not granted.".into()),
            ("remote: \nremote: No access to https://me:TOKEN123@example.com/a\n".into(), "No access to https://example.com/a".into()),
            ("remote: No access to https://me:TOK/EN123@example.com/a\n".into(), "No access to https://example.com/a".into()),
            (
                "remote: No access to https://example.com/a?private_token=TOKEN123\n".into(),
                "No access to https://example.com/a".into(),
            ),
            (String::new(), number.trim_start_matches("fatal: u").to_owned()),
        ] {
            let shown = first_error_line(&format!("{into}{said}{number}\n")).unwrap();
            assert_eq!(shown.trim_start_matches('U'), words);
        }
    }

    #[test]
    fn a_long_folder_never_hides_why_a_clone_failed() {
        let failed = |folder: &str| {
            first_error_line(&format!(
                "Cloning into '{folder}'...\nfatal: could not create work tree dir '{folder}': Permission denied\n"
            ))
            .unwrap()
        };
        let folder = format!("/home/me/{}/.kiln.molly-clone", "deep/".repeat(40));
        assert!(folder.len() > 160);
        assert_eq!(failed(&folder), format!("Could not create work tree dir '{folder}': Permission denied"));

        let why = failed(&format!("/home/me/{}", "é/".repeat(500)));
        assert_eq!(why.chars().count(), ROOM);
        assert!(why.starts_with("Could not create work tree dir '/home/me/é/"), "{why}");
        assert!(why.contains('…') && why.ends_with("': Permission denied"), "{why}");
    }

    #[test]
    fn a_clone_cut_off_leaves_nothing_that_looks_like_the_project() {
        let root = std::env::temp_dir().join(format!("molly-clone-half-{}", uuid::Uuid::now_v7()));
        let dest = root.join("kiln");
        let partial = partial_of(&dest).unwrap();
        for folder in [&partial, &root.join(".kiln"), &root.join("mine.molly-clone")] {
            std::fs::create_dir_all(folder.join("inside")).unwrap();
        }
        assert!(!dest.exists());
        sweep(&root);
        let mut left: Vec<_> =
            std::fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, [".kiln", "mine.molly-clone"]);
        let failed = run_clone_into(
            &parse_target("file:///nowhere/at/all.git").unwrap(),
            &root,
            &dest,
            &Arc::new(AtomicBool::new(false)),
            |_| {},
        );
        assert!(matches!(failed, CloneOutcome::Failed(_)));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2, "nothing is left of it");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn clones_a_local_git_repository_and_registers_it_as_a_project() {
        let root = std::env::temp_dir().join(format!("molly-clone-test-{}", uuid::Uuid::now_v7()));
        let origin = root.join("origin.git");
        let dest_root = root.join("clones");
        std::fs::create_dir_all(&origin).unwrap();

        let init =
            std::process::Command::new("git").args(["init", "--bare"]).arg(&origin).output().expect("git init --bare");
        assert!(init.status.success(), "{:?}", init);

        let mut s = crate::tests::hermetic();
        s.settings.clone_dir = dest_root.to_string_lossy().into_owned();
        let url = format!("file://{}", origin.to_string_lossy());
        let target = parse_target(&url).expect("parse file:// url");
        assert_eq!(target.folder_name, "origin");

        s.overlay = Some(Overlay::CloneRepo);
        s.start_clone_target(target);

        let expected = dest_root.join("origin");
        assert!(expected.join(".git").exists(), "cloned repo should exist");
        assert_eq!(std::fs::read_dir(&dest_root).unwrap().count(), 1, "and nothing beside it");
        assert_eq!(s.overlay, None);
        assert_eq!(s.projects.len(), 1);
        assert_eq!(s.projects[0].name, "origin");
        assert_eq!(s.projects[0].path, expected.to_string_lossy());
        assert_eq!(s.active_project, Some(s.projects[0].id));

        // Cloning into the same path again surfaces an error and offers opening the existing folder.
        s.overlay = Some(Overlay::CloneRepo);
        s.start_clone_target(parse_target(&url).unwrap());
        assert!(s.clone_repo.error.as_deref().is_some_and(|e| e.contains("already exists")));
        assert_eq!(s.clone_repo.existing_path.as_deref(), Some(expected.as_path()));

        // Deleting the cloned folder on disk removes the project from the sidebar on refresh.
        std::fs::remove_dir_all(&expected).unwrap();
        s.look_at_projects(crate::project_folders::Drives::here);
        assert!(s.projects.is_empty(), "deleted folder should be removed from sidebar projects");
        assert_eq!(s.active_project, None);
        assert_eq!(s.removed_projects.len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }
}
