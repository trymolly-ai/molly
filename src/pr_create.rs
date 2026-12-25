//! Making a pull request from the work in a folder, in one step: a branch when the work is still
//! on the main one, a commit of what's changed, a push, and the pull request itself. The dialog
//! (`overlays/pr_create.rs`) says what will happen before anything does, and a step that fails
//! leaves the ones before it done, so trying again picks up from there.

use std::collections::HashMap;

use rune::TextEdit;

use crate::git_actions::{self, Pr, git};
use crate::git_process::Cancel;
use crate::pull_requests::{NOT_STARTED, PrError, classify, gh_binary, run_gh};
use crate::state::{Molly, Overlay, Route};
use crate::thread::LinkKind;

/// The dialog's title field.
pub const TITLE_KEY: &str = "pr-create-title";

/// A folder's work, as a pull request would take it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Work {
    pub branch: String,
    /// The branch it asks to merge into: the repository's main one.
    pub base: String,
    /// Who has that repository, when GitHub said. Work pushed to someone's fork comes from there.
    pub owner: String,
    /// Changed files that aren't committed yet.
    pub changed: usize,
    /// Commits the base doesn't have, newest first: the first line and the rest.
    pub commits: Vec<(String, String)>,
}

impl Work {
    /// The work is on the branch it would merge into, so it needs one of its own.
    pub fn needs_branch(&self) -> bool {
        self.branch == self.base
    }

    /// What creating the pull request does first, in a few words.
    pub fn plan(&self) -> String {
        let to = if self.needs_branch() { "a new branch" } else { self.branch.as_str() };
        let commits = git_actions::plural(self.commits.len(), "commit");
        match self.changed {
            0 if self.needs_branch() => format!("Puts {commits} on {to}"),
            // Molly named that branch itself, so its name says nothing.
            0 if self.branch.starts_with("molly/") => commits,
            0 => format!("{commits} from {to}"),
            n if self.branch.starts_with("molly/") => format!("Commits {}", git_actions::plural(n, "file")),
            n => format!("Commits {} to {to}", git_actions::plural(n, "file")),
        }
    }

    /// A title and description to start from. `chat` names the chat that did the work.
    fn words(&self, chat: Option<&str>) -> (String, String) {
        if let [(subject, body)] = &self.commits[..] {
            return (subject.clone(), body.clone());
        }
        let list = self.commits.iter().rev().map(|(subject, _)| format!("- {subject}")).collect::<Vec<_>>().join("\n");
        let title = chat
            .map(str::to_owned)
            .or_else(|| self.commits.last().map(|(subject, _)| subject.clone()))
            .unwrap_or_default();
        (title.trim_end_matches('…').trim().to_owned(), list)
    }
}

/// What the dialog has to say about the folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Found {
    #[default]
    Reading,
    Work(Work),
    /// Nothing differs from the main branch.
    Nothing,
    /// The branch has a pull request already, by its address.
    Already(String),
    Refused(PrError),
}

#[derive(Default)]
pub struct PrCreate {
    /// The folders to look in. The first with work to propose is the one.
    dirs: Vec<String>,
    /// The folder the dialog is for.
    pub dir: Option<String>,
    pub found: Found,
    pub title: TextEdit,
    pub body: TextEdit,
    /// The folder and branch those words are about, and what they started as.
    about: Option<(String, String)>,
    offered: (String, String),
    /// Words written about other work, by its folder and branch, until it's their turn again.
    kept: HashMap<(String, String), (TextEdit, TextEdit)>,
    /// Create was pressed without a title.
    pub needs_title: bool,
    /// It's created as a draft, which ⌘K offers.
    pub draft: bool,
    pub busy: bool,
    pub error: Option<String>,
    /// The newest read; an older one that lands late is dropped.
    req: u64,
    /// The folders last seen to have work to send, by the branch it's on: what the page offers.
    pub(crate) waiting: HashMap<String, String>,
}

/// The branch in `dir` that holds something no pull request could have yet: changed files, or commits
/// its main branch on GitHub doesn't have, as last fetched. Asks only Git, and runs on a worker thread.
fn waiting(dir: &str) -> Option<String> {
    let branch = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).filter(|_| !git_actions::in_progress(dir))?;
    git(dir, &["remote", "get-url", "origin"])?;
    let changed = git(dir, &["status", "--porcelain"]).is_some_and(|files| !files.is_empty());
    let base = git(dir, &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"]).or_else(|| {
        ["origin/main", "origin/master"]
            .into_iter()
            .find(|name| git(dir, &["rev-parse", "-q", "--verify", name]).is_some())
            .map(str::to_owned)
    });
    let ahead =
        || base.and_then(|base| git(dir, &["rev-list", "--count", &format!("{base}..HEAD")])).is_some_and(|n| n != "0");
    (changed || ahead()).then_some(branch)
}

