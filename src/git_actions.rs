//! The Changes head's Git button: the folder's one next git step (Commit, Push, Create pull
//! request, Open pull request) and the commit popover. Git and gh run on jobs as the user's own
//! setup and sign-in; Molly never force-pushes and never handles credentials.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::streamer::text;
use rune::{El, TextEdit, col, icon, row};
use rune_kit::{Kit, Placement, TextInput, popover, scrim};

use crate::git_process::Cancel;
use crate::state::{Molly, Overlay, Toast};
use crate::{icons, theme};

/// The commit popover's message field.
pub const MESSAGE_KEY: &str = "git-commit-message";
/// The head's Git button, which the popover hangs from.
pub(crate) const BUTTON_KEY: &str = "git-action";
/// What the message stands beside: the files that go in.
const WHICH_KEY: &str = "git-commit-which";
/// How long a commit may take: its hooks can run a project's checks, and Cancel ends it sooner.
pub(crate) const COMMIT_LIMIT: Duration = Duration::from_secs(5 * 60);
/// A push sends as much as there is over whatever connection there is, after the project's own
/// checks.
const PUSH_LIMIT: Duration = Duration::from_secs(15 * 60);

/// Whether the folder's branch has an open pull request, as far as gh can tell.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Pr {
    /// gh is missing or signed out, the repo isn't on GitHub, or the branch has no upstream.
    #[default]
    Unavailable,
    /// gh answered: no open pull request for this branch.
    None,
    Open {
        url: String,
    },
}

/// A file a commit would take.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DirtyFile {
    /// From the repository's root, and the path it had before a move Git knows of.
    pub path: String,
    pub old: Option<String>,
}

/// What `git status --porcelain -z` lists, without the repositories inside this one: a worktree of
/// an agent, or one cloned here. Git would keep only a number for them, or refuse the whole commit.
pub(crate) fn dirty_files(out: &str) -> Vec<DirtyFile> {
    let mut parts = out.split('\0');
    let mut files = Vec::new();
    while let Some(entry) = parts.next() {
        let (Some(what), Some(path)) = (entry.get(..2), entry.get(3..)) else { continue };
        let old = what.contains(['R', 'C']).then(|| parts.next().map(str::to_owned)).flatten();
        if !inner_repository(what, path) {
            files.push(DirtyFile { path: path.to_owned(), old });
        }
    }
    files
}

/// A new folder is listed by its files, so one that's listed itself is a repository.
fn inner_repository(what: &str, path: &str) -> bool {
    what == "??" && path.ends_with('/')
}

/// What the Git button needs to know about a folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GitStatus {
    /// Changed, added or deleted files (untracked included).
    pub dirty: usize,
    /// Those files.
    pub files: Vec<DirtyFile>,
    /// The checked-out branch; empty when HEAD is detached.
    pub branch: String,
    /// The branch's upstream (`origin/feature`).
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// `origin/HEAD`'s branch, when known.
    pub default_branch: Option<String>,
    pub has_origin: bool,
    /// Whether the branch has commits the default branch doesn't.
    pub unique: bool,
    /// A merge, rebase, cherry-pick or revert is under way, or files have conflicts.
    pub in_progress: bool,
    pub pr: Pr,
}

impl GitStatus {
    fn on_default(&self) -> bool {
        match &self.default_branch {
            Some(d) => *d == self.branch,
            None => matches!(self.branch.as_str(), "main" | "master"),
        }
    }

    /// `went` files are committed, or all of them. What comes next is known before Git is read
    /// again, so the button doesn't go back to the step just done.
    fn committed(&mut self, went: Option<&[DirtyFile]>) {
        match went {
            Some(went) => self.files.retain(|f| !went.contains(f)),
            None => self.files.clear(),
        }
        self.dirty = self.files.len();
        self.ahead += 1;
        self.unique = true;
    }

    fn pushed(&mut self) {
        self.ahead = 0;
        if self.upstream.is_none() {
            self.upstream = Some(format!("origin/{}", self.branch));
        }
    }

    /// Whether a push has somewhere to go.
    fn can_push(&self) -> bool {
        !self.branch.is_empty() && (self.upstream.is_some() || self.has_origin)
    }
}

/// The one next step, or nothing to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Commit,
    Push,
    CreatePr,
    OpenPr(String),
}

impl Step {
    fn label(&self) -> &'static str {
        match self {
            Step::Commit => "Commit",
            Step::Push => "Push",
            Step::CreatePr => "Create pull request",
            Step::OpenPr(_) => "Open pull request",
        }
    }
}

/// The step after committing changes, pushing commits and opening a pull request, in that order.
/// Nothing on a detached HEAD or while a merge or rebase is under way: that's the user's to finish.
pub fn next_step(st: &GitStatus) -> Option<Step> {
    if st.branch.is_empty() || st.in_progress {
        return None;
    }
    if st.dirty > 0 {
        return Some(Step::Commit);
    }
    match &st.upstream {
        Some(_) if st.ahead > 0 => return Some(Step::Push),
        None if st.has_origin && !st.on_default() => return Some(Step::Push),
        None => return None,
        Some(_) => {}
    }
    if st.on_default() {
        return None;
    }
    match &st.pr {
        Pr::Open { url } => Some(Step::OpenPr(url.clone())),
        Pr::None if st.unique => Some(Step::CreatePr),
        _ => None,
    }
}

/// Work in flight, named on the button in place of its step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Busy {
    Committing,
    Pushing,
    Creating,
}

impl Busy {
    fn label(self) -> &'static str {
        match self {
            Busy::Committing => "Committing",
            Busy::Pushing => "Pushing",
            Busy::Creating => "Creating",
        }
    }

    /// The step it stands in for, so the button keeps its width.
    fn rest(self) -> &'static str {
        match self {
            Busy::Committing => "Commit",
            Busy::Pushing => "Push",
            Busy::Creating => "Create pull request",
        }
    }
}

#[derive(Default)]
pub struct GitActions {
    /// The last read and the folder it is for.
    pub status: Option<(String, GitStatus)>,
    non_worktree: Option<String>,
    /// The folder last read, or being read. An answer that changed files wants its own.
    pub(crate) asked: Option<String>,
    req: u64,
    /// The newest read that came back (landed or dropped).
    landed: u64,
    pub busy: Option<Busy>,
    /// What the last step did, in a word, for the button to say.
    done: &'static str,
    /// The step that didn't work in this folder, and why, said under the button that was pressed.
    failed: Option<(String, String)>,
    /// What was just committed, by its folder and branch: shown where the changes were until there
    /// are new ones or the panel closes.
    pub committed: Option<((String, String), String)>,
    /// Stops the commit under way.
    cancel: Cancel,
    pub(crate) drafts: std::collections::HashMap<(String, String), TextEdit>,
    /// The folder and branch a commit message is being written for, in the head of Changes.
    writing: Option<(String, String)>,
    /// Files unticked for the commit being written: they stay as they are.
    left_out: std::collections::HashSet<String>,
    /// What they were unticked for.
    commit_for: Option<(String, String)>,
    /// Commit was pressed with no message: the field says so.
    pub needs_message: bool,
    /// The message being written by the agent, by number: an answer to an earlier one is dropped.
    pub asking: Option<u64>,
    pub asks: u64,
    /// What the agent would answer: tests never start a real one.
    #[cfg(test)]
    pub test_answer: Option<Result<String, String>>,
}

/// A read-only git call. It never takes the user's index lock, so their own `git add` or
/// commit at the same moment never fails on it.
pub(crate) fn git(dir: &str, args: &[&str]) -> Option<String> {
    let out =
        crate::git_process::run(crate::agent::git_command().args(args).current_dir(dir).env("GIT_OPTIONAL_LOCKS", "0"))
            .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

/// Whether a merge, rebase, cherry-pick or revert is under way, or files have conflicts.
pub(crate) fn in_progress(dir: &str) -> bool {
    let markers = ["MERGE_HEAD", "rebase-merge", "rebase-apply", "CHERRY_PICK_HEAD", "REVERT_HEAD"];
    let args: Vec<&str> = std::iter::once("rev-parse").chain(markers.iter().flat_map(|m| ["--git-path", *m])).collect();
    let underway = git(dir, &args).is_some_and(|out| out.lines().any(|p| Path::new(dir).join(p.trim()).exists()));
    underway
        || git(dir, &["-c", "diff.autoRefreshIndex=false", "diff", "--name-only", "--diff-filter=U"])
            .is_some_and(|o| !o.trim().is_empty())
}

/// Runs a git command that changes something; a failure is git's own first error line.
pub(crate) fn run(dir: &str, args: &[&str]) -> Result<String, String> {
    run_for(dir, args, crate::git_process::TIMEOUT)
}

fn run_for(dir: &str, args: &[&str], limit: Duration) -> Result<String, String> {
    run_until(dir, args, None, limit)
}

/// The same for sending a whole project.
pub(crate) fn run_long(dir: &str, args: &[&str]) -> Result<String, String> {
    run_for(dir, args, PUSH_LIMIT)
}

pub(crate) fn run_until(dir: &str, args: &[&str], cancel: Option<&Cancel>, limit: Duration) -> Result<String, String> {
    let out = crate::git_process::run_until(
        crate::agent::git_command().args(args).current_dir(dir),
        None,
        cancel,
        Instant::now() + limit,
    )?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let err = if err.trim().is_empty() { String::from_utf8_lossy(&out.stdout) } else { err };
    Err(first_error(&err))
}

/// The line worth showing from git's complaint.
/// Git that reads files into the index. With `again`, it's asked again when they change meanwhile.
fn run_indexing(dir: &str, args: &[&str], input: Option<&[u8]>, again: bool, cancel: &Cancel) -> Result<(), String> {
    let deadline = Instant::now() + COMMIT_LIMIT;
    for _ in 0..if again { crate::git_process::TRIES } else { 1 } {
        let began = std::time::SystemTime::now();
        let out = crate::git_process::run_until(
            crate::agent::git_command().args(args).current_dir(dir),
            input,
            Some(cancel),
            deadline,
        )?;
        if out.status.success() {
            return Ok(());
        }
        if !crate::git_process::crashed(out.status) {
            let err = if out.stderr.trim_ascii().is_empty() { &out.stdout } else { &out.stderr };
            let why = first_error(&String::from_utf8_lossy(err));
            if why == CHANGING {
                continue;
            }
            return Err(why);
        }
        crate::git_process::unlock(Path::new(dir), began);
    }
    Err(CHANGING.to_owned())
}

/// Stages with `args`, noting the index before and after in `was`. Git can fail or be stopped after
/// it has staged some, so that's noted too.
fn stage(
    dir: &str,
    args: &[&str],
    input: Option<&[u8]>,
    cancel: &Cancel,
    was: &mut Option<Staged>,
) -> Result<(), String> {
    *was = Staged::note(dir);
    let done = run_indexing(dir, args, input, true, cancel);
    if let Some(was) = was {
        was.now = was.tree();
    }
    done
}

/// Something, such as an agent, writes the files that Git reads.
const CHANGING: &str = "Files are being changed right now. Try again in a moment.";

/// Git's words when the disk is full. While it checks files out it only says what it couldn't write.
pub(crate) fn no_room(err: &str) -> Option<&'static str> {
    if ["No space left on device", "There is not enough space on the disk"].iter().any(|said| err.contains(said)) {
        return Some("This computer’s disk is full. Make some room, then try again.");
    }
    (err.contains("error: unable to write file ") && !err.contains("Permission denied"))
        .then_some("Git couldn’t write every file. The disk may be full. Make some room, then try again.")
}

/// `words` without who signs in, and with what, in any address. Git leaves a password out of its own
/// lines, but not one with a `/` in it, nor a token after `?` or `#`. It also gives the project's
/// checks the whole address, and they can say it.
pub(crate) fn no_sign_in(words: &str) -> String {
    let (mut out, mut rest) = (String::new(), words);
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + "://".len());
        out.push_str(before);
        // Git puts an address in quotes, and then a password can have a space in it.
        let name = before[..at].trim_end_matches(|c: char| c.is_ascii_alphanumeric() || "+-.".contains(c));
        let quoted = name.chars().next_back().filter(|c| "'\"".contains(*c)).and_then(|quote| closed(after, quote));
        let end = quoted.or_else(|| after.find(char::is_whitespace)).unwrap_or(after.len());
        let address = &after[..end];
        let shown = &address[sign_in_end(address)..];
        // A page the server asks people to visit needs what follows its `?` or `#`.
        let mut said = before.split_whitespace().rev().skip(1).filter(|word| *word != "remote:");
        let to_visit = said.next().is_some_and(|word| word.trim_end_matches(':').eq_ignore_ascii_case("visit"));
        // One in a later address of the same word is seen to when its turn comes.
        let asks = shown.find(['?', '#']).filter(|asks| !to_visit && !shown[..*asks].contains("://"));
        rest = match asks {
            Some(asks) => {
                out.push_str(&shown[..asks]);
                // The quote and colon that Git puts after an address stay.
                let bare = shown.trim_end_matches(['\'', '"', ')', ':', ',', '.', ';']).len().max(asks);
                &after[end - (shown.len() - bare)..]
            }
            None => &after[end - shown.len()..],
        };
    }
    out + rest
}

/// Where the `quote` around the address that `after` starts with closes, on the same line.
fn closed(after: &str, quote: char) -> Option<usize> {
    let line = after.lines().next()?;
    let closes = |at: &usize| line[at + 1..].chars().next().is_none_or(|c| c.is_whitespace() || ":;,.)".contains(c));
    let mut ends = line.match_indices(quote).map(|(at, _)| at).filter(closes);
    let end = ends.next()?;
    // A password can have the quote in it too.
    Some(if has_password(&line[..end]) { ends.next_back().unwrap_or(end) } else { end })
}

