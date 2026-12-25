//! Puts a project on GitHub: a repository of its own, only for the person who made it unless they
//! say otherwise, with everything in the folder except files that hold passwords. GitHub's own CLI
//! makes the repository and Git sends the work, so what is there afterwards is what both would make
//! by hand. The dialog is in `overlays/put_on_github.rs`.

use rune::TextEdit;

use crate::git_actions::{self, git, plural};
use crate::git_process::Cancel;
use crate::pull_requests::{NOT_STARTED, PrError, classify, gh_binary, run_gh};
use crate::state::{Molly, Overlay};

pub const NAME_KEY: &str = "put-github-name";

/// What sending the project would send.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// Files no commit holds yet. Counted only for a project without commits.
    pub files: usize,
    pub commits: usize,
    /// Files that usually hold passwords. They stay here.
    pub kept: Vec<String>,
    /// The same kind of file, in a commit already: it goes along.
    pub secrets: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.files == 0 && self.commits == 0
    }

    pub fn words(&self) -> String {
        if self.is_empty() {
            return "This folder is empty. Ask an agent to make something first.".into();
        }
        let sends = if self.commits > 0 { plural(self.commits, "commit") } else { plural(self.files, "file") };
        let few = |names: &[String]| match names {
            [one] => one.clone(),
            many => plural(many.len(), "file") + " with passwords",
        };
        match (self.secrets.as_slice(), self.kept.as_slice()) {
            ([], []) => format!("Sends {sends}"),
            ([], kept) => format!("Sends {sends}. Keeps {} on this computer", few(kept)),
            ([one], _) => format!("Sends {sends}. {one} goes along, and may hold passwords"),
            (many, _) => format!("Sends {sends}. {} go along that may hold passwords", plural(many.len(), "file")),
        }
    }
}

#[derive(Default)]
pub struct PutOnGitHub {
    pub dir: String,
    pub name: TextEdit,
    /// Anyone can see it.
    pub public: bool,
    /// `None` while the folder is read.
    pub plan: Option<Result<Plan, String>>,
    pub busy: bool,
    pub error: Option<String>,
    /// The repository's full name, once GitHub said there was none by it (`put`).
    free: Option<String>,
    req: u64,
}

/// Whether a file usually holds passwords or keys.
fn holds_secrets(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let example = ["example", "sample", "template", "dist"].iter().any(|word| name.contains(word));
    let env = name == ".env" || name.starts_with(".env.") || name.ends_with(".env");
    let key = [".pem", ".p12", ".pfx", ".keystore", ".jks"].iter().any(|end| name.ends_with(end))
        || ["id_rsa", "id_ed25519", "id_ecdsa", "credentials.json", ".npmrc", ".pypirc", ".netrc"]
            .contains(&name.as_str());
    (env && !example) || key
}

/// A name GitHub takes: it turns anything else into a hyphen.
fn repo_name(words: &str) -> String {
    let mut name = String::new();
    for c in words.trim().chars() {
        let c = if c.is_ascii_alphanumeric() || "._-/".contains(c) { c } else { '-' };
        if c != '-' || !name.ends_with('-') {
            name.push(c);
        }
    }
    name.trim_matches(['-', '/']).to_owned()
}

fn split(out: &str) -> impl Iterator<Item = &str> {
    out.split('\0').filter(|path| !path.is_empty())
}