/// Reads what a pull request from `dir` would hold. Runs on a worker thread.
fn look(dir: &str) -> Found {
    let refuse = |why: &str| Found::Refused(PrError::Failed(why.to_owned()));
    let Some(gh) = gh_binary() else { return Found::Refused(PrError::GhMissing) };
    let Some(st) = git_actions::read_status(dir) else { return Found::Refused(PrError::NotGitHub) };
    if st.in_progress {
        return refuse("Finish the merge or rebase in progress first.");
    }
    if st.branch.is_empty() {
        return refuse("You’re not on a branch. Switch to one, then try again.");
    }
    let about = match run_gh(&gh, &["repo", "view", "--json", "defaultBranchRef,owner"], dir) {
        Ok((Some(0), out, _)) => serde_json::from_str::<serde_json::Value>(&out).unwrap_or_default(),
        Ok((code, _, err)) => return Found::Refused(classify(code, &err)),
        Err(e) => return refuse(&e.to_string()),
    };
    let base = about["defaultBranchRef"]["name"].as_str().filter(|name| !name.is_empty()).map(str::to_owned);
    let owner = about["owner"]["login"].as_str().unwrap_or_default().to_owned();
    let Some(base) = base else {
        return refuse("This repository is empty on GitHub. Push its first commit, then try again.");
    };
    if st.branch != base && st.upstream.is_some() {
        let pr = if st.pr == Pr::Unavailable { git_actions::read_pr(dir) } else { st.pr };
        if let Pr::Open { url } = pr {
            return Found::Already(url);
        }
    }
    let commits = git(dir, &["log", "-z", "--format=%s%n%b", &format!("origin/{base}..HEAD")]).unwrap_or_default();
    let commits: Vec<_> = commits
        .split('\0')
        .filter(|c| !c.trim().is_empty())
        .map(|c| {
            c.split_once('\n')
                .map_or((c.to_owned(), String::new()), |(subject, body)| (subject.to_owned(), body.trim().to_owned()))
        })
        .collect();
    if st.dirty == 0 && commits.is_empty() {
        return Found::Nothing;
    }
    Found::Work(Work { branch: st.branch, base, owner, changed: st.dirty, commits })
}

/// A branch name from a title that neither this folder nor GitHub, as last fetched, has yet.
fn free_branch(dir: &str, title: &str) -> String {
    let slug = crate::agent::slug(title);
    // Under any remote, since it can go to a fork.
    let taken = |name: &str| {
        let (here, there) = (format!("refs/heads/{name}"), format!("refs/remotes/*/{name}"));
        git(dir, &["for-each-ref", "--count=1", "--format=%(refname)", &here, &there]).is_some_and(|at| !at.is_empty())
    };
    std::iter::once(slug.clone()).chain((2..).map(|n| format!("{slug}-{n}"))).find(|name| !taken(name)).unwrap_or(slug)
}

/// Does what [`Work::plan`] says and returns the pull request's address. Runs on a worker thread.
fn create(dir: &str, work: &Work, title: &str, body: &str, draft: bool) -> Result<String, String> {
    let gh = gh_binary().ok_or("GitHub CLI isn’t installed.")?;
    let on = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok_or("You’re not on a branch. Switch to one, then try again.")?;
    if on != work.branch {
        return Err(format!("The branch changed to {on}. Close this and open it again to see what it holds."));
    }
    let branch = if work.needs_branch() {
        let branch = free_branch(dir, title);
        // What isn't committed comes along.
        git_actions::run(dir, &["checkout", "-q", "-b", &branch, "--no-track"])?;
        branch
    } else {
        on
    };
    if git_actions::read_status(dir).is_some_and(|st| st.dirty > 0) {
        git_actions::commit(dir, title, None, &Cancel::default())?;
    }
    let to = git_actions::push_own(dir, &branch)?;
    // GitHub looks for the branch in the repository it asks to merge into, unless told whose it is.
    let elsewhere = to
        .strip_suffix(&format!("/{branch}"))
        .and_then(|remote| git_actions::repo_of(dir, remote))
        .filter(|(_, owner, _)| !work.owner.is_empty() && !owner.eq_ignore_ascii_case(&work.owner))
        .map(|(host, owner, name)| {
            // An address from before the repository moved still works, under its old owner's name.
            let args = ["repo", "view", &format!("{host}/{owner}/{name}"), "--json", "owner", "--jq", ".owner.login"];
            match run_gh(&gh, &args, dir) {
                Ok((Some(0), now, _)) if !now.trim().is_empty() => now.trim().to_owned(),
                _ => owner,
            }
        })
        .filter(|owner| !owner.eq_ignore_ascii_case(&work.owner));
    let head = elsewhere.map_or_else(|| branch.clone(), |owner| format!("{owner}:{branch}"));
    let mut args = vec!["pr", "create", "--title", title, "--body", body, "--base", &work.base, "--head", &head];
    if draft {
        args.push("--draft");
    }
    let (code, out, err) = run_gh(&gh, &args, dir).map_err(|e| e.to_string())?;
    if code != Some(0) {
        return Err(match classify(code, &err) {
            PrError::Failed(_) => git_actions::first_error(&err),
            other => other.why(),
        });
    }
    out.lines()
        .map(str::trim)
        .rev()
        .find(|l| l.starts_with("https://"))
        .map(str::to_owned)
        .ok_or_else(|| "GitHub didn’t say where the pull request is. Refresh the list to see it.".to_owned())
}

impl PrCreate {
    /// Puts away what was written about one folder's work and takes out what was written about the
    /// `work` in another, by its folder and branch.
    fn turn_to(&mut self, work: Option<(String, String)>) {
        // Creating one can put the work on a branch of its own, and the words go along. Written
        // before the folder was known, they're about the one that is found, unless it has its own.
        let along = match (&self.about, &work) {
            (Some((was, _)), Some((dir, _))) => was == dir,
            (None, Some(work)) => !self.kept.contains_key(work),
            (_, None) => false,
        };
        if along {
            self.about = work;
            return;
        }
        let words = (std::mem::take(&mut self.title), std::mem::take(&mut self.body));
        let written = (words.0.text.as_str(), words.1.text.as_str()) != (&self.offered.0, &self.offered.1);
        if let Some(about) = self.about.take().filter(|_| written) {
            self.kept.insert(about, words);
        }
        self.offered = Default::default();
        (self.title, self.body) = work.as_ref().and_then(|work| self.kept.remove(work)).unwrap_or_default();
        self.about = work;
    }
}