/// Where the sign-in at the start of `address`, which is what follows `://`, ends.
fn sign_in_end(address: &str) -> usize {
    // A password can have a `/` or `@` in it.
    let within = if has_password(address) { address } else { address.split('/').next().unwrap_or_default() };
    within.rfind('@').map_or(0, |at| at + 1)
}

/// Whether what stands behind the first colon of `address` is a password, not a port.
fn has_password(address: &str) -> bool {
    let first = address.split('/').next().unwrap_or_default();
    let port = |said: &str| said.bytes().all(|b| b.is_ascii_digit()) && said.parse::<u16>().is_ok();
    // An IPv6 address has colons of its own.
    let host = first.rsplit('@').next().unwrap_or_default();
    let ipv6 = host.strip_prefix('[').and_then(|host| host.split_once(']')).is_some_and(|(ip, after)| {
        ip.contains(':')
            && ip.chars().all(|c| c.is_ascii_hexdigit() || ":.".contains(c))
            && (after.is_empty() || after.strip_prefix(':').is_some_and(port))
    });
    !ipv6 && first.split_once(':').is_some_and(|(_, said)| !port(said))
}

/// SSH's warning that a server isn't, or may not be, the one it says it is.
pub(crate) fn posing(err: &str) -> Option<&'static str> {
    if err.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        return Some(
            "This server’s SSH key isn’t the one it had before, so someone could be posing as it. Ask whoever runs the server before you accept the new key.",
        );
    }
    err.contains("REVOKED HOST KEY DETECTED").then_some(
        "This server’s SSH key is no longer trusted, so someone could be posing as it. Ask whoever runs the server before you connect again.",
    )
}

/// Why the other side turned a push down, in its own words. Git only adds that it failed.
fn turned_down(err: &str) -> Option<String> {
    let marks = ["[remote rejected]", "[remote failure]"];
    if !marks.iter().any(|mark| err.contains(mark)) {
        return None;
    }
    let said = || {
        err.lines()
            .filter_map(|l| Some(l.trim().strip_prefix("remote:")?.trim().trim_start_matches("error:").trim()))
            .map(|l| l.trim_start_matches("- ").trim())
    };
    // GitHub starts with a code (`GH006: Protected branch update failed`), and says what to do after.
    let code = |l: &&str| l.starts_with("GH0");
    let aside = |l: &&str| {
        !l.contains(' ')
            || l.ends_with(':')
            || l.contains("http")
            || l.contains("% (")
            || ["Trace", "warning:", "Resolve the following"].iter().any(|start| l.starts_with(start))
            // A heading, as in `GITHUB PUSH PROTECTION`.
            || !l.contains(char::is_lowercase)
    };
    let from = said().position(|l| code(&l)).unwrap_or(0);
    let words = |l: &&str| !aside(l) && !code(l);
    let line = said().skip(from).find(words).or_else(|| said().find(words));
    let line = line.or_else(|| said().find(code).and_then(|l| l.split_once(": ")).map(|(_, l)| l)).or_else(|| {
        // ` ! [remote rejected] fix -> fix (shallow update not allowed)`
        let (_, why) = err.lines().find(|l| marks.iter().any(|mark| l.contains(mark)))?.rsplit_once('(')?;
        why.strip_suffix(')')
    })?;
    Some(plain_line(line, LINE))
}

/// A line as a sentence of its own, no longer than there's room for.
fn plain_line(line: &str, room: usize) -> String {
    let mut chars = line.chars();
    let line: String = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
    line.chars().take(room).collect()
}

/// How many characters of Git's own line there's room for in most places.
const LINE: usize = 160;

pub fn first_error(err: &str) -> String {
    first_error_in(err, LINE)
}

/// [`first_error`] where there's `room` for that many characters of Git's own line.
pub(crate) fn first_error_in(err: &str, room: usize) -> String {
    let err = &no_sign_in(err);
    if let Some(why) = no_room(err) {
        return why.to_owned();
    }
    if let Some(why) = turned_down(err) {
        return why;
    }
    if err.contains("[rejected]") || err.contains("non-fast-forward") {
        return "Push rejected: the remote has commits this branch doesn't.".to_owned();
    }
    // What stops someone on a new computer, and what to do about it.
    if err.contains("tell me who you are") || err.contains("empty ident name") {
        return "Git needs your name and email first. In Terminal, run git config --global user.name \"Your Name\", and the same with user.email.".to_owned();
    }
    if err.contains("could not read Username")
        || err.contains("could not read Password")
        || err.contains("Authentication failed for")
    {
        let site = err
            .split_once("://")
            .and_then(|(_, rest)| rest.split(['/', '\'', '"', '\n']).next())
            .map(|site| site.rsplit('@').next().unwrap_or(site));
        return match site {
            Some("github.com") => {
                "Git isn’t signed in to GitHub. In Terminal, run gh auth login, then try again.".to_owned()
            }
            Some(site) if !site.is_empty() => format!("Git isn’t signed in to {site}."),
            _ => "Git isn’t signed in there.".to_owned(),
        };
    }
    if err.contains("Permission denied (publickey") {
        return "The SSH key on this computer wasn’t accepted. Add it to your account there, then try again."
            .to_owned();
    }
    if let Some(why) = posing(err) {
        return why.to_owned();
    }
    let by_git = |start: &'static str| err.lines().map(str::trim).filter(move |l| l.starts_with(start));
    if by_git("Host key verification failed").next().is_some() {
        return "SSH doesn’t know this server yet. In Terminal, run git fetch here and accept its key, then try again."
            .to_owned();
    }
    if ["Failed to connect to ", "Connection timed out", "Operation timed out", "Connection refused"]
        .iter()
        // Not what a check of the project's says about a server of its own.
        .any(|said| by_git("ssh: ").chain(by_git("fatal: unable to access ")).any(|l| l.contains(said)))
    {
        return "Can’t reach the server. Check your connection or VPN and try again.".to_owned();
    }
    // An agent's own Git, or one that was stopped partway and left this behind.
    if let Some((_, rest)) = err.split_once("Unable to create '")
        && let Some((lock, _)) = rest.split_once(".lock': File exists")
    {
        return format!(
            "Something else is using Git in this folder. Try again in a moment. If nothing is, delete {lock}.lock."
        );
    }
    if err.contains("Could not resolve host") {
        return "You seem to be offline. Try again once you’re connected.".to_owned();
    }
    if err.contains("short read while indexing")
        || err.contains("No such file or directory")
            && (err.contains("unable to stat '") || err.contains("unable to index file"))
    {
        return CHANGING.to_owned();
    }
    // A push that a check of the project's stopped ends with this, after what the check said.
    let after = |l: &&str| {
        // Where it was going. `To fix this, run npm test` is a check's own.
        let to = l.strip_prefix("To ").is_some_and(|at| !at.contains(' ') || at.contains("://") || at.starts_with('/'));
        to || l.starts_with("error: failed to push some refs to ")
    };
    let only = !err.lines().any(|l| !l.trim().is_empty() && !after(&l.trim()));
    let lines = || err.lines().map(str::trim).filter(|l| !l.is_empty() && (only || !after(l)));
    let line = lines()
        .find(|l| l.starts_with("error:") || l.starts_with("fatal:"))
        .or_else(|| lines().next())
        .unwrap_or("Git stopped without saying why.");
    let line = line.trim_start_matches("error:").trim_start_matches("fatal:").trim();
    // A line of a check that starts with a file says the file as it's written.
    if line
        .split_whitespace()
        .next()
        .is_some_and(|word| word.contains(['/', '\\', '_']) || word.trim_end_matches(['.', ':']).contains(['.', ':']))
    {
        return line.chars().take(room).collect();
    }
    plain_line(line, room)
}

const STATUS: [&str; 4] = ["status", "--porcelain", "-z", "--untracked-files=all"];

/// Reads a folder's git state; `None` outside a repository. Runs on a worker thread.
pub fn read_status(dir: &str) -> Option<GitStatus> {
    git(dir, &["rev-parse", "--is-inside-work-tree"])?;
    let files = dirty_files(&git(dir, &STATUS)?);
    let dirty = files.len();
    let branch = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).unwrap_or_default();
    let upstream = git(dir, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).filter(|u| !u.is_empty());
    let (ahead, behind) = upstream
        .as_ref()
        .and_then(|_| git(dir, &["rev-list", "--left-right", "--count", "HEAD...@{u}"]))
        .and_then(|s| {
            let mut n = s.split_whitespace().map(|n| n.parse::<u32>().ok());
            Some((n.next()??, n.next()??))
        })
        .unwrap_or((0, 0));
    let default_branch = git(dir, &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"])
        .map(|r| r.trim_start_matches("origin/").to_owned())
        .filter(|r| !r.is_empty());
    let has_origin = git(dir, &["remote", "get-url", "origin"]).is_some();
    let base = default_branch.clone().unwrap_or_else(|| "main".to_owned());
    let unique = git(dir, &["rev-list", "--count", &format!("origin/{base}..HEAD")])
        .is_none_or(|n| n.trim().parse::<u32>().unwrap_or(1) > 0);
    let in_progress = in_progress(dir);
    let mut st = GitStatus {
        dirty,
        files,
        branch,
        upstream,
        ahead,
        behind,
        default_branch,
        has_origin,
        unique,
        in_progress,
        pr: Pr::Unavailable,
    };
    // Only a pushed branch can have a pull request; skip gh (and the network) otherwise.
    if st.dirty == 0 && st.upstream.is_some() && !st.on_default() {
        st.pr = read_pr(dir);
    }
    Some(st)
}

fn outside_git_worktree(dir: &str) -> bool {
    let Ok(out) = crate::git_process::run(
        crate::agent::git_command().args(["rev-parse", "--is-inside-work-tree"]).current_dir(dir).env("LC_ALL", "C"),
    ) else {
        return false;
    };
    if out.status.success() {
        String::from_utf8_lossy(&out.stdout).trim() == "false"
    } else {
        String::from_utf8_lossy(&out.stderr).starts_with("fatal: not a git repository")
    }
}

/// The branch's pull request through gh. Missing, signed out or not GitHub: no PR action.
pub(crate) fn read_pr(dir: &str) -> Pr {
    let Some(gh) = crate::pull_requests::gh_binary() else {
        return Pr::Unavailable;
    };
    match crate::pull_requests::run_gh(&gh, &["pr", "view", "--json", "url,state"], dir) {
        Ok((Some(0), out, _)) => {
            let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
            match (v["state"].as_str(), v["url"].as_str()) {
                (Some("OPEN"), Some(url)) => Pr::Open { url: url.to_owned() },
                (Some(_), Some(_)) => Pr::None,
                _ => Pr::Unavailable,
            }
        }
        Ok((Some(1), _, err)) if err.to_ascii_lowercase().contains("no pull requests found") => Pr::None,
        _ => Pr::Unavailable,
    }
}

/// The index as it was before a commit staged anything. What someone staged by hand is theirs, and
/// can be a version of a file that is nowhere else.
struct Staged {
    dir: String,
    index: std::path::PathBuf,
    /// `None` when there was no index yet.
    was: Option<(Vec<u8>, std::time::SystemTime)>,
    /// What the commit staged, once it has.
    now: Option<String>,
}

impl Staged {
    fn note(dir: &str) -> Option<Self> {
        let index = git(dir, &["rev-parse", "--git-path", "index"])?;
        let index = Path::new(dir).join(crate::agent::git_path_line(&index));
        let read = std::fs::metadata(&index).and_then(|m| Ok((std::fs::read(&index)?, m.modified()?)));
        let was = match read {
            Ok(was) => Some(was),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return None,
        };
        Some(Self { dir: dir.to_owned(), index, was, now: None })
    }