/// Reads what would be sent, and changes nothing. Runs on a worker thread.
fn look(dir: &str) -> Result<Plan, String> {
    if gh_binary().is_none() {
        return Err("GitHub CLI isn’t installed.".into());
    }
    if crate::github_clone::home_dir().is_some_and(|home| home == std::path::Path::new(dir)) {
        return Err("This is your home folder. Open the project’s own folder, then try again.".into());
    }
    let inside = git(dir, &["rev-parse", "--show-prefix"]);
    if inside.as_deref().is_some_and(|prefix| !prefix.is_empty()) {
        return Err("This folder is part of a larger project. Open that one, then try again.".into());
    }
    if inside.is_some() && git_actions::in_progress(dir) {
        return Err("Finish the merge or rebase in progress first.".into());
    }
    if let Some(commits) = git(dir, &["rev-list", "--count", "HEAD"]).and_then(|n| n.parse().ok()) {
        let held = git(dir, &["ls-tree", "-r", "-z", "--name-only", "HEAD"]).unwrap_or_default();
        let secrets = split(&held).filter(|path| holds_secrets(path)).map(str::to_owned).collect();
        return Ok(Plan { commits, secrets, ..Default::default() });
    }
    let list = ["ls-files", "-z", "--cached", "--others", "--exclude-standard"];
    let files = if inside.is_some() {
        git(dir, &list)
    } else {
        // Git only lists by a project's own rules inside a repository, so it borrows an empty one.
        let at =
            std::env::temp_dir().join(format!("molly-look-{}-{:?}", std::process::id(), std::thread::current().id()));
        let at = at.to_string_lossy().into_owned();
        let made = git(dir, &["init", "-q", "--bare", &at]);
        let listed = made.and_then(|_| git(dir, &[&["--git-dir", &at, "--work-tree", "."][..], &list].concat()));
        let _ = std::fs::remove_dir_all(&at);
        listed
    };
    let files = files.ok_or("Git couldn’t read this folder.")?;
    let (kept, sent): (Vec<&str>, Vec<&str>) = split(&files).partition(|path| holds_secrets(path));
    Ok(Plan { files: sent.len(), kept: kept.into_iter().map(str::to_owned).collect(), ..Default::default() })
}

/// Keeps files out of every commit from here on, without touching the project's own rules.
fn keep_out(dir: &str, paths: &[String]) -> Result<(), String> {
    use std::io::Write;
    if paths.is_empty() {
        return Ok(());
    }
    let at = git(dir, &["rev-parse", "--git-path", "info/exclude"]).ok_or("Git couldn’t read this folder.")?;
    let at = std::path::Path::new(dir).join(at);
    let mut rules = String::from("\n# Molly keeps these on this computer: they may hold passwords.\n");
    for path in paths {
        rules.push('/');
        for c in path.chars() {
            if "\\*?[ ".contains(c) {
                rules.push('\\');
            }
            rules.push(c);
        }
        rules.push('\n');
    }
    let write = || {
        if let Some(parent) = at.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::OpenOptions::new().create(true).append(true).open(&at)?.write_all(rules.as_bytes())
    };
    write().map_err(|e| e.to_string())?;
    let mut args = vec!["--literal-pathspecs", "rm", "-q", "--cached", "--ignore-unmatch", "--"];
    args.extend(paths.iter().map(String::as_str));
    git_actions::run(dir, &args).map(|_| ())
}