impl Molly {
    /// The folders a pull request could come from: the one on screen, and on the Pull requests page the
    /// project's own, since work outside the last chat's folder counts there too.
    fn pr_folders(&self) -> Vec<String> {
        let home = self.current_project().map(|p| p.path.clone()).filter(|_| self.route == Route::PullRequests);
        let mut dirs: Vec<String> = self.workspace_root().into_iter().chain(home).collect();
        dirs.dedup();
        dirs
    }

    /// Looks for work to send, so the page offers to create a pull request only when there is some.
    pub(crate) fn look_for_pr_work(&mut self) {
        let dirs = self.pr_folders();
        self.try_spawn_job(move || {
            let found: Vec<_> = dirs
                .into_iter()
                .map(|dir| {
                    let on = waiting(&dir);
                    (dir, on)
                })
                .collect();
            Box::new(move |s: &mut Molly| {
                for (dir, on) in found {
                    match on {
                        Some(branch) => s.pr_create.waiting.insert(dir, branch),
                        None => s.pr_create.waiting.remove(&dir),
                    };
                }
            })
        });
    }

    /// Whether there's work to send that no listed pull request has already.
    pub fn pr_work_waits(&self) -> bool {
        let listed =
            |branch: &str| matches!(self.pr_listing(), Some(Ok(rows)) if rows.iter().any(|pr| pr.branch == branch));
        self.pr_folders().iter().any(|dir| self.pr_create.waiting.get(dir).is_some_and(|branch| !listed(branch)))
    }

    /// Opens the dialog for the folder on screen. Words typed for the same folder are still there.
    pub fn open_pr_create(&mut self, draft: bool) {
        let dirs = self.pr_folders();
        if dirs.is_empty() {
            return self.notify("Open a project folder first.");
        }
        if self.pr_create.busy {
            self.overlay = Some(Overlay::CreatePr);
            return;
        }
        if self.pr_create.dirs != dirs {
            let mut was = std::mem::take(&mut self.pr_create);
            was.turn_to(None);
            self.pr_create =
                PrCreate { req: was.req, dirs, waiting: was.waiting, kept: was.kept, ..Default::default() };
        }
        self.pr_create.error = None;
        self.pr_create.draft = draft;
        self.overlay = Some(Overlay::CreatePr);
        self.read_pr_create();
    }

    /// Looks at the folder again.
    pub fn read_pr_create(&mut self) {
        let dirs = self.pr_create.dirs.clone();
        self.pr_create.found = Found::Reading;
        self.pr_create.req += 1;
        let req = self.pr_create.req;
        let started = self.try_spawn_job(move || {
            let mut found: Vec<_> = Vec::new();
            for dir in dirs {
                let here = look(&dir);
                let work = matches!(here, Found::Work(_));
                found.push((dir, here));
                if work {
                    let last = found.len() - 1;
                    found.swap(0, last);
                    break;
                }
            }
            let (dir, found) = found.into_iter().next().unzip();
            Box::new(move |s: &mut Molly| s.land_pr_create(req, dir, found.unwrap_or_default()))
        });
        if !started {
            self.land_pr_create(req, None, Found::Refused(PrError::Failed(NOT_STARTED.into())));
        }
    }

    fn land_pr_create(&mut self, req: u64, dir: Option<String>, found: Found) {
        if self.pr_create.req != req {
            return;
        }
        // Words written about one folder's work aren't about another's. A look that found no work, as
        // when GitHub can't be reached, leaves them where they are.
        if let (Found::Work(work), Some(dir)) = (&found, &dir) {
            self.pr_create.turn_to(Some((dir.clone(), work.branch.clone())));
        }
        self.pr_create.dir = dir;
        if let Found::Work(work) = &found {
            let chat = self.current_thread().filter(|t| t.cwd == self.pr_create.dir).map(|t| t.title.clone());
            let (title, body) = work.words(chat.as_deref());
            let c = &mut self.pr_create;
            if c.title.text.trim().is_empty() && c.body.text.trim().is_empty() {
                c.title = TextEdit::new(title.as_str());
                c.body = TextEdit::new(body.as_str());
                c.offered = (title, body);
            }
        }
        // Return goes on from wherever the dialog has got to.
        if self.overlay == Some(Overlay::CreatePr) {
            self.pending_focus = match &found {
                Found::Work(_) => Some(TITLE_KEY),
                Found::Nothing => Some("pr-create-chat"),
                Found::Already(_) => Some("pr-create-see"),
                Found::Refused(PrError::GhMissing) => Some("pr-create-install"),
                Found::Refused(PrError::SignedOut) => Some("pr-create-sign-in"),
                Found::Refused(PrError::Failed(_)) => Some("pr-create-again"),
                Found::Refused(PrError::NotGitHub) => Some("pr-create-put"),
                Found::Reading => self.pending_focus,
            };
        }
        self.pr_create.found = found;
    }

    /// Creates the pull request, then shows it.
    pub fn create_pr(&mut self) {
        let c = &mut self.pr_create;
        let (Some(dir), Found::Work(work)) = (c.dir.clone(), c.found.clone()) else { return };
        if c.busy || self.git.busy.is_some() {
            return;
        }
        let draft = c.draft;
        let (title, body) = (c.title.text.trim().to_owned(), c.body.text.trim().to_owned());
        if title.is_empty() {
            c.needs_title = true;
            self.pending_focus = Some(TITLE_KEY);
            return;
        }
        c.busy = true;
        c.error = None;
        self.git.busy = Some(git_actions::Busy::Creating);
        let folder = dir.clone();
        let started = self.try_spawn_job(move || {
            let done = create(&folder, &work, &title, &body, draft);
            // It can be on a branch of its own by now, also when a later step failed.
            let on = git(&folder, &["symbolic-ref", "--short", "-q", "HEAD"]);
            Box::new(move |s: &mut Molly| {
                if let (Some((at, branch)), Some(on)) = (&mut s.pr_create.about, on)
                    && *at == folder
                {
                    *branch = on;
                }
                s.pr_created(&folder, done);
            })
        });
        if !started {
            self.pr_created(&dir, Err(NOT_STARTED.into()));
        }
    }