    /// What the index holds. Read from a copy, since Git locks the one it reads this from.
    fn tree(&self) -> Option<String> {
        let mut copy = self.index.clone().into_os_string();
        copy.push(format!(".molly-{}", uuid::Uuid::now_v7().simple()));
        let tree = std::fs::copy(&self.index, &copy).ok().and_then(|_| {
            let mut write = crate::agent::git_command();
            write.arg("write-tree").current_dir(&self.dir).env("GIT_INDEX_FILE", &copy);
            crate::git_process::run(&mut write).ok().filter(|out| out.status.success())
        });
        let _ = std::fs::remove_file(&copy);
        tree.map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    /// Puts it back after a commit that didn't happen, unless something else has staged more since.
    fn put_back(self) {
        // As Git does it: whoever has this file may change the index, and the new one goes in whole.
        let mut lock = self.index.clone().into_os_string();
        lock.push(".lock");
        let Ok(file) = std::fs::OpenOptions::new().write(true).create_new(true).open(&lock) else { return };
        if self.now.is_none() || self.tree() != self.now || !self.replace(file, Path::new(&lock)) {
            let _ = std::fs::remove_file(&lock);
        }
    }

    /// Whether the locked index was replaced by the lock, which is gone then.
    fn replace(&self, mut lock: std::fs::File, at: &Path) -> bool {
        use std::io::Write;
        let Some((was, age)) = &self.was else {
            let _ = std::fs::remove_file(&self.index);
            return false;
        };
        // Its age says which files Git has to look at again.
        let written = lock.write_all(was).and_then(|()| lock.set_modified(*age));
        drop(lock);
        written.and_then(|()| std::fs::rename(at, &self.index)).is_ok()
    }
}

/// Stages everything but the repositories inside this one and commits it, or commits `only` these files as they are on disk and leaves
/// the rest, staged or not, as it was. Returns how many files went in. Never mid-merge or
/// mid-rebase (that would mark conflicts resolved), and never on a detached HEAD.
pub(crate) fn commit(dir: &str, message: &str, only: Option<&[DirtyFile]>, cancel: &Cancel) -> Result<usize, String> {
    if in_progress(dir) {
        return Err("Finish the merge or rebase in progress first.".to_owned());
    }
    git(dir, &["symbolic-ref", "-q", "HEAD"]).ok_or("You’re not on a branch. Switch to one, then try again.")?;
    let mut staged = None;
    let done = match only {
        Some(files) => commit_only(dir, message, files, cancel, &mut staged),
        None => commit_all(dir, message, cancel, &mut staged),
    };
    if done.is_err()
        && let Some(staged) = staged
    {
        staged.put_back();
    }
    done
}

fn commit_all(dir: &str, message: &str, cancel: &Cancel, was: &mut Option<Staged>) -> Result<usize, String> {
    // Without this list, a repository inside this one would be added as well.
    let listed = run(dir, &STATUS)?;
    let inner = listed
        .split('\0')
        .filter_map(|entry| Some((entry.get(..2)?, entry.get(3..)?)))
        .filter(|(what, path)| inner_repository(what, path))
        .map(|(_, path)| format!(":(top,exclude,literal){path}"))
        .collect::<Vec<_>>();
    let mut add = vec!["add", "-A"];
    if !inner.is_empty() {
        add.extend(["--", ":/"].into_iter().chain(inner.iter().map(String::as_str)));
    }
    stage(dir, &add, None, cancel, was)?;
    let staged = run(dir, &["diff", "--cached", "--name-only", "-z"])?;
    let n = staged.split('\0').filter(|p| !p.is_empty()).count();
    if n == 0 {
        return Err("Nothing to commit.".to_owned());
    }
    let before = git(dir, &["rev-parse", "-q", "--verify", "HEAD"]);
    if let Err(e) = run_indexing(dir, &["commit", "-q", "-m", message], None, false, cancel) {
        // Stopped after the commit was made, in a hook that runs once it is.
        if git(dir, &["rev-parse", "-q", "--verify", "HEAD"]) == before {
            return Err(e);
        }
    }
    Ok(n)
}

fn commit_only(
    dir: &str,
    message: &str,
    files: &[DirtyFile],
    cancel: &Cancel,
    was: &mut Option<Staged>,
) -> Result<usize, String> {
    if files.is_empty() {
        return Err("Nothing to commit.".to_owned());
    }
    let top = run(dir, &["rev-parse", "--show-toplevel"])?;
    let top = crate::agent::git_path_line(&top);
    // A file that became a folder goes when what's in the folder is added, and Git takes no folder.
    let folder = |path: &str| {
        Path::new(top).join(path).symlink_metadata().is_ok_and(|m| m.is_dir())
            && !Path::new(top).join(path).join(".git").exists()
    };
    let named = || files.iter().flat_map(|f| std::iter::once(&f.path).chain(&f.old));
    if let Some(alone) = named().find(|path| {
        folder(path) && !named().any(|p| p.strip_prefix(path.as_str()).is_some_and(|rest| rest.starts_with('/')))
    }) {
        return Err(format!("{alone} is a folder now. Tick the files in it too."));
    }
    let mut paths = Vec::new();
    for path in named().filter(|path| !folder(path)) {
        paths.extend_from_slice(path.as_bytes());
        paths.push(0);
    }
    // New files have to be known to Git before a commit can name them.
    let add = ["update-index", "--add", "--replace", "--remove", "-z", "--stdin"];
    stage(top, &add, Some(&paths), cancel, was)?;
    let before = git(dir, &["rev-parse", "-q", "--verify", "HEAD"]);
    let args = [
        "--literal-pathspecs",
        "commit",
        "-q",
        "-m",
        message,
        "--only",
        "--pathspec-from-file=-",
        "--pathspec-file-nul",
    ];
    if let Err(e) = run_indexing(top, &args, Some(&paths), false, cancel)
        && git(dir, &["rev-parse", "-q", "--verify", "HEAD"]) == before
    {
        return Err(e);
    }
    Ok(files.len())
}

/// Whether `branch` follows one with another name, as one made from `origin/main` does, so a plain
/// push would go there or be refused. `main_only`: only where that is the main branch.
fn follows_another(dir: &str, branch: &str, main_only: bool) -> bool {
    let Some(at) = git(dir, &["config", &format!("branch.{branch}.merge")]) else { return false };
    let at = at.trim_start_matches("refs/heads/");
    let main = git(dir, &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"]);
    let main = main.as_deref().map(|main| main.trim_start_matches("origin/"));
    at != branch && (!main_only || main.map_or(matches!(at, "main" | "master"), |main| main == at))
}

/// Where Git is told to push `branch` when that isn't where it came from, such as a fork.
fn push_remote(dir: &str, branch: &str) -> Option<String> {
    git(dir, &["config", &format!("branch.{branch}.pushRemote")])
        .or_else(|| git(dir, &["config", "remote.pushDefault"]))
        .filter(|remote| !remote.is_empty())
}

/// The repository that `remote` pushes to, going by its address: the server, who has it, and its
/// name. None for a folder.
pub(crate) fn repo_of(dir: &str, remote: &str) -> Option<(String, String, String)> {
    let at = git(dir, &["config", &format!("remote.{remote}.pushurl")])
        .or_else(|| git(dir, &["remote", "get-url", remote]))
        .unwrap_or_else(|| remote.to_owned());
    let path = match at.split_once("://") {
        Some(("file", _)) => return None,
        Some((_, rest)) => rest.split_once('/')?.1,
        // `git@github.com:sam/rocket`, with or without who signs in. One letter is a Windows drive.
        None => at.split_once(':').filter(|(host, _)| host.len() > 1 && !host.contains(['/', '\\']))?.1,
    };
    let (owner, name) = path.trim_matches('/').split_once('/')?;
    let name = name.trim_end_matches(".git");
    (!owner.is_empty() && !name.is_empty())
        .then(|| (crate::github_sign_in::host(Some(&at)), owner.to_owned(), name.to_owned()))
}

/// Pushes the branch (setting its upstream on origin the first time); returns where it went.
pub(crate) fn push(dir: &str, expected: &str) -> Result<String, String> {
    // Someone who set Git up to push where a branch follows, or to another remote, meant it.
    let chosen = git(dir, &["config", "push.default"]).is_some_and(|how| how != "simple");
    let anew = !chosen && push_remote(dir, expected).is_none() && follows_another(dir, expected, true);
    push_to(dir, expected, anew)
}

/// Pushes the branch under its own name, for a pull request to come from. Whatever Git is set up to
/// do, the commits never go to the branch it asks to merge into.
pub(crate) fn push_own(dir: &str, expected: &str) -> Result<String, String> {
    push_to(dir, expected, follows_another(dir, expected, false) || push_remote(dir, expected).is_some())
}

/// `anew`: to a branch of its own, whichever it follows.
fn push_to(dir: &str, expected: &str, anew: bool) -> Result<String, String> {
    let branch = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok_or("You’re not on a branch. Switch to one, then try again.")?;
    if branch != expected {
        return Err(format!("The branch changed. Switch back to {expected} before pushing."));
    }
    match git(dir, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).filter(|_| !anew) {
        Some(upstream) => run_for(dir, &["push"], PUSH_LIMIT).map(|_| upstream),
        // Both names, or Git set up to push where a branch follows sends it there all the same.
        None => {
            let names = format!("refs/heads/{branch}:refs/heads/{branch}");
            // A pull request has to say whose the branch is, so only a fork on the same server will do.
            let server = |remote: &str| repo_of(dir, remote).map(|(server, ..)| server);
            let fork = push_remote(dir, &branch)
                .filter(|remote| anew && server(remote).is_some_and(|at| Some(at) == server("origin")));
            let to = fork.unwrap_or_else(|| "origin".to_owned());
            run_for(dir, &["push", "-u", &to, &names], PUSH_LIMIT).map(|_| format!("{to}/{branch}"))
        }
    }
}

pub(crate) fn plural(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

impl Molly {
    /// Rereads the folder's git state alongside the Changes read.
    pub fn refresh_git(&mut self) {
        self.read_copy();
        self.git.req += 1;
        self.git.asked = self.workspace_root();
        let Some(dir) = self.git.asked.clone().filter(|d| self.project_folders.there(d)) else {
            self.git.status = None;
            self.git.non_worktree = None;
            self.check_commit_target();
            self.git.landed = self.git.req;
            return;
        };
        let req = self.git.req;
        self.spawn_job(move || {
            let st = read_status(&dir);
            let non_worktree = st.is_none() && outside_git_worktree(&dir);
            Box::new(move |s: &mut Molly| {
                s.git.landed = s.git.landed.max(req);
                if s.git.req == req {
                    s.git.non_worktree = non_worktree.then(|| dir.clone());
                    let step = s.git.status.as_ref().filter(|(d, _)| *d == dir).and_then(|(_, st)| next_step(st));
                    // Done some other way since: why it didn't work here is old news.
                    if step != st.as_ref().and_then(next_step) {
                        s.git.failed = None;
                    }
                    if st.as_ref().is_some_and(|st| st.dirty > 0) {
                        s.git.committed = None;
                    }
                    s.git.status = st.map(|st| (dir, st));
                    s.check_commit_target();
                }
            })
        });
    }

    /// A git state read is on its way.
    pub fn git_reading(&self) -> bool {
        self.git.landed < self.git.req
    }

    pub fn project_has_no_git_worktree(&self) -> bool {
        self.current_project().is_some_and(|p| self.git.non_worktree.as_deref() == Some(p.path.as_str()))
    }

    /// Reads the git state for a chat whose last answer changed files, so the answer can lead to them.
    pub(crate) fn sync_git_for_answer(&mut self) {
        let here = self.workspace_root();
        if here.is_none() || self.git.asked == here || self.route != crate::state::Route::Chat {
            return;
        }
        if self
            .current_thread()
            .is_some_and(|t| t.status == crate::thread::ThreadStatus::Idle && crate::pages::changed::changed_files(t))
        {
            self.refresh_git();
        }
    }

    /// The git state for the folder on screen.
    pub fn git_status(&self) -> Option<&GitStatus> {
        let (dir, st) = self.git.status.as_ref()?;
        (self.workspace_root().as_deref() == Some(dir.as_str())).then_some(st)
    }

    fn git_dir(&self) -> Option<String> {
        self.git
            .status
            .as_ref()
            .map(|(d, _)| d.clone())
            .filter(|d| self.workspace_root().as_deref() == Some(d.as_str()))
    }

    pub fn git_target(&self) -> Option<(String, String)> {
        Some((self.git_dir()?, self.git_status()?.branch.clone()))
    }

    fn check_commit_target(&mut self) -> bool {
        let Some(target) = self.git.writing.clone() else { return false };
        if self.git_target().as_ref() == Some(&target) && self.git_status().and_then(next_step) == Some(Step::Commit) {
            return true;
        }
        // In another folder it waits. Here something else has committed the changes, or switched
        // the branch.
        if self.git_dir().as_deref() != Some(target.0.as_str()) {
            return false;
        }
        self.stop_commit();
        if self.git.drafts.get(&target).is_some_and(|d| !d.text.trim().is_empty()) {
            self.git_failed(
                &target.0,
                "These changes can’t be committed any more. Your message is saved for this branch.".to_owned(),
            );
        }
        false
    }

    /// Whether the head of Changes has the message being written for what's on screen.
    pub fn writing_commit(&self) -> bool {
        self.git.writing.is_some() && self.git.writing == self.git_target() && self.git.busy.is_none()
    }

    /// Puts the message away, kept for this branch.
    fn stop_commit(&mut self) {
        self.git.writing = None;
        self.git.asking = None;
        self.git.needs_message = false;
        if self.overlay == Some(Overlay::CommitFiles) {
            self.overlay = None;
        }
    }

    fn git_toast(&mut self, message: String) {
        self.toast = Some(Toast { message, undo: false, open_chat: None, offer: None });
    }

    /// A step worked. The button says so where it was pressed, in one word, before it offers the
    /// next; with another folder or page on screen by now, a toast does.
    fn git_done(&mut self, dir: &str, word: &'static str, words: String) {
        if self.git_on_screen(dir) {
            self.git.done = word;
            self.morphs.answer(BUTTON_KEY);
            self.say(words);
        } else {
            self.git_toast(words);
        }
    }

    /// A step didn't work. The reason shows under the button that was pressed, which is there to
    /// try again; with another folder or page on screen by now, a toast says it.
    pub fn git_failed(&mut self, dir: &str, words: String) {
        if self.git_on_screen(dir) {
            self.say(words.clone());
            self.git.failed = Some((dir.to_owned(), words));
        } else {
            self.git_toast(words);
        }
    }

    /// Whether the button for `dir` is there to be seen.
    fn git_on_screen(&self, dir: &str) -> bool {
        self.route == crate::state::Route::Chat
            && self.rail.is_open()
            && self.rail_tab == crate::state::RailTab::Changes
            && self.git_dir().as_deref() == Some(dir)
    }

    /// What `st` becomes when a step works, if it's still the folder's.
    fn git_landed(&mut self, (dir, branch): &(String, String), then: impl FnOnce(&mut GitStatus)) {
        if let Some((d, st)) = &mut self.git.status
            && d == dir
            && st.branch == *branch
        {
            then(st);
        }
    }

    /// Runs the button's step.
    pub fn git_step(&mut self, tx: &mut rune::Tx) {
        if self.git.busy.is_some() {
            return;
        }
        self.git.failed = None;
        match self.git_status().and_then(next_step) {
            Some(Step::Commit) => {
                let target = self.git_target();
                if self.git.commit_for != target {
                    self.git.left_out.clear();
                }
                self.git.commit_for = target.clone();
                self.git.writing = target;
                // The same button commits from now on.
                self.pressed.asks_anew();
                self.git.needs_message = false;
                tx.focus(MESSAGE_KEY, false);
            }
            Some(Step::Push) => self.git_push(),
            Some(Step::CreatePr) => self.open_pr_create(false),
            Some(Step::OpenPr(url)) => self.open_link(&url, tx),
            None => {}
        }
    }

    /// Whether the commit popover takes this file.
    fn goes_in(&self, file: &DirtyFile) -> bool {
        !self.git.left_out.contains(&file.path)
    }

    pub fn ticked_files(&self) -> Vec<DirtyFile> {
        self.git_status().map(|st| st.files.iter().filter(|f| self.goes_in(f)).cloned().collect()).unwrap_or_default()
    }

    pub fn message_is_empty(&self, target: &(String, String)) -> bool {
        self.git.drafts.get(target).is_none_or(|d| d.text.trim().is_empty())
    }

    pub fn set_message(&mut self, target: (String, String), words: String) {
        let focused = self.git.drafts.get(&target).is_some_and(|d| d.focused);
        let mut message = TextEdit::new(words);
        message.focused = focused;
        self.git.drafts.insert(target, message);
        self.git.needs_message = false;
    }

    pub fn clear_git_failure(&mut self) {
        self.git.failed = None;
    }

    /// Ticks or unticks a file for the commit, or all of them.
    fn tick_commit(&mut self, path: Option<&str>) {
        let paths: Vec<String> =
            self.git_status().map(|st| st.files.iter().map(|f| f.path.clone()).collect()).unwrap_or_default();
        match path {
            Some(path) => {
                if !self.git.left_out.remove(path) {
                    self.git.left_out.insert(path.to_owned());
                }
            }
            None if paths.iter().any(|p| self.git.left_out.contains(p)) => self.git.left_out.clear(),
            None => self.git.left_out = paths.into_iter().collect(),
        }
    }

    /// Whether a commit is pushed too: chosen beside the files, and kept for the next one.
    fn pushes_too(&self) -> bool {
        self.settings.push_after_commit && self.git_status().is_some_and(GitStatus::can_push)
    }

    /// The message just committed here, and whether it's pushed too.
    pub fn just_committed(&self) -> Option<(&str, bool)> {
        let (target, message) = self.git.committed.as_ref()?;
        let st = self.git_status().filter(|st| st.dirty == 0)?;
        (self.git_target().as_ref() == Some(target)).then_some((message, st.ahead == 0 && st.upstream.is_some()))
    }

    /// Commits the ticked files with the message, and pushes it when that's chosen.
    pub fn git_commit(&mut self) {
        if self.git.busy.is_some() || !self.check_commit_target() {
            return;
        }
        let Some(target) = self.git.writing.clone() else { return };
        let and_push = self.pushes_too();
        let message = self.git.drafts.get(&target).map(|d| d.text.trim().to_owned()).unwrap_or_default();
        if message.is_empty() {
            if self.can_write_message() {
                self.write_message()
            } else {
                self.git.needs_message = true
            }
            return;
        }
        let files = self.git_status().map(|st| st.files.clone()).unwrap_or_default();
        let ticked = self.ticked_files();
        if ticked.is_empty() && !files.is_empty() {
            return;
        }
        // With every one ticked, a file written since the last look goes in too, as it says.
        let only = (ticked.len() < files.len()).then_some(ticked);
        self.stop_commit();
        self.git.busy = Some(Busy::Committing);
        self.git.cancel = Cancel::default();
        let cancel = self.git.cancel.clone();
        self.spawn_job(move || {
            let (dir, branch) = &target;
            let done = if git(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).as_ref() == Some(branch) {
                commit(dir, &message, only.as_deref(), &cancel)
            } else {
                Err("The branch changed. Look over the changes, then commit again.".to_owned())
            };
            Box::new(move |s: &mut Molly| {
                s.git.busy = None;
                match done {
                    Ok(n) => {
                        s.git.drafts.remove(&target);
                        s.git.left_out.clear();
                        s.git_landed(&target, |st| st.committed(only.as_deref()));
                        s.git.committed = Some((target.clone(), message));
                        s.git_done(&target.0, "Committed", format!("Committed {}", plural(n, "file")));
                        // Cancel that came just too late for the commit still stops the push.
                        if and_push && !cancel.cancelled() {
                            s.push_checkout(target, true);
                        }
                    }
                    Err(_) if cancel.cancelled() => {
                        // The button is back to Commit, which says it to anyone looking.
                        let words = "Commit canceled. Your message is still there.";
                        if s.git_on_screen(&target.0) { s.say(words) } else { s.git_toast(words.to_owned()) }
                    }
                    Err(e) => s.git_failed(&target.0, format!("Commit failed. {e}")),
                }
                s.refresh_rail_diff();
            })
        });
    }

    pub fn cancel_commit(&mut self) {
        if self.git.busy == Some(Busy::Committing) {
            self.git.cancel.cancel();
        }
    }

    pub fn git_push(&mut self) {
        if let Some(target) = self.git_target() {
            self.push_checkout(target, false);
        }
    }

    fn push_checkout(&mut self, (dir, branch): (String, String), committed: bool) {
        self.git.busy = Some(Busy::Pushing);
        self.spawn_job(move || {
            let done = push(&dir, &branch);
            Box::new(move |s: &mut Molly| {
                s.git.busy = None;
                match done {
                    Ok(to) => {
                        s.git_landed(&(dir.clone(), branch), GitStatus::pushed);
                        s.git_done(&dir, "Pushed", format!("Pushed to {to}"));
                    }
                    Err(e) if committed => s.git_failed(&dir, format!("Committed, but the push failed. {e}")),
                    Err(e) => s.git_failed(&dir, format!("Push failed. {e}")),
                }
                s.refresh_rail_diff();
            })
        });
    }
}

/// A label that keeps the width of `reserve` too, so swapping one for the other moves nothing.
fn steady_label(shown: &'static str, reserve: &'static str, k: &Kit, color: rune::Color) -> El {
    let mut c = col().items_center().child(text(shown).font(k.ty.ui_medium).color(color));
    if reserve != shown {
        c = c.child(text(reserve).font(k.ty.ui_medium).h(0.0).opacity(0.0).inert());
    }
    c
}

/// A quiet secondary button: a light translucent fill, no edge, its label `shown` kept at the
/// width of `reserve` too. The caller adds its states: hover, press and a press handler, or busy.
pub(crate) fn steady_button(
    key: impl Into<String>,
    label: String,
    shown: &'static str,
    reserve: &'static str,
    k: &Kit,
    mc: &theme::MollyColors,
) -> El {
    steady_shell(key, label, mc).child(steady_label(shown, reserve, k, k.c.text_base))
}

fn steady_shell(key: impl Into<String>, label: String, mc: &theme::MollyColors) -> El {
    row()
        .key(key.into())
        .role("button")
        .label(label)
        .focusable(true)
        .h(28.0)
        .px(10.0)
        .center()
        .radius(theme::RADIUS_ROW)
        .fill(mc.selected)
}

/// The head's Git button: the next step, or what is running. Nothing when there's nothing to do.
/// Busy, it stays in place at the same width but takes no presses.
pub fn head_button(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    if s.git.busy.is_none() && s.morphs.answered(BUTTON_KEY) {
        return Some(
            steady_shell(BUTTON_KEY, s.git.done.to_owned(), mc)
                .gap(4.0)
                .aria_disabled(true)
                .child(icon(&icons::CHECK, theme::ICON_DETAIL).color(mc.text))
                .child(text(s.git.done).font(k.ty.ui_medium).color(mc.text)),
        );
    }
    let (shown, reserve, label) = match s.git.busy {
        Some(b) => (b.label(), b.rest(), b.label().to_owned()),
        None => {
            let step = s.git_status().and_then(next_step)?;
            let l = step.label();
            let reserve = match step {
                Step::Commit => Busy::Committing.label(),
                Step::Push => Busy::Pushing.label(),
                _ => l,
            };
            (l, reserve, l.to_owned())
        }
    };
    let b = steady_button(BUTTON_KEY, label, shown, reserve, k, mc);
    // Ending Git on Windows leaves its lock behind, which blocks the next commit.
    if s.git.busy == Some(Busy::Committing) && cfg!(unix) {
        return Some(
            row()
                .gap(4.0)
                .center_y()
                .child(crate::overlays::dialogs::quiet_labeled(
                    "git-cancel-commit",
                    "Cancel commit",
                    k,
                    mc,
                    Molly::cancel_commit,
                ))
                .child(b.busy(true).aria_disabled(true)),
        );
    }
    Some(if s.git.busy.is_some() {
        b.busy(true).aria_disabled(true)
    } else {
        b.hover(mc.hover).press(mc.press).on_press_tx(|s: &mut Molly, tx| s.git_step(tx))
    })
}

/// Why the last step didn't work, in a line under the button that stays there to try again.
pub fn failed_line(s: &Molly, k: &Kit, mc: &theme::MollyColors) -> Option<El> {
    let (dir, words) = s.git.failed.as_ref()?;
    if s.workspace_root().as_deref() != Some(dir) {
        return None;
    }
    let words = crate::streamer::plain(words).into_owned();
    Some(
        row()
            .key("git-failed")
            .role("status")
            .w_full()
            .pl(theme::GUTTER * 2.0)
            .pr(10.0)
            .pb(theme::GUTTER)
            .gap(theme::GUTTER)
            .items_start()
            .child(
                row()
                    .h(k.text_size(18.0))
                    .center_y()
                    .child(icon(&icons::CIRCLE_X, theme::ICON_ROW).color(mc.danger_text)),
            )
            .child(text(words).font(k.ty.ui).color(k.c.text_base).wrap().max_lines(4).grow(1.0).min_w(0.0))
            .child(crate::browser_view::icon_btn("git-failed-close", &icons::CLOSE, "Dismiss", None, k, mc, |s, _| {
                s.git.failed = None
            })),
    )
}

/// The head of Changes while a commit is written: the message where the branch stood, the files
/// where they stood, and the same button to commit it.
pub fn writing_head(s: &Molly, width: f32, k: &Kit, mc: &theme::MollyColors) -> Vec<El> {
    let (Some(target), Some(st)) = (s.git.writing.clone(), s.git_status()) else { return vec![] };
    let empty = TextEdit::default();
    let blank = s.message_is_empty(&target);
    let asking = blank && s.git.asking.is_some();
    // The message stands where the branch's name stood, so it says where it goes.
    let branch = target.1.clone();
    let words = if asking {
        "Writing a message".to_owned()
    } else if s.git.needs_message {
        "Write a commit message first".to_owned()
    } else {
        format!("Message for {branch}")
    };
    let field = TextInput::new(s.git.drafts.get(&target).unwrap_or(&empty))
        .height(28.0)
        .width(None)
        // The field is empty when this shows, so the words that say so go in it and nothing moves.
        .placeholder(words.clone())
        .label(words)
        .invalid(s.git.needs_message)
        .on_edit(move |s: &mut Molly| s.git.drafts.entry(target.clone()).or_default())
        .on_change(|s: &mut Molly, _| s.git.needs_message = false)
        .on_submit(|s: &mut Molly, tx| {
            s.git_commit();
            if !s.writing_commit() {
                tx.focus(BUTTON_KEY, false);
            }
        })
        .on_key(|s: &mut Molly, ev: &rune::KeyEvent, tx| {
            if ev.key != rune::Key::Escape {
                return false;
            }
            s.stop_commit();
            tx.focus(BUTTON_KEY, false);
            true
        })
        .build(k)
        .key(MESSAGE_KEY)
        .grow(1.0)
        .min_w(0.0);
    let ticked = st.files.iter().filter(|f| s.goes_in(f)).count();
    let none = ticked == 0 && !st.files.is_empty();
    let said = if ticked < st.files.len() {
        format!("{ticked} of {}", plural(st.files.len(), "file"))
    } else {
        plural(st.dirty, "file")
    };
    let open = s.overlay == Some(Overlay::CommitFiles);
    let which = row()
        .key(WHICH_KEY)
        .role("button")
        .label(format!("Choose what to commit · {said}"))
        .expanded(open)
        .focusable(true)
        .h(28.0)
        .px(6.0)
        .gap(6.0)
        .center_y()
        .radius(theme::RADIUS_ROW)
        .fill(if open { mc.selected } else { mc.transparent })
        .hover(mc.hover)
        .press(mc.press)
        .on_press(|s: &mut Molly| s.toggle_overlay(Overlay::CommitFiles))
        .children((width >= 400.0).then(|| text(said).font(k.ty.small).color(k.c.text_muted)))
        .child(icon(&icons::CHEVRON_DOWN, theme::ICON_DETAIL).color(k.c.text_muted));
    let stop =
        crate::browser_view::icon_btn("git-commit-close", &icons::CLOSE, "Don’t commit", None, k, mc, |s, tx| {
            s.stop_commit();
            tx.focus(BUTTON_KEY, false);
        });
    // With nothing written there's nothing to commit yet, so it offers the words.
    let writes = blank && s.can_write_message();
    let (word, reserve) = match () {
        _ if asking => ("Writing", "Write message"),
        _ if writes => ("Write message", "Write message"),
        _ if s.pushes_too() => ("Commit and push", "Commit and push"),
        _ => ("Commit", Busy::Committing.label()),
    };
    // As wide as the button it was, which stays under the pointer.
    let ok = steady_shell(BUTTON_KEY, word.to_owned(), mc)
        .fill(mc.primary_key)
        .hover(mc.primary_key_hover)
        .press(mc.primary_key_press)
        .on_press(Molly::git_commit)
        .disabled(none)
        .child(steady_label(word, reserve, k, mc.primary_key_fg));
    let ok = match () {
        _ if asking => ok.busy(true).aria_disabled(true),
        _ if writes => ok,
        _ => ok.help(format!("To {branch}")),
    };
    vec![field, stop, which, ok]
}

/// What a commit takes: each file with its tick, under one for them all when there are many, and
/// whether it's pushed too.
pub fn commit_files(s: &Molly, k: &Kit, dark: bool) -> Vec<El> {
    let mc = &theme::colors(dark);
    let Some(st) = s.git_status().filter(|_| s.writing_commit()) else { return vec![] };
    let files = &st.files;
    let ticked = files.iter().filter(|f| s.goes_in(f)).count();
    let line = |key: String, state: Option<bool>, label: String| {
        let row = row()
            .key(key)
            .role("checkbox")
            .label(label)
            .focusable(true)
            .w_full()
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(theme::RADIUS_ROW)
            .focus_ring(2.0, -2.0, k.c.border_focus)
            .hover(mc.hover)
            .press(mc.press)
            .child(crate::reviewed::tick_box(state, mc));
        match state {
            Some(on) => row.checked(on),
            None => row.checked_mixed(),
        }
    };
    let all = ticked == files.len();
    let some = ticked > 0 && !all;
    let every = line("git-commit-all".into(), (!some).then_some(all), "All files".into())
        .on_press(|s: &mut Molly| s.tick_commit(None))
        .child(text("All files").font(k.ty.ui).color(k.c.text_base));
    // A very long list shows its start; everything past it still goes in with the tick for all.
    const SHOWN: usize = 200;
    let one = |(i, f): (usize, &DirtyFile)| {
        let on = s.goes_in(f);
        let (base, dir) = crate::files::split_path(&f.path);
        let path = f.path.clone();
        line(format!("git-commit-file-{i}"), Some(on), crate::streamer::plain(&f.path).into_owned())
            .on_press(move |s: &mut Molly| s.tick_commit(Some(&path)))
            .child(
                text(base.to_owned())
                    .font(k.ty.ui)
                    .color(if on { k.c.text_base } else { k.c.text_muted })
                    .truncate_middle()
                    .min_w(0.0)
                    .shrink(),
            )
            .child(
                text(dir.to_owned())
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .truncate_head()
                    .min_w(0.0)
                    .shrink_by(4.0)
                    .grow(1.0),
            )
    };
    let more = files.len().saturating_sub(SHOWN);
    let rows = col().w_full().children(files.iter().take(SHOWN).enumerate().map(one)).children((more > 0).then(|| {
        text(format!("and {}", plural(more, "more file"))).font(k.ty.small).color(k.c.text_muted).h(28.0).px(8.0)
    }));
    let push = st.can_push().then(|| {
        col().w_full().pt(4.0).border_sides([1.0, 0.0, 0.0, 0.0], mc.card_edge).child(
            line("git-commit-push".into(), Some(s.settings.push_after_commit), "Push after committing".into())
                .on_press(|s: &mut Molly| s.settings.push_after_commit = !s.settings.push_after_commit)
                .child(text("Push after committing").font(k.ty.ui).color(k.c.text_base)),
        )
    });
    let card = col()
        .key("git-commit-files")
        .role("dialog")
        .label("What to commit")
        .modal(true, crate::second_press::dismiss)
        .on_any_press(crate::second_press::note_in_menu)
        // The message is still being written.
        .focus_return(MESSAGE_KEY)
        .w((s.rail.width() - 2.0 * theme::GUTTER).clamp(264.0, 340.0))
        .min_h(0.0)
        .shrink()
        .padding(4.0)
        .gap(4.0)
        .radius(theme::RADIUS_PANEL)
        .fill(mc.popover_bg)
        .border(1.0, mc.card_edge)
        .box_shadow(mc.elevation.modal_contact)
        .box_shadow(mc.elevation.modal_ambient)
        .children((files.len() > 5).then_some(every))
        .child(
            col()
                .key("git-commit-list")
                .w_full()
                .min_h(0.0)
                .shrink()
                .max_h(340.0)
                .child(rows)
                .scroll(rune::ScrollSpec::default()),
        )
        .children(push);
    vec![
        scrim("git-commit-scrim", |s: &mut Molly| s.overlay = None),
        popover::anchored(k, card, WHICH_KEY, Placement::BottomEnd, 4.0),
    ]
}

/// A commit being written over the Changes fixture (`--scene git-commit`, `light-git-commit`).
/// Fixture only; never default state.
pub fn scene_status(s: &mut Molly) {
    let Some(dir) = s.workspace_root() else {
        return;
    };
    s.git.req += 1;
    s.git.status = Some((
        dir,
        GitStatus {
            dirty: 2,
            files: ["src/farewell.rs", "src/main.rs"].map(|path| DirtyFile { path: path.into(), old: None }).into(),
            branch: "main".into(),
            upstream: Some("origin/main".into()),
            has_origin: true,
            default_branch: Some("main".into()),
            ..Default::default()
        },
    ));
}

/// The files an answer changed, none of them committed.
pub fn after_answer_scene(s: &mut Molly) {
    // The tools only look at a folder that is there.
    if let Some(t) = s.active_thread.and_then(|id| s.threads.iter_mut().find(|t| t.id == id)) {
        (t.cwd, t.worktree_branch) = (None, None);
    }
    if let Some(p) = s.projects.first_mut() {
        (p.path, s.active_project) = (std::env::temp_dir().to_string_lossy().into_owned(), Some(p.id));
    }
    scene_status(s);
    if let Some((_, st)) = &mut s.git.status {
        (st.dirty, st.files) = (1, vec![DirtyFile { path: "src/redirect.rs".into(), old: None }]);
    }
}

/// The files that go in, with one left out.
pub fn some_scene(s: &mut Molly) {
    let files: Vec<DirtyFile> =
        s.rail_diffs.files().iter().map(|f| DirtyFile { path: f.path().into(), old: None }).collect();
    scene(s);
    if let Some((_, st)) = &mut s.git.status {
        (st.dirty, st.files) = (files.len(), files);
    }
    s.git.left_out.insert("README.md".into());
    s.overlay = Some(Overlay::CommitFiles);
    let target = s.git.writing.clone().unwrap_or_default();
    s.git.drafts.insert(target, TextEdit::new("Take a discount code at checkout"));
}

/// Nothing written yet.
pub fn empty_scene(s: &mut Molly) {
    some_scene(s);
    whole_scene(s);
    s.git.drafts.clear();
    // Someone to ask, whatever this machine has.
    if let Some(p) = s.providers.iter_mut().find(|p| p.id == "claude") {
        (p.enabled, p.path) = (true, Some("claude".into()));
    }
}

/// The agent writing the message.
pub fn asking_scene(s: &mut Molly) {
    s.git.asking = Some(0);
}

/// The same as it opens, with every file in.
pub fn whole_scene(s: &mut Molly) {
    s.git.left_out.clear();
    s.overlay = None;
}

/// A commit a hook turned down, with the button there to try again.
pub fn failed_scene(s: &mut Molly) {
    if let Some(dir) = s.workspace_root() {
        s.git_failed(
            &dir,
            "Commit failed. 2 of 48 tests failed in checkout.test.ts, so the project’s own check stopped it."
                .to_owned(),
        );
    }
}

/// Just after a commit went through, while the button still says so.
pub fn done_scene(s: &mut Molly) {
    s.git.done = "Committed";
    s.morphs.answer(BUTTON_KEY);
}

/// A moment later: what was committed, with the next step where the button was.
pub fn committed_scene(s: &mut Molly) {
    s.rail_diffs.set_files(Vec::new());
    if let Some((_, st)) = &mut s.git.status {
        st.committed(None);
    }
    s.git.committed = s.git_target().map(|target| (target, "Take a discount code at checkout".to_owned()));
}

pub fn scene(s: &mut Molly) {
    scene_status(s);
    s.git.writing = s.git_target();
    let Some(target) = s.git.writing.clone() else { return };
    let mut message = TextEdit::new("Make the greeting friendlier");
    message.focused = true;
    s.git.drafts.insert(target, message);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Repo(PathBuf);

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Repo {
        /// A work repo on `main` pushed to a bare `origin` beside it.
        fn new(name: &str) -> Repo {
            let root = std::env::temp_dir().join(format!("molly-git-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("work")).unwrap();
            let r = Repo(root);
            let origin = r.0.join("origin.git");
            r.git_in(&r.0, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.email", "molly@example.invalid"],
                &["config", "user.name", "Molly"],
                &["config", "commit.gpgsign", "false"],
                &["config", "core.hooksPath", "/dev/null"],
                &["remote", "add", "origin", origin.to_str().unwrap()],
            ] {
                r.run(args);
            }
            r.write("kept.txt", "one\n");
            r.run(&["add", "."]);
            r.run(&["commit", "-q", "-m", "start"]);
            r.run(&["push", "-q", "-u", "origin", "main"]);
            r
        }

        fn d(&self) -> String {
            self.0.join("work").to_string_lossy().into_owned()
        }

        fn git_in(&self, dir: &Path, args: &[&str]) -> String {
            let out = crate::desktop::command("git").args(args).current_dir(dir).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).into_owned()
        }

        fn run(&self, args: &[&str]) -> String {
            self.git_in(&self.0.join("work"), args)
        }

        fn write(&self, path: &str, body: &str) {
            std::fs::write(self.0.join("work").join(path), body).unwrap();
        }
    }

    proptest::proptest! {
        #[test]
        fn unsafe_checkouts_offer_no_action_and_dirty_work_comes_first(
            flags in 0u8..128, dirty in 0usize..3, ahead in 0u32..3, behind in 0u32..3
        ) {
            let status = GitStatus {
                branch: ["", "main", "feature", "master"][usize::from(flags & 3)].into(),
                in_progress: flags & 4 != 0, has_origin: flags & 8 != 0,
                upstream: (flags & 16 != 0).then(|| "origin/feature".into()),
                unique: flags & 32 != 0,
                pr: if flags & 64 != 0 { Pr::Open { url: "pr".into() } } else { Pr::None },
                dirty, ahead, behind, ..Default::default()
            };
            let next = next_step(&status);
            if status.in_progress || status.branch.is_empty() {
                assert_eq!(next, None);
            } else if dirty != 0 {
                assert_eq!(next, Some(Step::Commit));
            } else {
                match next {
                    Some(Step::Push) => assert!(status.can_push()),
                    Some(Step::Commit) => panic!("clean checkout"),
                    Some(Step::OpenPr(_) | Step::CreatePr) => {
                        assert_eq!(status.branch, "feature");
                        assert!(status.upstream.is_some() && ahead == 0);
                    }
                    None => {}
                }
            }
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_commit_can_be_cancelled_while_its_hook_runs() {
        use std::os::unix::fs::PermissionsExt;
        let r = Repo::new("cancel-commit");
        let hooks = r.0.join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("pre-commit");
        std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\nsleep 30\n", r.0.join("started").display())).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        r.run(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
        r.write("new.txt", "two\n");
        let head = r.run(&["rev-parse", "HEAD"]);
        let cancel = Cancel::default();
        let (dir, stop) = (r.d(), cancel.clone());
        let done = std::thread::spawn(move || commit(&dir, "Add a file", None, &stop));
        let until = Instant::now() + Duration::from_secs(10);
        while !r.0.join("started").exists() {
            assert!(Instant::now() < until, "the hook never ran");
            std::thread::sleep(Duration::from_millis(10));
        }
        cancel.cancel();
        assert!(done.join().unwrap().is_err());
        assert_eq!(r.run(&["rev-parse", "HEAD"]), head, "nothing was committed");
        // Git let go of its lock, so the next commit works.
        r.run(&["config", "core.hooksPath", "/dev/null"]);
        assert_eq!(commit(&r.d(), "Add a file", None, &Cancel::default()), Ok(1));
    }

    #[test]
    #[cfg(unix)]
    fn hooks_find_tools_on_the_login_path_when_molly_was_opened_from_finder() {
        use std::os::unix::fs::PermissionsExt;
        let r = Repo::new("login-path");
        // A tool only the login shell's PATH has, like husky's npx or git-lfs.
        let tools = r.0.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        let tool = tools.join("molly-hook-tool");
        std::fs::write(&tool, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let hooks = r.0.join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("pre-commit");
        std::fs::write(
            &hook,
            "#!/bin/sh\nmolly-hook-tool || { echo 'error: molly-hook-tool not found' >&2; exit 1; }\n",
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        r.run(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
        let finder = "/usr/bin:/bin";
        r.write("new.txt", "two\n");
        // Without the login shell's PATH the hook can't find its tool…
        let without =
            crate::agent::with_test_paths(None, finder, || commit(&r.d(), "Add a file", None, &Cancel::default()));
        assert!(without.is_err(), "the hook ran without its tool: {without:?}");
        // …with it, the commit goes through.
        let login = format!("{}:/usr/bin:/bin", tools.display());
        let with = crate::agent::with_test_paths(Some(&login), finder, || {
            commit(&r.d(), "Add a file", None, &Cancel::default())
        });
        assert_eq!(with, Ok(1));
        assert!(r.run(&["log", "-1", "--format=%s"]).contains("Add a file"));
    }

    /// Ticking some of the files takes those, even when one became a folder or a folder became one.
    #[test]
    fn a_commit_of_some_files_can_turn_a_file_into_a_folder() {
        for staged in [false, true] {
            let r = Repo::new(&format!("folder-{staged}"));
            let d = r.d();
            let dir = |name: &str| std::fs::create_dir(Path::new(&d).join(name)).unwrap();
            let gone = |name: &str| std::fs::remove_file(Path::new(&d).join(name)).unwrap();
            dir("was folder");
            for path in ["was file", "was folder/a.txt"] {
                r.write(path, "a\n");
            }
            r.run(&["add", "-A"]);
            r.run(&["commit", "-qm", "start"]);
            gone("was file");
            dir("was file");
            r.write("was file/b.txt", "b\n");
            gone("was folder/a.txt");
            std::fs::remove_dir(Path::new(&d).join("was folder")).unwrap();
            r.write("was folder", "b\n");
            r.write("kept.txt", "not yet\n");
            if staged {
                r.run(&["add", "-A"]);
            }
            let mut files = read_status(&d).unwrap().files;
            files.retain(|f| f.path != "kept.txt");
            let one =
                files.iter().find(|f| f.path == "was file" || f.old.as_deref() == Some("was file")).unwrap().clone();
            if one.path == "was file" {
                assert_eq!(
                    commit(&d, "one", Some(&[one]), &Cancel::default()),
                    Err("was file is a folder now. Tick the files in it too.".to_owned())
                );
            }
            assert_eq!(commit(&d, "some", Some(&files), &Cancel::default()), Ok(files.len()), "{files:?}");
            assert_eq!(r.run(&["ls-tree", "-r", "--name-only", "HEAD"]).trim(), "kept.txt\nwas file/b.txt\nwas folder");
            assert_eq!(
                read_status(&d).unwrap().files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
                ["kept.txt"]
            );
        }
    }

    /// Git crashes when a file gets shorter while it's read. That leaves no lock, and is tried again.
    #[cfg(unix)]
    #[test]
    fn a_commit_survives_git_crashing_on_a_file_that_is_written() {
        use std::os::unix::fs::PermissionsExt;
        let paths = std::env::var("PATH").unwrap();
        for (step, some) in [("add", false), ("update-index", true)] {
            for (crashes, done) in [(2, true), (9, false)] {
                let (r, tools) = (
                    Repo::new(&format!("crash-{step}-{crashes}")),
                    Repo::new(&format!("crash-tools-{step}-{crashes}")),
                );
                let d = r.d();
                r.write("kept.txt", "two\n");
                tools.write("git", &format!("#!/bin/sh\nn=$(cat '{0}/n')\nif [ \"$1\" = {step} ] && [ $n -gt 0 ]; then echo $((n - 1)) > '{0}/n'; : > .git/index.lock; kill -BUS $$; fi\nPATH='{paths}' exec git \"$@\"\n", tools.d()));
                tools.write("n", &crashes.to_string());
                std::fs::set_permissions(Path::new(&tools.d()).join("git"), std::fs::Permissions::from_mode(0o755))
                    .unwrap();
                let files = read_status(&d).unwrap().files;
                let made = crate::agent::with_test_paths(Some(&tools.d()), &paths, || {
                    commit(&d, "two", some.then_some(&files[..]), &Cancel::default())
                });
                assert_eq!(made, if done { Ok(1) } else { Err(CHANGING.to_owned()) }, "{step}");
                assert!(!Path::new(&d).join(".git/index.lock").exists(), "{step}");
                // Another program's lock is its own.
                if !done {
                    r.write(".git/index.lock", "");
                    let lock =
                        std::fs::File::options().write(true).open(Path::new(&d).join(".git/index.lock")).unwrap();
                    lock.set_modified(std::time::SystemTime::now() - Duration::from_secs(5)).unwrap();
                    assert!(
                        commit(&d, "two", None, &Cancel::default())
                            .unwrap_err()
                            .starts_with("Something else is using Git")
                    );
                    assert!(Path::new(&d).join(".git/index.lock").exists());
                }
            }
        }
    }

    /// A worktree an agent made in the folder, and a new repository, which Git won't add at all.
    #[test]
    fn a_commit_leaves_out_the_repositories_inside() {
        let r = Repo::new("inner");
        let d = r.d();
        r.run(&["worktree", "add", "-q", "-b", "agent", "trees/[agent]"]);
        r.run(&["init", "-q", "new one"]);
        r.write("new one/a.txt", "a\n");
        let st = read_status(&d).unwrap();
        assert_eq!((st.dirty, next_step(&st)), (0, None), "they are nothing to commit here");
        r.write("trees/notes.md", "a\n");
        r.write("kept.txt", "two\n");
        let sub = Path::new(&d).join("sub");
        std::fs::create_dir(&sub).unwrap();
        r.write("sub/b.txt", "b\n");
        assert_eq!(read_status(&d).unwrap().dirty, 3);
        assert_eq!(commit(sub.to_str().unwrap(), "Add notes", None, &Cancel::default()), Ok(3));
        assert_eq!(r.run(&["show", "--format=", "--name-only"]).trim(), "kept.txt\nsub/b.txt\ntrees/notes.md");
        assert_eq!(read_status(&d).unwrap().dirty, 0);
    }

    #[test]
    fn the_next_step_goes_commit_push_then_nothing_and_never_forces() {
        let r = Repo::new("steps");
        let d = r.d();
        assert_eq!(read_status(&d).and_then(|s| next_step(&s)), None, "a clean, pushed main has nothing to do");

        // A feature branch with a change: Commit, then Push (no upstream yet), then nothing
        // (gh never runs in tests, so there is no pull request action).
        r.run(&["switch", "-q", "-c", "feature"]);
        r.write("notes.md", "a\n");
        r.write("kept.txt", "two\n");
        let st = read_status(&d).unwrap();
        assert_eq!((st.dirty, st.branch.as_str(), next_step(&st)), (2, "feature", Some(Step::Commit)));
        assert_eq!(commit(&d, "Add notes", None, &Cancel::default()), Ok(2));
        assert_eq!(r.run(&["log", "-1", "--format=%s"]).trim(), "Add notes");
        let st = read_status(&d).unwrap();
        assert_eq!((st.upstream.as_deref(), next_step(&st)), (None, Some(Step::Push)));
        assert_eq!(push(&d, "feature").as_deref(), Ok("origin/feature"));
        let st = read_status(&d).unwrap();
        assert_eq!((st.upstream.as_deref(), st.ahead, st.unique), (Some("origin/feature"), 0, true));
        assert_eq!(next_step(&st), None);
        assert_eq!(commit(&d, "Again", None, &Cancel::default()), Err("Nothing to commit.".to_owned()));

        // Ahead of its upstream: Push again. A diverged remote is rejected, never forced.
        r.write("kept.txt", "three\n");
        commit(&d, "Three", None, &Cancel::default()).unwrap();
        assert_eq!(read_status(&d).map(|s| (s.ahead, next_step(&s))), Some((1, Some(Step::Push))));
        // Someone else pushes to the branch first.
        let wt = r.0.join("other");
        r.git_in(
            &r.0,
            &["clone", "-q", "-b", "feature", r.0.join("origin.git").to_str().unwrap(), wt.to_str().unwrap()],
        );
        std::fs::write(wt.join("theirs.txt"), "x\n").unwrap();
        for args in [
            &["add", "."][..],
            &[
                "-c",
                "user.email=o@example.invalid",
                "-c",
                "user.name=O",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "theirs",
            ],
            &["push", "-q"],
        ] {
            r.git_in(&wt, args);
        }
        r.run(&["fetch", "-q"]);
        assert!(push(&d, "feature").unwrap_err().starts_with("Push rejected"));

        // The pull request steps, read from what gh would say.
        let pushed = GitStatus {
            branch: "feature".into(),
            upstream: Some("origin/feature".into()),
            has_origin: true,
            unique: true,
            ..Default::default()
        };
        assert_eq!(next_step(&GitStatus { pr: Pr::None, ..pushed.clone() }), Some(Step::CreatePr));
        let url = "https://github.com/o/r/pull/12".to_owned();
        assert_eq!(
            next_step(&GitStatus { pr: Pr::Open { url: url.clone() }, ..pushed.clone() }),
            Some(Step::OpenPr(url.clone()))
        );
        assert_eq!(next_step(&GitStatus { pr: Pr::None, unique: false, ..pushed.clone() }), None);
        assert_eq!(next_step(&GitStatus { pr: Pr::None, branch: "main".into(), ..pushed }), None);
    }

    #[test]
    fn a_branch_made_from_main_is_pushed_under_its_own_name() {
        let r = Repo::new("follows");
        let d = r.d();
        let on_origin =
            |branch: &str| r.git_in(&r.0.join("origin.git"), &["log", "-1", "--format=%s", branch]).trim().to_owned();
        r.run(&["switch", "-q", "-c", "fix", "--track", "origin/main"]);
        r.write("kept.txt", "two\n");
        commit(&d, "Fix", None, &Cancel::default()).unwrap();
        let st = read_status(&d).unwrap();
        assert_eq!((st.upstream.as_deref(), next_step(&st)), (Some("origin/main"), Some(Step::Push)));
        assert_eq!(push(&d, "fix").as_deref(), Ok("origin/fix"));
        assert_eq!((on_origin("fix").as_str(), on_origin("main").as_str()), ("Fix", "start"));
        assert_eq!(read_status(&d).unwrap().upstream.as_deref(), Some("origin/fix"));
        // A pull request's commits stay off main, however Git is set up.
        r.run(&["switch", "-q", "-c", "more", "--track", "origin/main"]);
        r.write("kept.txt", "three\n");
        commit(&d, "More", None, &Cancel::default()).unwrap();
        r.run(&["config", "push.default", "upstream"]);
        assert_eq!(push_own(&d, "more").as_deref(), Ok("origin/more"));
        assert_eq!((on_origin("more").as_str(), on_origin("main").as_str()), ("More", "start"));
        r.write("kept.txt", "four\n");
        commit(&d, "Again", None, &Cancel::default()).unwrap();
        assert_eq!(push_own(&d, "more").as_deref(), Ok("origin/more"));
        assert_eq!(on_origin("more"), "Again");
        // Set up to push to a fork, the Push button does, and a pull request still comes from origin.
        let fork = r.0.join("fork.git");
        r.git_in(&r.0, &["init", "-q", "--bare", fork.to_str().unwrap()]);
        r.run(&["remote", "add", "fork", fork.to_str().unwrap()]);
        r.run(&["config", "remote.pushDefault", "fork"]);
        r.run(&["config", "--unset", "push.default"]);
        r.run(&["switch", "-q", "-c", "one", "--track", "origin/main"]);
        assert!(push(&d, "one").is_ok());
        assert!(r.git_in(&fork, &["branch", "--list", "one"]).contains("one"));
        assert_eq!(push_own(&d, "one").as_deref(), Ok("origin/one"));
        // Again, with more to send.
        r.write("kept.txt", "five\n");
        commit(&d, "One more", None, &Cancel::default()).unwrap();
        assert_eq!(push_own(&d, "one").as_deref(), Ok("origin/one"));
        assert_eq!(on_origin("one"), "One more");
    }

    #[test]
    fn a_remote_says_whose_it_is() {
        let r = Repo::new("owner");
        for (at, owner) in [
            ("https://github.com/sam/rocket.git", Some("sam")),
            ("https://me@github.com/sam/rocket", Some("sam")),
            ("git@github.com:sam/rocket.git", Some("sam")),
            ("ssh://git@ssh.github.com:443/sam/rocket.git", Some("sam")),
            ("github.com:sam/rocket.git", Some("sam")),
            ("work:sam/rocket.git", Some("sam")),
            ("/srv/sam/rocket.git", None),
            ("C:/sam/rocket.git", None),
            ("file:///srv/sam/rocket.git", None),
        ] {
            r.run(&["remote", "set-url", "origin", at]);
            let repo = owner.map(|owner| ("github.com".to_owned(), owner.to_owned(), "rocket".to_owned()));
            assert_eq!(repo_of(&r.d(), "origin"), repo, "{at}");
            assert_eq!(repo_of(&r.d(), at), repo, "{at}, without a name");
        }
    }

    /// Mid-merge with a conflict, and on a detached HEAD: no button, and commit refuses.
    #[test]
    fn a_commit_of_some_files_leaves_the_rest_as_they_were() {
        let r = Repo::new("some");
        let d = r.d();
        for (path, body) in [("gone.txt", "gone\n"), ("staged.txt", "one\n"), ("from.txt", "moved\nlines\nhere\n")] {
            r.write(path, body);
        }
        r.run(&["add", "."]);
        r.run(&["commit", "-qm", "files"]);
        r.write("kept.txt", "two\n");
        r.write("staged.txt", "staged\n");
        r.run(&["add", "staged.txt"]);
        r.write("odd [name].txt", "new\n");
        r.write("left.txt", "left\n");
        r.run(&["rm", "-q", "gone.txt"]);
        r.run(&["mv", "from.txt", "to.txt"]);
        let st = read_status(&d).unwrap();
        assert_eq!(st.dirty, 6);
        assert!(st.files.iter().any(|f| f.path == "to.txt" && f.old.as_deref() == Some("from.txt")));
        let take: Vec<DirtyFile> =
            st.files.into_iter().filter(|f| !matches!(f.path.as_str(), "staged.txt" | "left.txt")).collect();
        assert_eq!(commit(&d, "Some", Some(&take), &Cancel::default()), Ok(4));
        assert_eq!(r.run(&["status", "--porcelain"]), "M  staged.txt\n?? left.txt\n");
        assert_eq!(r.run(&["show", "--name-status", "--format=", "-M", "HEAD"]).lines().count(), 4);
        assert_eq!(commit(&d, "None", Some(&[]), &Cancel::default()), Err("Nothing to commit.".to_owned()));
    }

    #[test]
    fn a_file_unticked_stays_out() {
        let r = Repo::new("ticks");
        for path in ["a.txt", "b.txt", "c.txt"] {
            r.write(path, "new\n");
        }
        let mut s = crate::tests::hermetic();
        s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: r.d() });
        s.select_project(Some(1));
        s.refresh_git();
        s.git_step(&mut rune::Tx::default());
        s.git.drafts.insert(s.git_target().unwrap(), TextEdit::new("Two of them"));
        s.tick_commit(None);
        s.git_commit();
        assert!(s.writing_commit(), "nothing ticked, nothing committed");
        s.tick_commit(None);
        s.tick_commit(Some("b.txt"));
        s.git_commit();
        assert_eq!(r.run(&["show", "--name-only", "--format=%s", "HEAD"]), "Two of them\n\na.txt\nc.txt\n");
        assert_eq!(r.run(&["status", "--porcelain"]), "?? b.txt\n");
        assert!(s.git.left_out.is_empty(), "the next commit starts with everything");
    }

    #[test]
    fn a_merge_in_progress_or_a_detached_head_offers_nothing() {
        let r = Repo::new("merge");
        let d = r.d();
        r.run(&["switch", "-q", "-c", "other"]);
        r.write("kept.txt", "theirs\n");
        r.run(&["commit", "-q", "-am", "theirs"]);
        r.run(&["switch", "-q", "main"]);
        r.write("kept.txt", "ours\n");
        r.run(&["commit", "-q", "-am", "ours"]);
        let out = crate::desktop::command("git").args(["merge", "-q", "other"]).current_dir(&d).output().unwrap();
        assert!(!out.status.success(), "the merge conflicts");
        let st = read_status(&d).unwrap();
        assert!(st.in_progress && st.dirty > 0);
        assert_eq!(next_step(&st), None);
        assert_eq!(
            commit(&d, "Merge", None, &Cancel::default()),
            Err("Finish the merge or rebase in progress first.".to_owned())
        );
        assert!(Path::new(&d).join(".git/MERGE_HEAD").exists(), "the merge is left as it was");
        r.run(&["merge", "--abort"]);

        r.run(&["switch", "-q", "--detach", "HEAD"]);
        r.write("kept.txt", "loose\n");
        let st = read_status(&d).unwrap();
        assert!(!st.in_progress && st.dirty == 1 && st.branch.is_empty());
        assert_eq!(next_step(&st), None);
        assert_eq!(
            commit(&d, "Loose", None, &Cancel::default()),
            Err("You’re not on a branch. Switch to one, then try again.".to_owned())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_commit_that_fails_leaves_what_was_staged_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let r = Repo::new("staged");
        let d = r.d();
        let hooks = r.0.join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook = |script: &str| {
            std::fs::write(hooks.join("pre-commit"), format!("#!/bin/sh\n{script}\nexit 1\n")).unwrap();
            std::fs::set_permissions(hooks.join("pre-commit"), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        r.run(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
        // A version someone staged by hand, which only the index has.
        r.write("kept.txt", "staged\n");
        r.run(&["add", "kept.txt"]);
        r.write("kept.txt", "later\n");
        r.write("new.txt", "new\n");
        let before = r.run(&["status", "--porcelain"]);
        assert_eq!(before, "MM kept.txt\n?? new.txt\n");
        let all = [DirtyFile { path: "new.txt".into(), old: None }, DirtyFile { path: "kept.txt".into(), old: None }];
        hook("git status >/dev/null");
        for only in [None, Some(&all[..1]), Some(&all[..])] {
            assert!(commit(&d, "No", only, &Cancel::default()).is_err());
            assert_eq!(r.run(&["status", "--porcelain"]), before, "{only:?}");
            assert_eq!(r.run(&["show", ":kept.txt"]), "staged\n");
        }
        assert!(!r.0.join("work/.git/index.lock").exists());
        // Something else staged a file meanwhile: that stays.
        hook("echo theirs > theirs.txt; git add theirs.txt");
        assert!(commit(&d, "No", None, &Cancel::default()).is_err());
        assert!(r.run(&["diff", "--cached", "--name-only"]).contains("theirs.txt"));
    }

    /// Git stages what it can, then says it failed; Cancel can come as late.
    #[cfg(unix)]
    #[test]
    fn staging_that_stops_partway_leaves_what_was_staged_as_it_was() {
        let r = Repo::new("partway");
        let d = r.d();
        r.write("kept.txt", "staged\n");
        r.run(&["add", "kept.txt"]);
        r.write("kept.txt", "later\n");
        let before = r.run(&["status", "--porcelain"]);
        let mut was = None;
        let add = ["-c", "alias.half=!git add -A && exit 1", "half"];
        assert!(stage(&d, &add, None, &Cancel::default(), &mut was).is_err());
        assert_ne!(r.run(&["status", "--porcelain"]), before, "it did stage");
        was.take().unwrap().put_back();
        assert_eq!(r.run(&["status", "--porcelain"]), before);
        // While someone else holds the index, it's theirs.
        assert!(stage(&d, &add, None, &Cancel::default(), &mut was).is_err());
        r.write(".git/index.lock", "");
        was.take().unwrap().put_back();
        assert_eq!(r.run(&["show", ":kept.txt"]), "later\n");
        assert!(r.0.join("work/.git/index.lock").exists());
        let left = std::fs::read_dir(r.0.join("work/.git")).unwrap().flatten();
        assert!(!left.into_iter().any(|e| e.file_name().to_string_lossy().contains("molly")), "nothing of ours stays");
    }

    #[test]
    fn reading_status_does_not_refresh_the_git_index() {
        let r = Repo::new("status-index");
        r.run(&["config", "diff.autoRefreshIndex", "true"]);
        let dir = r.0.join("work");
        let index = dir.join(".git/index");
        let before = std::fs::read(&index).unwrap();
        std::fs::File::options()
            .write(true)
            .open(dir.join("kept.txt"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
            .unwrap();
        let st = read_status(&r.d()).unwrap();
        assert!(!st.in_progress && st.dirty == 0);
        assert!(before == std::fs::read(index).unwrap(), "reading status rewrote the index");
    }

    #[test]
    fn a_password_with_a_slash_in_it_is_never_shown() {
        for (said, shown) in [
            // As Git 2.43 says it, the second for someone whose name there is an email address.
            (
                "fatal: unable to access 'https://me:TOK/EN123@example.com/a/b/': URL rejected: Port number was not a decimal number between 0 and 65535",
                "fatal: unable to access 'https://example.com/a/b/': URL rejected: Port number was not a decimal number between 0 and 65535",
            ),
            ("'https://work.com:TOK/EN123@example.com/a/': no", "'https://example.com/a/': no"),
            ("https://me@work.com:TOK/EN123@example.com/a", "https://example.com/a"),
            ("https://me:TO@K/EN/123@example.com:8443/a", "https://example.com:8443/a"),
            ("https://me:/EN123@example.com/a", "https://example.com/a"),
            ("https://me:123@example.com/a", "https://example.com/a"),
            ("'https://me:+12/EN123@example.com/a/': no", "'https://example.com/a/': no"),
            ("'https://me:my TOK/EN 123@example.com/a/' not found", "'https://example.com/a/' not found"),
            ("'https://me:it's TOK/EN123@example.com/a/': no", "'https://example.com/a/': no"),
            ("'https://me:TOK' 1/EN123@example.com/a/': no", "'https://example.com/a/': no"),
            ("https://me:TOK@[/EN123@example.com/a", "https://example.com/a"),
            ("https://a.example/b,ssh://me:TOK/EN123@example.com", "https://a.example/b,ssh://example.com"),
        ] {
            assert_eq!(no_sign_in(said), shown);
        }
        assert_eq!(
            first_error("fatal: unable to access 'https://me:TOK/EN123@example.com/a/': URL rejected: Bad port"),
            "Unable to access 'https://example.com/a/': URL rejected: Bad port"
        );
    }

    #[test]
    fn a_token_after_an_address_is_never_shown() {
        for (said, shown) in [
            // Each as Git 2.43 says it.
            (
                "fatal: unable to access 'https://example.com/a/b?private_token=TOKEN123/': The requested URL returned error: 403",
                "fatal: unable to access 'https://example.com/a/b': The requested URL returned error: 403",
            ),
            (
                "fatal: repository 'https://example.com/a/b?private_token=TOKEN123/' not found",
                "fatal: repository 'https://example.com/a/b' not found",
            ),
            ("https://example.com/a?token=TOKEN123&next=https://b.example/c", "https://example.com/a"),
            (
                "https://example.com/a,https://me:TOK@b.example/c?token=TOKEN123.",
                "https://example.com/a,https://b.example/c.",
            ),
            (
                "remote: visit https://me:TOK/EN123@example.com/sso?ask=A1B2",
                "remote: visit https://example.com/sso?ask=A1B2",
            ),
            ("'https://example.com/a?token=TOK EN123': no", "'https://example.com/a': no"),
            ("'https://example.com/a/b#TOKEN123/': no", "'https://example.com/a/b': no"),
            ("Did you visit? https://example.com/a?token=TOKEN123", "Did you visit? https://example.com/a"),
        ] {
            assert_eq!(no_sign_in(said), shown);
        }
        assert_eq!(
            first_error("fatal: repository 'https://example.com/a/b?private_token=TOKEN123/' not found"),
            "Repository 'https://example.com/a/b' not found"
        );
    }

    #[test]
    fn ordinary_addresses_and_pages_to_visit_stay_whole() {
        for said in [
            "To access this repository, visit https://github.com/orgs/acme/sso?authorization_request=A1B2 and try again.",
            "remote: To create a merge request, visit:\nremote:   https://gitlab.com/a/b/-/merge_requests/new?source=fix",
            "https://example.com:8443/@scope/pkg@1.2.3 and http://localhost:3000/a@b",
            "To sign in, visit https://example.com/sso#ask=A1B2 now.",
            "'https://example.com/a' isn't me@example.com's, nor is 'https://example.com:8443/a@b'",
            "http://[::1]:8080/a@b and ssh://[2001:db8::1]/srv/b@2.git",
            "https://example.com/a/@me, file:///srv/b@2.git, C:\\work\\a@b and /srv/a@b",
            "git@example.com:a/b.git: is this right? me@example.com says so",
            "fatal: could not read Username for 'https://example.com:8443': terminal prompts disabled",
            "://",
        ] {
            assert_eq!(no_sign_in(said), said);
        }
    }

    #[test]
    fn git_errors_read_as_one_line() {
        assert_eq!(first_error("hint: x\nfatal: not a git repository\n"), "Not a git repository");
        assert_eq!(
            first_error(" ! [rejected] main -> main (fetch first)\nerror: failed to push"),
            "Push rejected: the remote has commits this branch doesn't."
        );
        assert_eq!(first_error(""), "Git stopped without saying why.");
        // Both as Git wrote them on a disk of 2 MB.
        assert_eq!(
            first_error("fatal: write error: No space left on device\nfatal: fetch-pack: invalid index-pack output"),
            "This computer’s disk is full. Make some room, then try again."
        );
        assert_eq!(
            first_error(
                "Preparing worktree (new branch 'wt')\nerror: unable to write file f3\nfatal: Could not reset index file to revision 'HEAD'."
            ),
            "Git couldn’t write every file. The disk may be full. Make some room, then try again."
        );
        let new_computer = "Author identity unknown\n\n*** Please tell me who you are.\n\nRun\n\n  git config --global user.email \"you@example.com\"\n\n\
            fatal: unable to auto-detect email address (got 'me@laptop.(none)')";
        assert!(first_error(new_computer).starts_with("Git needs your name and email first."));
        assert!(
            first_error("fatal: empty ident name (for <me@laptop>) not allowed")
                .starts_with("Git needs your name and email first.")
        );
        for (said, words) in [
            (
                "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
                "Git isn’t signed in to GitHub. In Terminal, run gh auth login, then try again.",
            ),
            (
                "remote: Invalid username or token.\nfatal: Authentication failed for 'https://me@git.example.com/a/b.git/'",
                "Git isn’t signed in to git.example.com.",
            ),
            (
                "git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.",
                "The SSH key on this computer wasn’t accepted. Add it to your account there, then try again.",
            ),
            (
                "fatal: unable to access 'https://github.com/a/b.git/': Could not resolve host: github.com",
                "You seem to be offline. Try again once you’re connected.",
            ),
            (
                "ssh: Could not resolve hostname github.com: Name or service not known",
                "You seem to be offline. Try again once you’re connected.",
            ),
            // Each as Git passes on what GitHub, or the project's own check, said.
            (
                "remote: error: GH006: Protected branch update failed for refs/heads/main.        \nremote: error: Changes must be made through a pull request.        \nTo https://github.com/a/b.git\n ! [remote rejected] main -> main (protected branch hook declined)\nerror: failed to push some refs to 'https://github.com/a/b.git'",
                "Changes must be made through a pull request.",
            ),
            (
                "remote: error: GH013: Repository rule violations found for refs/heads/main.        \nremote: Review all repository rules at https://github.com/a/b/rules?ref=refs%2Fheads%2Fmain        \nremote:         \nremote: - Cannot update this protected ref.        \nremote:         \nTo https://github.com/a/b.git\n ! [remote rejected] main -> main (push declined due to repository rule violations)\nerror: failed to push some refs to 'https://github.com/a/b.git'",
                "Cannot update this protected ref.",
            ),
            (
                "remote: error: Trace: 0123456789abcdef        \nremote: error: See https://gh.io/lfs for more information.        \nremote: error: File film.mov is 120.00 MB; this exceeds GitHub's file size limit of 100.00 MB        \nremote: error: GH001: Large files detected. You may want to try Git Large File Storage - https://git-lfs.github.com.        \nTo https://github.com/a/b.git\n ! [remote rejected] main -> main (pre-receive hook declined)\nerror: failed to push some refs to 'https://github.com/a/b.git'",
                "File film.mov is 120.00 MB; this exceeds GitHub's file size limit of 100.00 MB",
            ),
            (
                "remote: Resolving deltas: 100% (3/3), done.        \nremote: error: GH013: Repository rule violations found for refs/heads/fix.        \nremote:         \nremote: - GITHUB PUSH PROTECTION        \nremote:   —————————————————————————————————————————        \nremote:     Resolve the following violations before pushing again        \nremote:         \nremote:     - Push cannot contain secrets        \nTo https://github.com/a/b.git\n ! [remote rejected] fix -> fix (push declined due to repository rule violations)\nerror: failed to push some refs to 'https://github.com/a/b.git'",
                "Push cannot contain secrets",
            ),
            (
                "To /srv/b.git\n ! [remote rejected] fix -> fix (shallow update not allowed)\nerror: failed to push some refs to '/srv/b.git'",
                "Shallow update not allowed",
            ),
            ("2 tests failed\nerror: failed to push some refs to '/srv/b.git'", "2 tests failed"),
            (
                "Host key verification failed.\nfatal: Could not read from remote repository.",
                "SSH doesn’t know this server yet. In Terminal, run git fetch here and accept its key, then try again.",
            ),
            (
                "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nHost key verification failed.\nfatal: Could not read from remote repository.",
                "This server’s SSH key isn’t the one it had before, so someone could be posing as it. Ask whoever runs the server before you accept the new key.",
            ),
            (
                "@       WARNING: REVOKED HOST KEY DETECTED!               @\nHost key verification failed.\nfatal: Could not read from remote repository.",
                "This server’s SSH key is no longer trusted, so someone could be posing as it. Ask whoever runs the server before you connect again.",
            ),
            (
                "To /srv/b.git\n ! [remote failure] fix -> fix (remote failed to report status)\nerror: failed to push some refs to '/srv/b.git'",
                "Remote failed to report status",
            ),
            (
                "To ssh://example.com/srv/b.git\nTo fix this, run npm test\nerror: failed to push some refs to 'ssh://example.com/srv/b.git'",
                "To fix this, run npm test",
            ),
            ("error: failed to push some refs to '/srv/b.git'", "Failed to push some refs to '/srv/b.git'"),
            // What a check says of the address it was given, and what `set -x` in it does.
            (
                "Checks failed for ssh://me:TOKEN123@example.com/srv/b.git\nerror: failed to push some refs to 'ssh://example.com/srv/b.git'",
                "Checks failed for ssh://example.com/srv/b.git",
            ),
            (
                "+ test ssh://me:TOKEN123@example.com/srv/b.git = none\nerror: failed to push some refs to 'ssh://example.com/srv/b.git'",
                "+ test ssh://example.com/srv/b.git = none",
            ),
            (
                "https://TOKEN123@example.com/a https://me:TOK@EN123@example.com is wrong",
                "https://example.com/a https://example.com is wrong",
            ),
            (
                "remote: error: No pushes to ssh://me:TOKEN123@example.com here        \n ! [remote rejected] a -> a (https://me:TOKEN123@example.com)",
                "No pushes to ssh://example.com here",
            ),
            (
                "3 tests failed: connect to localhost: Connection refused\nerror: failed to push some refs to '/srv/b.git'",
                "3 tests failed: connect to localhost: Connection refused",
            ),
            (
                "ssh: connect to host github.com port 22: Connection timed out\nfatal: Could not read from remote repository.",
                "Can’t reach the server. Check your connection or VPN and try again.",
            ),
            (
                "fatal: unable to access 'https://github.com/a/b.git/': Failed to connect to github.com port 443 after 75002 ms: Couldn't connect to server",
                "Can’t reach the server. Check your connection or VPN and try again.",
            ),
            ("error: short read while indexing a.txt\nerror: unable to index file 'a.txt'", CHANGING),
            ("fatal: unable to stat 'a.txt': No such file or directory", CHANGING),
            (
                "error: open(\"a.txt\"): Permission denied\nerror: unable to index file 'a.txt'",
                "open(\"a.txt\"): Permission denied",
            ),
            (
                "fatal: Unable to create '/work/shop/.git/index.lock': File exists.\n\nAnother git process seems to be running in this repository",
                "Something else is using Git in this folder. Try again in a moment. If nothing is, delete /work/shop/.git/index.lock.",
            ),
        ] {
            assert_eq!(first_error(said), words);
        }
        assert_eq!(first_error("src/cart.ts:14: price needs a type\n2 problems"), "src/cart.ts:14: price needs a type");
        assert_eq!(first_error("index.js is not formatted"), "index.js is not formatted");
        assert_eq!(first_error("error: pathspec 'x.txt' did not match"), "Pathspec 'x.txt' did not match");
    }

    #[test]
    fn a_project_switch_during_commit_cannot_redirect_the_push() {
        let first = Repo::new("push-source");
        let other = Repo::new("push-other");
        first.write("one.txt", "first");
        other.write("two.txt", "other");
        commit(&other.d(), "Not part of this push", None, &Cancel::default()).unwrap();
        let mut s = crate::tests::hermetic();
        for (id, repo) in [(1, &first), (2, &other)] {
            s.projects.push(crate::state::Project { id, name: format!("project-{id}"), path: repo.d() });
        }
        s.select_project(Some(1));
        s.refresh_git();
        s.git.writing = s.git_target();
        s.settings.push_after_commit = true;
        s.git.drafts.insert(s.git_target().unwrap(), TextEdit::new("First only"));
        s.defer_jobs();
        s.git_commit();
        s.active_project = Some(2);
        s.git.status = Some((other.d(), read_status(&other.d()).unwrap()));
        s.finish_first_job();
        s.finish_jobs();
        assert_eq!(first.run(&["log", "-1", "--format=%s", "origin/main"]).trim(), "First only");
        assert_eq!(other.run(&["log", "-1", "--format=%s", "origin/main"]).trim(), "start");
        assert!(push(&other.d(), "different").is_err());
    }

    #[test]
    fn the_message_commits_on_enter_and_the_button_moves_on_to_push() {
        use rune::{Env, Key, KeyEvent, Runtime};
        let r = Repo::new("app");
        let mut s = crate::tests::hermetic();
        s.projects.push(crate::state::Project { id: 1, name: "fixture".into(), path: r.d() });
        s.select_project(Some(1));
        s.rail.toggle();
        s.rail_tab = crate::state::RailTab::Changes;
        let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
        rt.frame(0.0);
        let click = |rt: &mut Runtime<Molly>, key: &str| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} should be on screen"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
        };
        let press = |rt: &mut Runtime<Molly>, key: Key| {
            rt.key(KeyEvent { key, mods: Default::default() });
            rt.frame(0.0);
        };
        assert!(rt.find(BUTTON_KEY).is_none(), "nothing to do: no button");

        r.write("notes.md", "a\n");
        rt.state.refresh_rail_diff();
        rt.invalidate();
        rt.frame(0.0);
        assert_eq!(rt.state.git_status().and_then(next_step), Some(Step::Commit));

        // Commit puts the message in the head, focused, over code that stays in reach; Esc puts it away.
        let button = |rt: &Runtime<Molly>| {
            rt.elements().into_iter().find(|e| e.key.as_deref() == Some(BUTTON_KEY)).expect("the button shows").rect
        };
        let was = button(&rt);
        click(&mut rt, BUTTON_KEY);
        assert!(rt.state.writing_commit() && rt.state.overlay.is_none());
        rt.frame(0.0);
        assert_eq!(button(&rt), was, "the button stays where it was pressed");
        let els = rt.elements();
        let field = els.iter().find(|e| e.key.as_deref() == Some(MESSAGE_KEY)).expect("the message field shows").rect;
        let focused = els.iter().find(|e| e.focused).expect("something has focus").rect;
        let inside =
            focused[0] >= field[0] && focused[1] >= field[1] && focused[0] + focused[2] <= field[0] + field[2] + 0.5;
        assert!(inside, "the message field has focus: {focused:?} in {field:?}");
        press(&mut rt, Key::Escape);
        assert!(!rt.state.writing_commit());

        // With nothing written, the button asks the agent for the words, and they wait to be read.
        rt.state.git.test_answer = Some(Ok("\"Add notes.\"\n".into()));
        rt.poll = Some(|s, _, tx| crate::second_press::tick(s, tx));
        rt.frame(0.5);
        let (x, y) = rt.find(BUTTON_KEY).unwrap();
        for _ in 0..2 {
            rt.pointer_down(x, y);
            for _ in 0..5 {
                rt.frame(1.0 / 60.0);
            }
            rt.pointer_up(x, y);
            for _ in 0..5 {
                rt.frame(1.0 / 60.0);
            }
        }
        assert!(rt.state.writing_commit());
        assert!(
            rt.state.git_target().is_some_and(|target| rt.state.message_is_empty(&target)),
            "a double click only opens it"
        );
        rt.frame(0.5);
        rt.frame(0.5);
        // What follows presses faster than a hand.
        rt.poll = None;
        click(&mut rt, BUTTON_KEY);
        rt.frame(0.0);
        let target = rt.state.git_target().unwrap();
        assert_eq!(rt.state.git.drafts[&target].text, "Add notes");
        let tip = |rt: &Runtime<Molly>| {
            rt.elements().into_iter().find(|e| e.key.as_deref() == Some(BUTTON_KEY)).unwrap().help
        };
        assert_eq!(tip(&rt).as_deref(), Some("To main"), "it commits now");
        assert!(rt.state.writing_commit() && rt.state.git.asking.is_none() && rt.state.git.busy.is_none());
        // One that can't be written says why, and leaves the field to write in.
        rt.state.git.drafts.clear();
        rt.state.git.test_answer = Some(Err("Sign in to Claude first.".into()));
        rt.invalidate();
        rt.frame(0.0);
        assert_eq!(tip(&rt), None, "writing a message goes to no branch");
        click(&mut rt, BUTTON_KEY);
        assert_eq!(
            rt.state.git.failed.as_ref().unwrap().1,
            "The message couldn’t be written. Sign in to Claude first."
        );
        assert!(rt.state.writing_commit());
        rt.state.git.test_answer = None;
        rt.state.stop_commit();
        rt.invalidate();
        rt.frame(0.0);

        // Enter with no message and no agent to ask says so and commits nothing.
        click(&mut rt, BUTTON_KEY);
        rt.frame(0.0);
        press(&mut rt, Key::Enter);
        assert!(rt.state.git.needs_message && rt.state.writing_commit());

        // Typed, Enter commits: the button says so, Changes refreshed, and then it pushes.
        press(&mut rt, Key::Text("Add notes".into()));
        press(&mut rt, Key::Enter);
        assert!(!rt.state.writing_commit());
        assert_eq!(r.run(&["log", "-1", "--format=%s"]).trim(), "Add notes");
        assert_eq!((rt.state.said.take().as_deref(), rt.state.git.done), (Some("Committed 1 file"), "Committed"));
        assert!(rt.state.toast.is_none());
        rt.state.morphs.take_back();
        rt.invalidate();
        rt.frame(0.0);
        assert!(rt.state.rail_diffs.files().is_empty());
        assert_eq!(rt.state.git_status().and_then(next_step), Some(Step::Push));
        assert_eq!(rt.state.just_committed(), Some(("Add notes", false)));
        assert!(rt.find("changes-committed").is_some(), "what was committed shows where the changes were");

        click(&mut rt, BUTTON_KEY);
        assert_eq!(rt.state.said.take().as_deref(), Some("Pushed to origin/main"));
        rt.state.morphs.take_back();
        assert_eq!(rt.state.git_status().map(|s| s.ahead), Some(0));
        assert_eq!(rt.state.just_committed(), Some(("Add notes", true)));
        rt.invalidate();
        rt.frame(0.0);
        assert!(rt.find(BUTTON_KEY).is_none(), "pushed main: nothing left to do");

        // With that chosen beside the files, the same button does both, and keeps the choice.
        r.write("kept.txt", "two\n");
        rt.state.refresh_rail_diff();
        assert_eq!(rt.state.just_committed(), None, "something new changed");
        rt.invalidate();
        rt.frame(0.0);
        click(&mut rt, BUTTON_KEY);
        let target = rt.state.git_target().unwrap();
        rt.state.git.drafts.insert(target, TextEdit::new("Edit kept"));
        rt.invalidate();
        rt.frame(0.0);
        click(&mut rt, WHICH_KEY);
        click(&mut rt, "git-commit-push");
        press(&mut rt, Key::Escape);
        assert!(rt.state.overlay.is_none() && rt.state.writing_commit(), "the message is still there");
        press(&mut rt, Key::Enter);
        assert!(rt.state.settings.push_after_commit);
        assert_eq!(rt.state.said.as_deref(), Some("Pushed to origin/main"));
        assert_eq!(
            r.git_in(&r.0, &["--git-dir", "origin.git", "log", "-1", "--format=%s", "main"]).trim(),
            "Edit kept"
        );

        // A push with nowhere to go says why under the button, which is still there to try again.
        rt.state.morphs.take_back();
        r.write("kept.txt", "three\n");
        r.run(&["commit", "-qam", "Edit it again"]);
        let (there, away) = (r.0.join("origin.git"), r.0.join("away.git"));
        std::fs::rename(&there, &away).unwrap();
        rt.state.refresh_rail_diff();
        rt.invalidate();
        rt.frame(0.0);
        click(&mut rt, BUTTON_KEY);
        assert!(rt.state.said.as_deref().is_some_and(|said| said.starts_with("Push failed. ")), "{:?}", rt.state.said);
        assert!(rt.state.toast.is_none() && rt.find("git-failed").is_some());
        assert_eq!(rt.state.git_status().and_then(next_step), Some(Step::Push));
        std::fs::rename(&away, &there).unwrap();
        click(&mut rt, BUTTON_KEY);
        assert_eq!(rt.state.said.as_deref(), Some("Pushed to origin/main"));
        rt.frame(0.0);
        assert!(rt.find("git-failed").is_none());
    }

    #[test]
    fn the_next_step_is_known_before_git_is_read_again() {
        let file = |path: &str| DirtyFile { path: path.into(), old: None };
        let changed = GitStatus {
            dirty: 2,
            files: vec![file("a"), file("b")],
            branch: "feature".into(),
            upstream: Some("origin/feature".into()),
            has_origin: true,
            default_branch: Some("main".into()),
            pr: Pr::None,
            ..Default::default()
        };
        let mut some = changed.clone();
        some.committed(Some(&[file("a")]));
        assert_eq!((some.dirty, next_step(&some)), (1, Some(Step::Commit)), "what was left out is still to commit");
        let mut all = changed;
        all.committed(None);
        assert_eq!(next_step(&all), Some(Step::Push));
        all.pushed();
        assert_eq!(next_step(&all), Some(Step::CreatePr));
    }
}