/// Makes the repository and sends the work. Each step that is done already is passed over, so
/// trying again goes on from what failed. `free` is a name GitHub said nobody had before this was
/// first tried, so what is there under it since is this project's. Runs on a worker thread.
fn put(dir: &str, name: &str, public: bool, free: &mut Option<String>) -> Result<(), String> {
    let gh = gh_binary().ok_or("GitHub CLI isn’t installed.")?;
    let ask = |args: &[&str]| -> Result<String, String> {
        match run_gh(&gh, args, dir) {
            Ok((Some(0), out, _)) => Ok(out.trim().to_owned()),
            Ok((code, _, err)) => Err(refusal(classify(code, &err), &err, name)),
            Err(e) => Err(e.to_string()),
        }
    };
    let plan = look(dir)?;
    if plan.is_empty() {
        return Err(plan.words());
    }
    if git(dir, &["remote", "get-url", "origin"]).is_none() {
        // Before anything changes here: a repository needs someone signed in.
        let who = ask(&["api", "user", "--jq", r#""\(.login) \(.id)""#])?;
        if git(dir, &["rev-parse", "--git-dir"]).is_none() {
            git_actions::run(dir, &["-c", "init.defaultBranch=main", "init", "-q"])?;
        }
        if plan.commits == 0 {
            // Git won't commit without a name. GitHub has one that keeps the person's address to themselves.
            if git(dir, &["config", "user.email"]).is_none()
                && let Some((login, id)) = who.split_once(' ')
            {
                git_actions::run(dir, &["config", "user.email", &format!("{id}+{login}@users.noreply.github.com")])?;
                if git(dir, &["config", "user.name"]).is_none() {
                    git_actions::run(dir, &["config", "user.name", login])?;
                }
            }
            keep_out(dir, &plan.kept)?;
            git_actions::commit(dir, "First version", None, &Cancel::default())?;
        }
        let seen = if public { "--public" } else { "--private" };
        let login = who.split(' ').next().unwrap_or_default();
        let full = if name.contains('/') { name.to_owned() } else { format!("{login}/{name}") };
        if let Ok((code, _, err)) = run_gh(&gh, &["repo", "view", &full, "--json", "name"], dir)
            && code != Some(0)
            && err.contains("Could not resolve to a Repository")
        {
            *free = Some(full.clone());
        }
        let made = ask(&["repo", "create", name, seen, "--source", ".", "--remote", "origin"]);
        // The answer can get lost once GitHub has made it, now or the last time this was tried. One
        // that was there before is someone's, however empty.
        if let Err(why) = made
            && git(dir, &["remote", "get-url", "origin"]).is_none()
        {
            let ours = free.as_ref() == Some(&full);
            let at = ours.then(|| waiting_empty(&ask, &full, public)).flatten().ok_or(why)?;
            git_actions::run(dir, &["remote", "add", "origin", &at])?;
        }
    }
    let on = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok_or("You’re not on a branch. Switch to one, then try again.")?;
    // The first branch there becomes the one that work is merged into.
    let main = ["main", "master"]
        .into_iter()
        .find(|name| git(dir, &["show-ref", "--verify", "--quiet", &format!("refs/heads/{name}")]).is_some());
    git_actions::run_long(dir, &["push", "-q", "-u", "origin", main.unwrap_or(&on)])?;
    Ok(())
}

/// The address of the repository `full` when it's there with nothing in it, and seen by those who
/// were meant to. GitHub answers for an old name with what it became, so the name has to be the same.
fn waiting_empty(ask: &impl Fn(&[&str]) -> Result<String, String>, full: &str, public: bool) -> Option<String> {
    let there =
        ask(&["repo", "view", full, "--json", "nameWithOwner,isEmpty,visibility,viewerPermission,url,sshUrl"]).ok()?;
    let there: serde_json::Value = serde_json::from_str(&there).ok()?;
    let seen = if public { "PUBLIC" } else { "PRIVATE" };
    let same = there["nameWithOwner"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(full));
    // One that can only be looked at would be stuck as where the work goes.
    let writes = ["ADMIN", "MAINTAIN", "WRITE"].iter().any(|may| there["viewerPermission"] == *may);
    if !same || !writes || there["isEmpty"] != true || there["visibility"] != seen {
        return None;
    }
    let url = there["url"].as_str()?;
    let host = url.split('/').nth(2)?;
    let ssh = ask(&["config", "get", "git_protocol", "--host", host]).is_ok_and(|how| how == "ssh");
    if ssh { there["sshUrl"].as_str().map(str::to_owned) } else { Some(format!("{url}.git")) }
}

/// Why GitHub didn't make the repository, for someone who didn't see `gh`.
fn refusal(why: PrError, said: &str, name: &str) -> String {
    if said.contains("already exists") {
        return format!("You already have a repository called {name}. Choose another name.");
    }
    match why {
        PrError::Failed(_) => git_actions::first_error(said.trim().trim_start_matches("GraphQL: ")),
        PrError::SignedOut => "Sign in to GitHub first.".into(),
        other => other.why(),
    }
}

impl Molly {
    pub fn open_put_on_github(&mut self) {
        let Some((dir, name)) = self.current_project().map(|p| (p.path.clone(), p.name.clone())) else {
            return self.notify("Open a project folder first.");
        };
        self.overlay = Some(Overlay::PutOnGitHub);
        if self.put_on_github.busy {
            return;
        }
        let req = self.put_on_github.req + 1;
        if self.put_on_github.dir != dir {
            self.put_on_github =
                PutOnGitHub { dir: dir.clone(), name: TextEdit::new(repo_name(&name)), ..Default::default() };
        }
        let p = &mut self.put_on_github;
        (p.req, p.plan, p.error) = (req, None, None);
        self.pending_focus = Some(NAME_KEY);
        let started = self.try_spawn_job(move || {
            let plan = look(&dir);
            Box::new(move |s: &mut Molly| {
                if s.put_on_github.req == req {
                    s.put_on_github.plan = Some(plan)
                }
            })
        });
        if !started {
            self.put_on_github.plan = Some(Err(NOT_STARTED.into()));
        }
    }

    pub fn put_on_github(&mut self) {
        let p = &mut self.put_on_github;
        if p.busy || !matches!(&p.plan, Some(Ok(plan)) if !plan.is_empty()) {
            return;
        }
        let name = repo_name(&p.name.text);
        if name.is_empty() {
            p.error = Some("Give it a name first.".into());
            self.pending_focus = Some(NAME_KEY);
            return;
        }
        (p.busy, p.error) = (true, None);
        let (dir, public) = (p.dir.clone(), p.public);
        let folder = dir.clone();
        let mut free = p.free.clone();
        let started = self.try_spawn_job(move || {
            let done = put(&folder, &name, public, &mut free);
            Box::new(move |s: &mut Molly| {
                if s.put_on_github.dir == folder {
                    s.put_on_github.free = free;
                }
                s.landed_on_github(&folder, &name, done)
            })
        });
        if !started {
            self.landed_on_github(&dir, "", Err(NOT_STARTED.into()));
        }
    }

    fn landed_on_github(&mut self, dir: &str, name: &str, done: Result<(), String>) {
        let watched = self.overlay == Some(Overlay::PutOnGitHub);
        self.put_on_github.busy = false;
        self.refresh_rail_diff();
        match done {
            Ok(()) => {
                self.put_on_github = PutOnGitHub { req: self.put_on_github.req, ..Default::default() };
                if watched {
                    self.overlay = None;
                    self.say(format!("{name} is on GitHub"));
                } else {
                    self.notify(format!("{name} is on GitHub."));
                }
                if let Some(key) = self.pr_key().filter(|(at, _)| at == dir) {
                    self.prs.cache.remove(&key);
                    self.reread_pull_requests(key);
                    self.look_for_pr_work();
                }
            }
            Err(why) => {
                if !watched {
                    self.notify(format!("Couldn’t put {name} on GitHub. {why}"));
                }
                self.put_on_github.error = Some(why);
            }
        }
    }
}

/// The dialog over a project that isn't on GitHub (`--scene put-on-github`).
pub fn scene(s: &mut Molly) {
    crate::pull_requests::scene(s, false);
    let key = s.pr_key().unwrap();
    s.prs.cache.insert(key, Err(PrError::NotGitHub));
    s.put_on_github = PutOnGitHub {
        dir: "/fixture/rocket".into(),
        name: TextEdit::new("rocket"),
        plan: Some(Ok(Plan { files: 14, kept: vec![".env".into()], ..Default::default() })),
        ..Default::default()
    };
    s.put_on_github.name.focused = true;
    s.overlay = Some(Overlay::PutOnGitHub);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_secrets() {
        assert_eq!(repo_name("  My  cool app! "), "My-cool-app");
        assert_eq!(repo_name("acme/rocket.js"), "acme/rocket.js");
        assert_eq!(repo_name("字"), "");
        for path in [".env", "server/.env.local", "prod.env", "keys/id_rsa", "cert.PEM", "credentials.json"] {
            assert!(holds_secrets(path), "{path}");
        }
        for path in [".env.example", "src/env.rs", "environment.ts", "id_rsa.pub", "README.md"] {
            assert!(!holds_secrets(path), "{path}");
        }
    }

    #[test]
    fn the_plan_says_what_goes_and_what_stays() {
        let files = |files, kept: &[&str]| {
            Plan { files, kept: kept.iter().map(|k| (*k).to_owned()).collect(), ..Default::default() }.words()
        };
        assert_eq!(files(1, &[]), "Sends 1 file");
        assert_eq!(files(14, &[".env"]), "Sends 14 files. Keeps .env on this computer");
        assert_eq!(files(14, &[".env", "a.pem"]), "Sends 14 files. Keeps 2 files with passwords on this computer");
        assert!(files(0, &[".env"]).starts_with("This folder is empty"));
        let sent = Plan { commits: 12, secrets: vec![".env".into()], ..Default::default() };
        assert_eq!(sent.words(), "Sends 12 commits. .env goes along, and may hold passwords");
    }

    /// A folder, and a stand-in gh whose repositories are bare ones beside it.
    #[cfg(unix)]
    struct Folder(std::path::PathBuf);

    #[cfg(unix)]
    impl Folder {
        fn new(name: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let at = std::env::temp_dir().join(format!("molly-put-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&at);
            std::fs::create_dir_all(at.join("work")).unwrap();
            std::fs::write(at.join("gh"), r#"#!/bin/sh
d="$(dirname "$0")"
printf '%s\n' "$*" >> "$d/calls.log"
case "$1 $2" in
  "api user") if [ -f "$d/signed-out" ]; then exit 4; fi; echo 'chloe 42' ;;
  "repo create") if [ "$3" = taken ]; then echo "GraphQL: Name already exists on this account (createRepository)" >&2; exit 1; fi
    if [ -d "$d/$3.git" ]; then echo "GraphQL: Name already exists on this account (createRepository)" >&2; exit 1; fi
    if [ ! -f "$d/no-server" ]; then git init -q --bare -b main "$d/$3.git"; fi
    if [ -f "$d/lost" ]; then echo 'Post "https://api.github.com/graphql": unexpected EOF' >&2; exit 1; fi; git remote add origin "$d/$3.git" ;;
  "repo view") n="${3#chloe/}"; if [ -f "$d/offline" ]; then echo "error connecting to api.github.com" >&2; exit 1; fi
    if [ -f "$d/$n.now" ]; then n="$(cat "$d/$n.now")"; fi
    if [ ! -d "$d/$n.git" ]; then echo "GraphQL: Could not resolve to a Repository with the name '$3'. (repository)" >&2; exit 1; fi
    if [ -n "$(git --git-dir "$d/$n.git" branch)" ]; then empty=false; else empty=true; fi
    echo "{\"nameWithOwner\": \"chloe/$n\", \"isEmpty\": $empty, \"visibility\": \"PRIVATE\", \"viewerPermission\": \"$(cat "$d/may" 2>/dev/null || echo ADMIN)\", \"url\": \"$d/$n\", \"sshUrl\": \"\"}" ;;
  "pr list") echo '[]' ;;
  *) exit 1 ;;
esac
"#).unwrap();
            std::fs::set_permissions(at.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
            crate::pull_requests::TEST_GH.set(Some(at.join("gh")));
            Self(at)
        }

        fn dir(&self) -> String {
            self.0.join("work").to_string_lossy().into_owned()
        }

        fn write(&self, name: &str, text: &str) {
            let at = self.0.join("work").join(name);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        }

        /// What GitHub holds on `branch` of a repository.
        fn sent(&self, repo: &str, branch: &str) -> Vec<String> {
            let at = self.0.join(format!("{repo}.git")).to_string_lossy().into_owned();
            git(&at, &["--git-dir", &at, "ls-tree", "-r", "--name-only", branch])
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn molly(&self) -> Molly {
            let mut s = crate::tests::hermetic();
            s.projects.push(crate::state::Project { id: 1, name: "rocket".into(), path: self.dir() });
            s.active_project = Some(1);
            s.route = crate::state::Route::PullRequests;
            s
        }
    }

    #[cfg(unix)]
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_plain_folder_goes_up_without_its_passwords() {
        let f = Folder::new("plain");
        f.write("index.html", "<h1>Hi</h1>");
        f.write("src/app [1].js", "1");
        f.write("server/.env", "KEY=1");
        f.write("build/out.js", "1");
        f.write(".gitignore", "build/\n");
        let mut s = f.molly();
        s.open_put_on_github();
        assert_eq!(s.put_on_github.name.text, "rocket");
        assert_eq!(
            s.put_on_github.plan,
            Some(Ok(Plan { files: 3, kept: vec!["server/.env".into()], ..Default::default() }))
        );
        assert!(!f.0.join("work/.git").exists(), "looking changes nothing");
        s.put_on_github();
        assert_eq!((s.put_on_github.error.as_deref(), s.overlay), (None, None));
        assert_eq!(f.sent("rocket", "main"), [".gitignore", "index.html", "src/app [1].js"]);
        let calls = std::fs::read_to_string(f.0.join("calls.log")).unwrap();
        assert!(calls.contains("repo create rocket --private"), "{calls}");
        assert!(matches!(s.pr_listing(), Some(Ok(rows)) if rows.is_empty()), "the page moves on");
        // A later commit of everything leaves them out as well.
        assert_eq!(git(&f.dir(), &["status", "--porcelain"]).as_deref(), Some(""));
    }

    /// The page's button lies where the dialog's one comes up.
    #[cfg(unix)]
    #[test]
    fn a_double_press_opens_the_dialog_and_sends_nothing() {
        let f = Folder::new("double");
        f.write("a.txt", "1");
        let mut s = f.molly();
        s.route = crate::state::Route::PullRequests;
        let key = s.pr_key().unwrap();
        s.prs.finish(key, Err(crate::pull_requests::PrError::NotGitHub));
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
        rt.frame(0.0);
        crate::tests::click(&mut rt, "pr-put-on-github");
        rt.frame(0.1);
        crate::tests::click(&mut rt, "put-github-ok");
        assert_eq!(rt.state.overlay, Some(Overlay::PutOnGitHub));
        assert!(!f.0.join("work/.git").exists(), "nothing is sent");
        rt.frame(0.6);
        crate::tests::click(&mut rt, "put-github-ok");
        assert_eq!(f.sent("rocket", "main"), ["a.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_step_that_fails_is_told_and_goes_on_from_there() {
        let f = Folder::new("again");
        let mut s = f.molly();
        s.open_put_on_github();
        assert!(matches!(&s.put_on_github.plan, Some(Ok(plan)) if plan.is_empty()));
        s.put_on_github();
        assert!(!s.put_on_github.busy && !f.0.join("work/.git").exists(), "nothing to send");
        f.write("a.txt", "1");
        std::fs::write(f.0.join("signed-out"), "").unwrap();
        s.open_put_on_github();
        s.put_on_github();
        assert_eq!(s.put_on_github.error.as_deref(), Some("Sign in to GitHub first."));
        assert!(!f.0.join("work/.git").exists(), "asked before anything changed");
        std::fs::remove_file(f.0.join("signed-out")).unwrap();
        s.put_on_github.name = TextEdit::new("taken");
        s.put_on_github();
        assert_eq!(
            s.put_on_github.error.as_deref(),
            Some("You already have a repository called taken. Choose another name.")
        );
        assert_eq!(s.overlay, Some(Overlay::PutOnGitHub));
        // GitHub made it, and then the work didn't arrive.
        std::fs::write(f.0.join("no-server"), "").unwrap();
        s.put_on_github.name = TextEdit::new("rocket");
        s.put_on_github();
        assert!(s.put_on_github.error.is_some());
        git(&f.dir(), &["init", "-q", "--bare", "-b", "main", &f.0.join("rocket.git").to_string_lossy()]).unwrap();
        s.put_on_github();
        assert_eq!((s.put_on_github.error.as_deref(), f.sent("rocket", "main")), (None, vec!["a.txt".to_owned()]));
        let calls = std::fs::read_to_string(f.0.join("calls.log")).unwrap();
        assert_eq!(calls.matches("repo create rocket").count(), 1, "one repository");
    }

    #[cfg(unix)]
    #[test]
    fn a_repository_github_made_without_answering_is_used() {
        let f = Folder::new("lost");
        f.write("a.txt", "1");
        std::fs::write(f.0.join("lost"), "").unwrap();
        let mut s = f.molly();
        s.open_put_on_github();
        s.put_on_github();
        assert_eq!((s.put_on_github.error.as_deref(), f.sent("rocket", "main")), (None, vec!["a.txt".to_owned()]));
    }

    /// The connection is gone when it's looked for, so that waits for the next try.
    #[cfg(unix)]
    #[test]
    fn trying_again_finds_the_repository_the_last_try_made() {
        let f = Folder::new("found");
        f.write("a.txt", "1");
        std::fs::write(f.0.join("lost"), "").unwrap();
        let mut s = f.molly();
        s.open_put_on_github();
        let gh = std::fs::read_to_string(f.0.join("gh")).unwrap();
        std::fs::write(
            f.0.join("gh"),
            gh.replace("unexpected EOF' >&2;", "unexpected EOF' >&2; touch \"$d/offline\";"),
        )
        .unwrap();
        s.put_on_github();
        assert!(s.put_on_github.error.is_some());
        std::fs::remove_file(f.0.join("offline")).unwrap();
        // Closed and opened again, and first for eyes it wasn't made for.
        s.open_put_on_github();
        s.put_on_github.public = true;
        s.put_on_github();
        assert!(s.put_on_github.error.as_ref().is_some_and(|e| e.contains("already have a repository")));
        s.put_on_github.public = false;
        s.put_on_github();
        assert_eq!((s.put_on_github.error.as_deref(), f.sent("rocket", "main")), (None, vec!["a.txt".to_owned()]));
    }

    #[cfg(unix)]
    #[test]
    fn work_never_goes_to_a_repository_that_was_there_before() {
        let bare = |f: &Folder, name: &str| {
            let at = f.0.join(format!("{name}.git")).to_string_lossy().into_owned();
            git(&f.dir(), &["init", "-q", "--bare", "-b", "main", &at]).unwrap();
        };
        let refused = |f: &Folder, s: &mut Molly, why: &str| {
            // Twice, as someone would.
            for _ in 0..2 {
                s.put_on_github();
                assert!(s.put_on_github.error.as_ref().is_some_and(|e| e.contains(why)), "{:?}", s.put_on_github.error);
                assert!(git(&f.dir(), &["remote", "get-url", "origin"]).is_none());
            }
        };
        // Empty, but someone may be let into it.
        let f = Folder::new("before");
        f.write("a.txt", "1");
        bare(&f, "rocket");
        let mut s = f.molly();
        s.open_put_on_github();
        refused(&f, &mut s, "already have a repository");
        assert!(f.sent("rocket", "main").is_empty());
        // Theirs to look at only.
        s.put_on_github.free = Some("chloe/rocket".into());
        std::fs::write(f.0.join("may"), "READ").unwrap();
        refused(&f, &mut s, "already have a repository");
        // Renamed since: GitHub still answers to the old name.
        let f = Folder::new("renamed");
        f.write("a.txt", "1");
        bare(&f, "launcher");
        std::fs::write(f.0.join("rocket.now"), "launcher").unwrap();
        std::fs::write(f.0.join("lost"), "").unwrap();
        let mut s = f.molly();
        s.open_put_on_github();
        s.put_on_github();
        assert!(s.put_on_github.error.is_some() && git(&f.dir(), &["remote", "get-url", "origin"]).is_none());
        // Renamed after the first try.
        s.put_on_github.free = Some("chloe/rocket".into());
        refused(&f, &mut s, "already have a repository");
        assert!(f.sent("launcher", "main").is_empty());
    }
}