    fn pr_created(&mut self, dir: &str, done: Result<String, String>) {
        self.git.busy = None;
        self.pr_create.busy = false;
        self.refresh_rail_diff();
        let watched = self.overlay == Some(Overlay::CreatePr);
        let here =
            self.workspace_root().as_deref() == Some(dir) || self.current_project().is_some_and(|p| p.path == dir);
        match done {
            Ok(url) => {
                let kept = std::mem::take(&mut self.pr_create.kept);
                self.pr_create = PrCreate { req: self.pr_create.req, kept, ..Default::default() };
                let Some((repo, number, kind)) = crate::links::parse(&url) else { return self.open_link_later(url) };
                // The chat that did the work shows how the checks go.
                if let Some(t) =
                    self.threads.iter_mut().find(|t| t.cwd.as_deref() == Some(dir) && Some(t.id) == self.active_thread)
                    && !t.links.iter().any(|l| l.kind == LinkKind::PullRequest && l.repo == repo && l.number == number)
                {
                    t.links.push(crate::links::placeholder(kind, &repo, number, &url));
                    self.links_at = 0;
                }
                if watched && here {
                    self.say(format!("Created pull request #{number}"));
                    self.open_pr(number);
                } else {
                    self.notify(format!("Created pull request #{number}."));
                }
                if let Some(key) = self.pr_key() {
                    self.reread_pull_requests(key);
                }
                self.look_for_pr_work();
            }
            Err(why) => {
                if !watched {
                    self.notify(format!("Couldn’t create the pull request. {why}"));
                }
                self.pr_create.error = Some(why);
                // The branch, the commit or the push may be done already.
                self.read_pr_create();
            }
        }
    }
}

/// The dialog with work to propose, or `found` instead. Fixture scenes only; never default state.
pub fn scene(s: &mut Molly, found: Option<Found>) {
    crate::pull_requests::scene(s, false);
    s.pr_create.dir = s.workspace_root();
    s.pr_create.dirs.extend(s.workspace_root());
    s.pr_create.waiting.extend(s.workspace_root().map(|dir| (dir, "main".into())));
    s.pr_create.found = found.unwrap_or_else(|| {
        Found::Work(Work { branch: "main".into(), base: "main".into(), changed: 3, ..Default::default() })
    });
    if matches!(s.pr_create.found, Found::Work(_)) {
        s.pr_create.title = TextEdit::new("Retry a failed download three times");
        s.pr_create.title.focused = true;
        s.pr_create.body = TextEdit::new(
            "A dropped connection used to lose the whole sync. Now each download is tried again, waiting a little longer each time.",
        );
    }
    s.overlay = Some(Overlay::CreatePr);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(branch: &str, changed: usize, commits: &[&str]) -> Work {
        Work {
            branch: branch.into(),
            base: "main".into(),
            owner: "acme".into(),
            changed,
            commits: commits.iter().map(|c| ((*c).to_owned(), String::new())).collect(),
        }
    }

    #[test]
    fn the_plan_says_what_will_happen() {
        assert_eq!(work("main", 1, &[]).plan(), "Commits 1 file to a new branch");
        assert_eq!(work("molly/retry-1", 0, &["Retry"]).plan(), "1 commit", "a name nobody chose");
        assert_eq!(work("molly/retry-1", 2, &["Retry"]).plan(), "Commits 2 files");
        assert_eq!(work("main", 0, &["One", "Two"]).plan(), "Puts 2 commits on a new branch");
        assert_eq!(work("fix", 0, &["One"]).plan(), "1 commit from fix");
        assert_eq!(work("fix", 3, &["One"]).plan(), "Commits 3 files to fix");
    }

    #[test]
    fn the_first_words_come_from_the_commits_or_the_chat() {
        let mut one = work("fix", 0, &["Retry downloads"]);
        one.commits[0].1 = "They used to fail.".into();
        assert_eq!(one.words(Some("Chat")), ("Retry downloads".into(), "They used to fail.".into()));
        assert_eq!(
            work("fix", 0, &["Second", "First"]).words(Some("Make it retry…")),
            ("Make it retry".into(), "- First\n- Second".into())
        );
        assert_eq!(work("fix", 0, &["Second", "First"]).words(None).0, "First");
        assert_eq!(work("main", 2, &[]).words(None), (String::new(), String::new()));
    }

    /// A project whose `origin` is a bare repository beside it, and a stand-in gh.
    #[cfg(unix)]
    struct Rocket(std::path::PathBuf);

    #[cfg(unix)]
    impl Rocket {
        fn new(name: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let at = std::env::temp_dir().join(format!("molly-create-pr-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&at);
            std::fs::create_dir_all(at.join("work")).unwrap();
            let r = Self(at);
            let origin = r.0.join("origin.git").to_string_lossy().into_owned();
            git_actions::run(&r.dir(), &["init", "-q", "--bare", "-b", "main", &origin]).unwrap();
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.email", "molly@example.invalid"],
                &["config", "user.name", "Molly"],
                &["config", "commit.gpgsign", "false"],
                &["config", "core.hooksPath", "/dev/null"],
                &["remote", "add", "origin", &origin],
                &["commit", "-q", "--allow-empty", "-m", "start"],
                &["push", "-q", "-u", "origin", "main"],
            ] {
                r.git(args);
            }
            std::fs::write(r.0.join("gh"), r#"#!/bin/sh
d="$(dirname "$0")"
printf '%s\n' "$*" >> "$d/calls.log"
case "$1 $2" in
  "repo view") case "$3" in */old/*) echo acme; exit ;; */*) exit 1 ;; esac; if [ -f "$d/signed-out" ]; then exit 4; fi; if [ -f "$d/offline" ]; then echo "error connecting to api.github.com" >&2; exit 1; fi; echo '{"defaultBranchRef": {"name": "main"}, "owner": {"login": "acme"}}' ;;
  "pr view") if [ -f "$d/open" ]; then echo '{"state": "OPEN", "url": "https://github.com/acme/rocket/pull/7"}'; else echo "no pull requests found" >&2; exit 1; fi ;;
  "pr create") if [ -f "$d/refuse" ]; then cat "$d/refuse" >&2; exit 1; fi; echo "https://github.com/acme/rocket/pull/7" ;;
  "pr list") echo '[]' ;;
  *) exit 1 ;;
esac
"#).unwrap();
            std::fs::set_permissions(r.0.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
            crate::pull_requests::TEST_GH.set(Some(r.0.join("gh")));
            r
        }

        fn dir(&self) -> String {
            self.0.join("work").to_string_lossy().into_owned()
        }

        fn git(&self, args: &[&str]) -> String {
            git_actions::run(&self.dir(), args).unwrap_or_else(|e| panic!("git {args:?}: {e}")).trim().to_owned()
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.0.join(name), text).unwrap();
        }

        fn created(&self) -> Vec<String> {
            std::fs::read_to_string(self.0.join("calls.log"))
                .unwrap_or_default()
                .lines()
                .filter(|l| l.starts_with("pr create"))
                .map(str::to_owned)
                .collect()
        }

        fn molly(&self) -> Molly {
            let mut s = crate::tests::hermetic();
            s.projects.push(crate::state::Project { id: 1, name: "rocket".into(), path: self.dir() });
            s.active_project = Some(1);
            s
        }
    }

    #[cfg(unix)]
    impl Drop for Rocket {
        fn drop(&mut self) {
            crate::pull_requests::TEST_GH.set(None);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn work_on_the_main_branch_gets_a_branch_of_its_own() {
        let r = Rocket::new("main");
        r.git(&["branch", "retry-downloads"]);
        r.write("work/new.txt", "one\n");
        let mut s = r.molly();
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), Some(1)));
        s.threads[0].cwd = Some(r.dir());
        s.active_thread = Some(1);
        s.open_pr_create(false);
        assert_eq!(s.pr_create.found, Found::Work(work("main", 1, &[])));
        assert_eq!(s.pr_create.title.text, "Chat");
        s.pr_create.title = TextEdit::new("  ");
        s.create_pr();
        assert!(s.pr_create.needs_title && r.created().is_empty(), "nothing goes out without a title");
        s.pr_create.title = TextEdit::new("Retry downloads");
        s.pr_create.body = TextEdit::new("Why not");
        s.open_pr_create(true);
        s.create_pr();
        assert_eq!(
            r.created(),
            ["pr create --title Retry downloads --body Why not --base main --head retry-downloads-2 --draft"]
        );
        assert_eq!(r.git(&["log", "-1", "--format=%s", "origin/retry-downloads-2"]), "Retry downloads");
        assert_eq!(r.git(&["log", "-1", "--format=%s", "origin/main"]), "start", "main stays as it was");
        assert_eq!((s.overlay, s.pr_detail.open, s.git.busy), (None, Some(7), None), "it shows in Molly");
        assert_eq!(s.threads[0].links.len(), 1, "and on the chat that made it");
        assert!(s.pr_create.title.text.is_empty(), "the next one starts empty");
    }

    /// The empty page's button lies where the dialog's one comes up.
    #[cfg(unix)]
    #[test]
    fn a_double_press_on_the_empty_page_opens_the_dialog_and_sends_nothing() {
        let r = Rocket::new("double");
        r.write("work/new.txt", "one\n");
        let mut s = r.molly();
        s.route = crate::state::Route::PullRequests;
        let key = s.pr_key().unwrap();
        s.prs.finish(key, Ok(Vec::new()));
        s.pr_create.waiting = HashMap::from([(r.dir(), "main".into())]);
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        crate::tests::click(&mut rt, "pr-create-first");
        rt.update(|s, _| s.pr_create.title = TextEdit::new("Add a file"));
        rt.frame(0.1);
        crate::tests::click(&mut rt, "pr-create-ok");
        assert_eq!((rt.state.overlay, r.created().len()), (Some(Overlay::CreatePr), 0));
        rt.frame(0.6);
        crate::tests::click(&mut rt, "pr-create-ok");
        assert_eq!(r.created().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_pull_request_never_pushes_to_the_branch_it_asks_to_merge_into() {
        let r = Rocket::new("own-name");
        r.git(&["config", "push.default", "upstream"]);
        r.git(&["checkout", "-q", "-b", "fix", "--track", "origin/main"]);
        r.write("work/new.txt", "one\n");
        let mut s = r.molly();
        s.open_pr_create(false);
        s.pr_create.title = TextEdit::new("Add a file");
        s.create_pr();
        assert_eq!(r.created(), ["pr create --title Add a file --body  --base main --head fix"]);
        r.git(&["fetch", "-q"]);
        assert_eq!(r.git(&["log", "-1", "--format=%s", "origin/main"]), "start");
        assert_eq!(r.git(&["log", "-1", "--format=%s", "origin/fix"]), "Add a file");
    }

    #[cfg(unix)]
    #[test]
    fn the_branch_is_where_github_is_told_to_look_for_it() {
        let r = Rocket::new("head");
        let fork = r.0.join("fork.git").to_string_lossy().into_owned();
        r.git(&["init", "-q", "--bare", &fork]);
        r.git(&["remote", "add", "fork", &fork]);
        r.git(&["config", "remote.pushDefault", "fork"]);
        r.write("work/new.txt", "one\n");
        let mut s = r.molly();
        s.open_pr_create(false);
        s.pr_create.title = TextEdit::new("Add a file");
        s.create_pr();
        assert!(r.created()[0].ends_with("--head add-a-file"), "{:?}", r.created());
        let origin = r.0.join("origin.git").to_string_lossy().into_owned();
        assert!(r.git(&["ls-remote", "--heads", &origin, "add-a-file"]).contains("add-a-file"));
        assert_eq!(r.git(&["ls-remote", "--heads", &fork]), "");
    }

    #[cfg(unix)]
    #[test]
    fn work_in_a_fork_says_whose_it_is() {
        let r = Rocket::new("fork");
        let origin = r.0.join("origin.git").to_string_lossy().into_owned();
        // An address on GitHub, though everything pushed there lands in the folder beside this one.
        let at = |remote: &str, owner: &str, folder: &str| {
            let url = format!("https://github.com/{owner}/rocket.git");
            r.git(&["config", &format!("remote.{remote}.url"), &url]);
            r.git(&["config", &format!("url.{folder}.pushInsteadOf"), &url]);
        };
        let mut s = r.molly();
        let mut send = |file: &str| {
            r.write(&format!("work/{file}"), "one\n");
            s.pr_create = PrCreate::default();
            s.open_pr_create(false);
            s.pr_create.title = TextEdit::new(file);
            s.create_pr();
            assert_eq!(s.pr_create.error, None);
            let head = r.created().pop().unwrap().split_once("--head ").unwrap().1.to_owned();
            r.git(&["checkout", "-q", "main"]);
            head
        };
        // A copy of one's own fork, as `gh repo fork --clone` makes.
        at("origin", "sam", &origin);
        assert_eq!(send("one"), "sam:one");
        // A copy of the project, with Git set to push to the fork.
        let fork = r.0.join("fork.git").to_string_lossy().into_owned();
        r.git(&["init", "-q", "--bare", &fork]);
        at("origin", "Acme", &origin);
        at("fork", "sam", &fork);
        assert_eq!(send("two"), "two", "the project's own, however its name is written");
        r.git(&["config", "remote.pushDefault", "fork"]);
        r.git(&["update-ref", "refs/remotes/fork/taken", "main"]);
        assert_eq!(send("taken"), "sam:taken-2");
        assert_eq!(send("three"), "sam:three");
        assert!(r.git(&["ls-remote", "--heads", &fork]).contains("refs/heads/three"));
        assert!(!r.git(&["ls-remote", "--heads", &origin]).contains("refs/heads/three"));
        // A mirror elsewhere isn't a place for a pull request to come from.
        r.git(&["config", "remote.fork.url", "git@git.example:sam/rocket.git"]);
        assert_eq!(send("mirrored"), "mirrored");
        assert!(r.git(&["ls-remote", "--heads", &origin]).contains("refs/heads/mirrored"));
        // The project moved, and the address here still says who had it.
        r.git(&["config", "--unset", "remote.pushDefault"]);
        at("origin", "old", &origin);
        assert_eq!(send("four"), "four");
    }

    #[cfg(unix)]
    #[test]
    fn a_refusal_keeps_the_words_and_trying_again_goes_on_from_there() {
        let r = Rocket::new("refuse");
        r.write("work/new.txt", "one\n");
        r.write("refuse", "pull request create failed: GraphQL: Something is off (createPullRequest)\n");
        let mut s = r.molly();
        s.open_pr_create(false);
        s.pr_create.title = TextEdit::new("Add a file");
        s.create_pr();
        assert!(s.pr_create.error.as_ref().is_some_and(|e| e.contains("Something is off")), "{:?}", s.pr_create.error);
        assert_eq!((s.overlay, s.pr_create.title.text.as_str()), (Some(Overlay::CreatePr), "Add a file"));
        assert_eq!(
            s.pr_create.found,
            Found::Work(work("add-a-file", 0, &["Add a file"])),
            "its branch and commit are made"
        );
        std::fs::remove_file(r.0.join("refuse")).unwrap();
        s.create_pr();
        assert_eq!(r.created().len(), 2);
        assert_eq!(
            r.git(&["rev-list", "--count", "origin/main..origin/add-a-file"]),
            "1",
            "nothing is committed twice"
        );
        assert_eq!(s.pr_detail.open, Some(7));
    }

    #[cfg(unix)]
    #[test]
    fn the_page_finds_work_outside_the_last_chats_folder() {
        let r = Rocket::new("page");
        let tree = r.0.join("tree").to_string_lossy().into_owned();
        r.git(&["worktree", "add", "-q", "-b", "chat", &tree]);
        r.write("work/new.txt", "one\n");
        let mut s = r.molly();
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), Some(1)));
        s.threads[0].cwd = Some(tree.clone());
        s.threads[0].worktree_branch = Some("chat".into());
        s.active_thread = Some(1);
        s.open_pr_create(false);
        assert_eq!(
            (&s.pr_create.found, s.pr_create.dir.as_deref()),
            (&Found::Nothing, Some(tree.as_str())),
            "a chat asks about its own folder"
        );
        s.route = Route::PullRequests;
        s.open_pr_create(false);
        assert_eq!((&s.pr_create.found, s.pr_create.dir.clone()), (&Found::Work(work("main", 1, &[])), Some(r.dir())));
        r.write("tree/theirs.txt", "one\n");
        s.pr_create.title = TextEdit::new("About the project's file");
        s.read_pr_create();
        assert_eq!(
            (s.pr_create.dir.as_deref(), s.pr_create.title.text.as_str()),
            (Some(tree.as_str()), "Chat"),
            "the chat's work comes first, in its own words"
        );
    }

    #[cfg(unix)]
    #[test]
    fn words_follow_the_work_to_the_branch_a_failed_try_made() {
        let r = Rocket::new("follow");
        let tree = r.0.join("tree").to_string_lossy().into_owned();
        r.git(&["worktree", "add", "-q", "-b", "chat", &tree]);
        r.write("work/new.txt", "one\n");
        r.write("tree/theirs.txt", "one\n");
        let mut s = r.molly();
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), Some(1)));
        s.threads[0].cwd = Some(tree.clone());
        s.threads[0].worktree_branch = Some("chat".into());
        s.open_pr_create(false);
        s.pr_create.title = TextEdit::new("My title");
        s.pr_create.body = TextEdit::new("A long description");
        r.write("offline", "");
        r.write("refuse", "error connecting to api.github.com\n");
        s.create_pr();
        assert_eq!(r.git(&["branch", "--show-current"]), "my-title");
        std::fs::remove_file(r.0.join("offline")).unwrap();
        s.active_thread = Some(1);
        s.open_pr_create(false);
        assert_eq!((s.pr_create.dir.as_deref(), s.pr_create.title.text.as_str()), (Some(tree.as_str()), "Chat"));
        s.active_thread = None;
        s.open_pr_create(false);
        let words = (s.pr_create.title.text.as_str(), s.pr_create.body.text.as_str());
        assert_eq!(words, ("My title", "A long description"));
    }

    /// Offline, the chat's own folder is the one the page hears about, which isn't the one written about.
    #[cfg(unix)]
    #[test]
    fn words_written_for_a_pull_request_outlast_a_lost_connection_and_a_look_elsewhere() {
        let r = Rocket::new("words");
        let tree = r.0.join("tree").to_string_lossy().into_owned();
        r.git(&["worktree", "add", "-q", "-b", "chat", &tree]);
        r.write("work/new.txt", "one\n");
        let mut s = r.molly();
        s.threads.push(crate::thread::Thread::new(1, "Chat".into(), Some(1)));
        s.threads[0].cwd = Some(tree.clone());
        s.threads[0].worktree_branch = Some("chat".into());
        s.active_thread = Some(1);
        s.route = Route::PullRequests;
        s.open_pr_create(false);
        s.pr_create.title = TextEdit::new("About the project's file");
        s.pr_create.body = TextEdit::new("A long description");
        let written = |s: &Molly| (s.pr_create.title.text.clone(), s.pr_create.body.text.clone());
        let words = written(&s);
        r.write("offline", "");
        r.write("refuse", "error connecting to api.github.com\n");
        s.create_pr();
        assert!(matches!(s.pr_create.found, Found::Refused(PrError::Failed(_))), "{:?}", s.pr_create.found);
        std::fs::remove_file(r.0.join("offline")).unwrap();
        s.open_pr_create(false);
        assert_eq!((s.pr_create.dir.clone(), written(&s)), (Some(r.dir()), words.clone()));
        // The chat's work comes first once there is some, and the words wait for their own folder.
        r.write("tree/theirs.txt", "one\n");
        s.read_pr_create();
        assert_eq!((s.pr_create.dir.as_deref(), s.pr_create.title.text.as_str()), (Some(tree.as_str()), "Chat"));
        s.active_thread = None;
        s.open_pr_create(false);
        assert_eq!((s.pr_create.dir.clone(), written(&s)), (Some(r.dir()), words));
        // One created takes its own words along and no others.
        s.active_thread = Some(1);
        s.route = Route::Chat;
        s.open_pr_create(false);
        s.pr_create.title = TextEdit::new("Theirs");
        std::fs::remove_file(r.0.join("refuse")).unwrap();
        s.create_pr();
        assert_eq!(r.created().len(), 2);
        s.active_thread = None;
        s.route = Route::PullRequests;
        s.open_pr_create(false);
        assert_eq!(s.pr_create.title.text, "About the project's file");
    }

    #[test]
    fn words_typed_while_the_folder_is_read_stay() {
        let mut s = crate::tests::hermetic();
        let land = |s: &mut Molly, dir: &str| {
            s.land_pr_create(s.pr_create.req, Some(dir.into()), Found::Work(work("fix", 0, &["Suggested"])))
        };
        let title = |s: &Molly| s.pr_create.title.text.clone();
        s.pr_create.title = TextEdit::new("Typed early");
        land(&mut s, "/one");
        assert_eq!(title(&s), "Typed early");
        // The same after another folder's words were put away.
        s.pr_create.turn_to(None);
        s.pr_create.title = TextEdit::new("About two");
        land(&mut s, "/two");
        assert_eq!(title(&s), "About two");
        land(&mut s, "/one");
        assert_eq!(title(&s), "Typed early", "each folder still has its own");
        // A folder's own words aren't pushed out.
        s.pr_create.turn_to(None);
        s.pr_create.title = TextEdit::new("Whose?");
        land(&mut s, "/two");
        assert_eq!(title(&s), "About two");
        land(&mut s, "/three");
        assert_eq!(title(&s), "Suggested");
        // Another branch in the folder by then: its work has words of its own.
        let other = Found::Work(work("other", 0, &["Other"]));
        s.land_pr_create(s.pr_create.req, Some("/one".into()), other);
        assert_eq!(title(&s), "Other");
    }

    #[cfg(unix)]
    #[test]
    fn the_page_offers_to_create_one_only_with_something_to_send() {
        let r = Rocket::new("waiting");
        let mut s = r.molly();
        s.route = Route::PullRequests;
        s.look_for_pr_work();
        assert!(!s.pr_work_waits(), "nothing changed");
        r.git(&["checkout", "-q", "-b", "fix"]);
        r.write("work/new.txt", "one\n");
        s.look_for_pr_work();
        assert!(s.pr_work_waits(), "a changed file");
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "Add a file"]);
        s.look_for_pr_work();
        assert!(s.pr_work_waits(), "a commit GitHub's main branch doesn't have");
        let key = s.pr_key().unwrap();
        let row = crate::pull_requests::PullRequest {
            number: 7,
            title: "Add a file".into(),
            author: "chloe".into(),
            branch: "fix".into(),
            base: "main".into(),
            draft: false,
            bot: false,
            review: None,
            asked: Vec::new(),
            checks: None,
            failed: Vec::new(),
            mergeable: crate::pr_detail::Mergeable::Clean,
            updated: None,
            url: "https://github.com/acme/rocket/pull/7".into(),
        };
        s.prs.finish(key, Ok(vec![row]));
        assert!(!s.pr_work_waits(), "its pull request is on the list already");
        r.git(&["checkout", "-q", "--detach"]);
        s.look_for_pr_work();
        assert!(s.pr_create.waiting.is_empty(), "no branch to send");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_with_nothing_to_send_says_why() {
        let r = Rocket::new("nothing");
        let mut s = r.molly();
        s.open_pr_create(false);
        assert_eq!(s.pr_create.found, Found::Nothing);
        r.write("signed-out", "");
        s.read_pr_create();
        assert_eq!(s.pr_create.found, Found::Refused(PrError::SignedOut));
        assert_eq!(s.pending_focus, Some("pr-create-sign-in"), "Return goes on, rather than closing it");
        std::fs::remove_file(r.0.join("signed-out")).unwrap();
        r.git(&["checkout", "-q", "-b", "fix"]);
        r.write("work/new.txt", "one\n");
        r.git(&["push", "-q", "-u", "origin", "fix"]);
        r.write("open", "");
        s.read_pr_create();
        assert_eq!(
            s.pr_create.found,
            Found::Already("https://github.com/acme/rocket/pull/7".into()),
            "even with changes to commit"
        );
        r.git(&["checkout", "-q", "--detach"]);
        s.read_pr_create();
        assert!(matches!(&s.pr_create.found, Found::Refused(PrError::Failed(why)) if why.contains("not on a branch")));
    }

    #[test]
    fn the_dialog_fits_the_smallest_window_in_every_state() {
        for found in [
            None,
            Some(Found::Reading),
            Some(Found::Nothing),
            Some(Found::Already("https://github.com/acme/rocket/pull/7".into())),
            Some(Found::Refused(PrError::GhMissing)),
            Some(Found::Refused(PrError::SignedOut)),
            Some(Found::Refused(PrError::NotGitHub)),
        ] {
            let mut s = crate::tests::hermetic();
            scene(&mut s, found.clone());
            let mut rt = rune::Runtime::new(s, crate::shell::view, (374.0, 320.0), rune::Env::new(false, 1.0));
            rt.frame(0.0);
            rt.settle_all();
            rt.frame(1.0);
            let els = rt.elements();
            let card = els.iter().find(|e| e.key.as_deref() == Some("pr-create")).expect("the dialog shows").rect;
            assert!(
                card[0] >= 0.0 && card[0] + card[2] <= 374.0 && card[1] >= 0.0 && card[1] + card[3] <= 320.0,
                "{card:?} for {found:?}"
            );
            for key in ["pr-create-ok", "pr-create-again", "pr-create-sign-in"] {
                if let Some(e) = els.iter().find(|e| e.key.as_deref() == Some(key)) {
                    assert!(
                        e.rect[1] + e.rect[3] <= card[1] + card[3] && e.rect[0] >= card[0],
                        "{key} {:?} in {card:?}",
                        e.rect
                    );
                }
            }
        }
    }

    #[test]
    fn the_button_stays_in_sight_with_large_text_in_a_small_window() {
        let mut s = crate::tests::hermetic();
        scene(&mut s, None);
        s.settings.interface_scale = Some(200);
        let mut rt = rune::Runtime::new(s, crate::shell::view, (560.0, 480.0), rune::Env::new(false, 1.0));
        for _ in 0..4 {
            rt.frame(0.25);
        }
        let [_, words, _, tall] = crate::tests::rect_of(&rt, "pr-create-words");
        let [_, plan, _, _] = crate::tests::rect_of(&rt, "pr-create-plan");
        let [_, send, _, high] = crate::tests::rect_of(&rt, "pr-create-ok");
        assert!(
            words + tall <= plan + 0.5 && plan < send && send + high <= 480.0,
            "{words} {tall} {plan} {send} {high}"
        );
        // Writing on past the last line in sight brings the words along.
        rt.update(|s, _| {
            s.pr_create.title.focused = false;
            s.pr_create.body.focused = true;
        });
        for _ in 0..4 {
            rt.frame(0.1);
        }
        crate::tests::press(&mut rt, rune::Key::Text("More".into()), rune::Mods::default());
        for _ in 0..30 {
            rt.frame(0.016);
        }
        assert!(rt.state.pr_create.body.text.ends_with("More"));
        assert!(rt.scroll_offset_f64("pr-create-words").unwrap().1 > 0.0);
    }
}
