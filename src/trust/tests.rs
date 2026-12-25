use std::os::unix::fs::PermissionsExt;

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

use super::*;
use crate::state::Project;
use crate::tests::hermetic;

pub(super) struct Place(pub(super) PathBuf);

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Place {
    pub(super) fn new(name: &str) -> Place {
        let root = std::env::temp_dir().join(format!("molly-trust-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Place(root.canonicalize().unwrap())
    }

    pub(super) fn folder(&self, name: &str) -> String {
        std::fs::create_dir_all(self.0.join(name)).unwrap();
        self.0.join(name).to_string_lossy().into_owned()
    }

    /// The folders agents were started in, in order.
    pub(super) fn started(&self) -> Vec<String> {
        std::fs::read_to_string(self.0.join("started")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    /// An agent for every protocol that notes where it starts. Claude's answers.
    fn agent(&self) -> PathBuf {
        let bin = self.0.join("agent");
        let body = format!(
            r#"#!/bin/bash
pwd -P >> "{0}/started"
[ -f "{0}/first" ] && . "{0}/first"
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      echo '{{"type":"control_response","response":{{"subtype":"success","request_id":"molly-init","response":{{"commands":[],"models":[]}}}}}}';;
    *'"type":"user"'*)
      echo "$line" >> "{0}/heard"
      echo '{{"type":"system","subtype":"init","session_id":"s-1"}}'
      echo '{{"type":"result","subtype":"success","is_error":false,"result":"ok"}}';;
  esac
done
"#,
            self.0.display()
        );
        std::fs::write(&bin, body).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    pub(super) fn molly(&self, provider: &str, project: &str) -> Molly {
        let mut s = hermetic();
        s.trust.everything = false;
        let p = s.providers.iter_mut().find(|p| p.id == provider).unwrap();
        (p.path, p.installed, p.enabled) = (Some(self.agent()), true, true);
        s.projects.push(Project { id: 1, name: "website".into(), path: project.into() });
        s.active_project = Some(1);
        s.route = Route::Chat;
        s
    }
}

pub(super) fn git(dir: &str, args: &[&str]) {
    let named = ["-c", "user.email=t@example.com", "-c", "user.name=t"];
    let out = crate::desktop::command("git").arg("-C").arg(dir).args(named).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

pub(super) fn repo(folder: &str) {
    git(folder, &["init", "-q", "-b", "main"]);
    git(folder, &["add", "."]);
    git(folder, &["commit", "-q", "--allow-empty", "-m", "init"]);
}

pub(super) fn chat(s: &mut Molly, id: usize, provider: &str, cwd: &str) {
    let mut t = Thread::new(id, format!("Chat {id}"), Some(1));
    t.provider = provider.into();
    t.cwd = Some(cwd.into());
    s.threads.push(t);
}

pub(super) fn message(s: &mut Molly, id: usize) {
    s.send_to_chat(id, "hello".into(), Vec::new(), Vec::new());
}

pub(super) fn until(s: &mut Molly, what: &str, done: impl Fn(&Molly) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(s) {
        assert!(Instant::now() < deadline, "{what}: {:?}", s.threads.iter().map(|t| &t.items).collect::<Vec<_>>());
        s.drain_jobs();
        s.drain_agent_events();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// As if the person had read the question before answering.
pub(super) fn read_it(s: &mut Molly) {
    let question = s.trust.question.as_mut().expect("a question");
    question.opened = Instant::now().checked_sub(TOO_SOON).unwrap();
}

pub(super) fn yes(s: &mut Molly) {
    read_it(s);
    s.trust_folder();
}

pub(super) fn waits(s: &Molly, id: usize) -> bool {
    s.waits_for_trust(id) && !s.turn_running(id) && s.agents.pids().is_empty()
}

#[test]
fn the_message_goes_out_once_after_a_yes_and_no_other_chat_there_asks() {
    let at = Place::new("once");
    let project = at.folder("website");
    let mut s = at.molly("claude", &project);
    chat(&mut s, 1, "claude", &project);
    chat(&mut s, 2, "claude", &project);
    s.active_thread = Some(1);
    message(&mut s, 1);
    message(&mut s, 2);
    assert!(waits(&s, 1) && waits(&s, 2));
    assert_eq!(s.threads[1].status, crate::state::ThreadStatus::Waiting, "the list says that it waits");
    yes(&mut s);
    until(&mut s, "both answer", |s| !s.turn_running(1) && !s.turn_running(2));
    assert_eq!(std::fs::read_to_string(at.0.join("heard")).unwrap().lines().count(), 2);
    message(&mut s, 1);
    assert!(s.overlay.is_none() && s.turn_running(1));
}

#[test]
fn only_the_button_that_says_so_is_a_yes() {
    let at = Place::new("buttons");
    let project = at.folder("website");
    let mut s = at.molly("claude", &project);
    chat(&mut s, 1, "claude", &project);
    s.active_thread = Some(1);
    message(&mut s, 1);
    let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.set_system_reduced_motion(true);
    let key = |rt: &mut Runtime<Molly>, key| {
        rt.key(KeyEvent { key, mods: Mods::default() });
        rt.frame(0.0);
    };
    let press = |rt: &mut Runtime<Molly>, name: &str| {
        let (x, y) = rt.find(name).unwrap_or_else(|| panic!("{name} should be on screen"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
    };
    let open = |rt: &mut Runtime<Molly>| {
        rt.update(|s, _| s.review_trust(1));
        rt.update(|s, tx| {
            if let Some(key) = s.pending_focus.take() {
                tx.focus(key, false);
            }
        });
        rt.frame(0.0);
    };
    let closed = |rt: &mut Runtime<Molly>, how: &str| {
        rt.update(|s, _| {
            s.ask_for_trust();
        });
        assert!(rt.state.overlay.is_none(), "{how} closes it, and it doesn't come back by itself");
        assert!(rt.state.trust.folders.is_empty() && waits(&rt.state, 1), "{how} is no yes");
    };
    // A second press or key that was meant for what was there before does nothing.
    open(&mut rt);
    // However long the frames below take, no time has passed.
    rt.update(|s, _| s.trust.question.as_mut().unwrap().opened = Instant::now() + Duration::from_secs(60));
    press(&mut rt, "trust-yes");
    press(&mut rt, "trust-yes");
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.overlay, Some(Overlay::TrustFolder));
    assert!(rt.state.trust.folders.is_empty());

    rt.update(|s, _| read_it(s));
    key(&mut rt, Key::Escape);
    closed(&mut rt, "Escape");
    for enter in [Key::Enter, Key::Text(" ".into())] {
        open(&mut rt);
        rt.update(|s, _| read_it(s));
        key(&mut rt, enter);
        closed(&mut rt, "a key as it opens");
    }
    open(&mut rt);
    rt.update(|s, _| read_it(s));
    press(&mut rt, "trust-no");
    closed(&mut rt, "Don’t trust");
    open(&mut rt);
    rt.update(|s, _| read_it(s));
    rt.frame(5.0);
    rt.pointer_down(1200.0, 20.0);
    rt.pointer_up(1200.0, 20.0);
    rt.frame(5.0);
    closed(&mut rt, "a press outside");

    // The line stays, and leads back to it. By keyboard the yes comes after the no.
    rt.frame(9.0);
    press(&mut rt, "trust-review");
    rt.update(|s, tx| {
        read_it(s);
        tx.focus("trust-no", true);
    });
    rt.frame(9.0);
    key(&mut rt, Key::Tab);
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.trust.folders.len(), 1, "Tab, then Return");
    assert!(!at.started().is_empty() || rt.state.turn_running(1));
}

#[test]
fn a_canceled_message_never_goes_out_and_its_words_stay() {
    let at = Place::new("cancel");
    let project = at.folder("website");
    let mut s = at.molly("claude", &project);
    chat(&mut s, 1, "claude", &project);
    s.active_thread = Some(1);
    message(&mut s, 1);
    s.overlay = None;
    s.cancel_untrusted(1);
    s.trust.everything = true;
    s.go_on_trusted();
    s.resume_unsent();
    assert!(!s.turn_running(1) && at.started().is_empty());
    assert!(matches!(&s.threads[0].items[0], Item::User { text, .. } if text == "hello"));
}

#[test]
fn a_yes_is_for_that_folder_only() {
    let at = Place::new("exact");
    let project = at.folder("website");
    let inner = at.folder("website/inner");
    let mut s = at.molly("claude", &project);
    let mut say_yes = |path: &str| s.trust.add(Folder::read(Path::new(path)).unwrap());
    say_yes(&project);
    let covers = |s: &Molly, path: &str| s.trust.covers(Path::new(path));
    assert!(covers(&s, &project) && !covers(&s, &inner) && !covers(&s, &at.0.to_string_lossy()));

    // A link counts as the folder it leads to, and leads nowhere else for that.
    let link = at.0.join("link").to_string_lossy().into_owned();
    std::os::unix::fs::symlink(&project, &link).unwrap();
    assert!(covers(&s, &link));
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&inner, &link).unwrap();
    assert!(!covers(&s, &link));

    // A folder in a repository goes by all of it.
    let whole = at.folder("clone");
    let docs = at.folder("clone/docs");
    let other = at.folder("clone/other");
    repo(&whole);
    repo(&other);
    assert_eq!(Folder::read(Path::new(&docs)).unwrap().path, Path::new(&whole));
    s.trust.add(Folder::read(Path::new(&docs)).unwrap());
    assert!(covers(&s, &whole) && covers(&s, &docs) && !covers(&s, &other), "not another project in it");

    // It may become a repository, and then another one there is another project.
    repo(&project);
    assert!(covers(&s, &project));
    s.trust.add(Folder::read(Path::new(&project)).unwrap());
    std::fs::rename(Path::new(&project).join(".git"), at.0.join("old.git")).unwrap();
    assert!(!covers(&s, &project));
    repo(&project);
    assert!(!covers(&s, &project), "another repository in the same folder");

    s.trust.add(Folder::read(Path::new(&project)).unwrap());
    std::fs::rename(&project, at.0.join("old")).unwrap();
    std::fs::create_dir(&project).unwrap();
    assert!(!covers(&s, &project), "another folder with its name");
}

#[test]
fn an_agent_starts_where_it_was_cleared_to() {
    let at = Place::new("past");
    let project = at.folder("website");
    let mut s = at.molly("claude", &project);
    chat(&mut s, 1, "claude", &project);
    assert!(s.cleared(1, &project).is_none());
    s.trust.add(Folder::read(Path::new(&project)).unwrap());
    let cleared = s.cleared(1, &project).unwrap();
    let mut cmd = std::process::Command::new("true");
    assert!(!cleared.fits(&cmd), "it says where it starts");
    assert!(!cleared.fits(cmd.current_dir(&at.0)) && cleared.fits(cmd.current_dir(&project)));
}

#[test]
fn folders_agents_worked_in_before_molly_asked_stay_usable_and_others_ask() {
    let at = Place::new("upgrade");
    let folders = ["used", "picked", "brought", "went-on", "failed"].map(|name| at.folder(name));
    let mut s = at.molly("claude", &folders[0]);
    for (i, folder) in folders.iter().enumerate() {
        chat(&mut s, i + 1, "claude", folder);
        s.threads[i].project = None;
    }
    let origin = || Some(crate::bring_in::Origin { agent: "claude".into(), id: "theirs".into() });
    s.threads[0].session_id = Some("s-1".into());
    (s.threads[2].session_id, s.threads[2].brought_from) = (Some("theirs".into()), origin());
    (s.threads[3].session_id, s.threads[3].brought_from) = (Some("ours".into()), origin());
    s.threads[4].push(Item::User { text: "hi".into(), attachments: vec![], context: vec![], checkpoint: None });
    s.defer_jobs();
    s.load_trust(None);
    let covered = |s: &Molly| folders.each_ref().map(|f| s.trust.covers(Path::new(f)));
    assert_eq!(covered(&s), [true, false, false, true, false], "before the folders are read");
    assert!(s.trust.to_save().is_none(), "cut off here, the next launch looks again");
    s.finish_jobs();
    assert_eq!(covered(&s), [true, false, false, true, false]);

    // From then on only what was saved counts, however the chats look.
    let saved = serde_json::to_string(&s.trust.to_save()).unwrap();
    s.threads[1].session_id = Some("later".into());
    s.trust.folders.clear();
    s.load_trust(serde_json::from_str(&saved).unwrap());
    assert_eq!(covered(&s), [true, false, false, true, false]);
}

#[test]
fn a_damaged_answer_asks_again_and_spoils_nothing_else() {
    let mut saved = serde_json::to_value(crate::store::UiPrefs::default()).unwrap();
    let load = |saved: &serde_json::Value| serde_json::from_value::<crate::store::UiPrefs>(saved.clone()).unwrap();
    assert!(load(&saved).trusted.is_none(), "from a Molly that never asked");
    for damaged in [json!(null), json!(7), json!({ "folders": "x" }), json!({ "folders": [{ "path": "/" }] })] {
        saved["trusted"] = damaged;
        assert_eq!(load(&saved).trusted, Some(Kept::default()));
    }
}

/// Some drives tell nothing that sets a folder apart: Molly asks each time it was closed.
#[test]
fn a_folder_that_can_t_be_told_apart_is_asked_about_and_a_yes_lasts_until_molly_closes() {
    let at = Place::new("blurred");
    let project = at.folder("website");
    BLURRED.with_borrow_mut(|blurred| blurred.push(project.clone().into()));
    let mut s = at.molly("claude", &project);
    chat(&mut s, 1, "claude", &project);
    s.active_thread = Some(1);
    message(&mut s, 1);
    assert!(waits(&s, 1) && s.overlay == Some(Overlay::TrustFolder));
    assert_eq!(s.copy_is_trusted(1, &Some(project.clone())), GitStep::Waits, "and no copy is made");
    s.trust.then.clear();
    yes(&mut s);
    until(&mut s, "it goes on", |_| !at.started().is_empty());
    assert!(s.trust.covers(Path::new(&project)));
    assert_eq!(s.trust.to_save(), Some(Kept::default()), "nothing would tell it from another later");

    // Agents may have worked there before Molly asked. That alone is no yes.
    let mut s = at.molly("claude", &project);
    chat(&mut s, 1, "claude", &project);
    s.threads[0].session_id = Some("s-1".into());
    s.load_trust(None);
    assert!(!s.trust.covers(Path::new(&project)));
}

#[test]
fn a_sign_in_starts_in_the_home_folder() {
    let print = ("/bin/sh".to_owned(), vec!["-c".to_owned(), "pwd -P; echo \"$1\"".into(), "x".into(), "a b".into()]);
    let (program, args) = crate::accounts::from_home(print, false);
    let at = Place::new("home");
    let mut cmd = std::process::Command::new(program);
    let out = cmd.args(args).current_dir(&at.0).env("HOME", at.folder("me")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{}\na b\n", at.folder("me")));
    let line = |args: &[&str]| args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
    let (_, args) = crate::accounts::from_home(("cmd.exe".into(), line(&["/c", "\"\"C:\\a.exe\" login\""])), true);
    assert_eq!(args[1], "\"cd /d \"%USERPROFILE%\" & \"C:\\a.exe\" login\"");
}

#[test]
fn a_copy_goes_by_its_projects_yes() {
    let at = Place::new("registered");
    let (inner, whole) = (at.folder("inner"), at.folder("whole"));
    repo(&inner);
    repo(&whole);
    git(&whole, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", &inner, "sub"]);
    let apart = at.folder("apart");
    git(&apart, &["init", "-q", "-b", "main", "--separate-git-dir", &at.0.join("kept.git").to_string_lossy()]);
    git(&apart, &["commit", "-q", "--allow-empty", "-m", "init"]);
    for (index, project) in [inner, format!("{whole}/sub"), apart].into_iter().enumerate() {
        let copy = format!("{project}-copy");
        git(&project, &["worktree", "add", "-q", "-b", "molly/copy", &copy]);
        let mut s = at.molly("claude", &project);
        chat(&mut s, 1, "claude", &copy);
        s.threads[0].worktree_branch = Some("molly/copy".into());
        assert!(s.cleared(1, &copy).is_none());
        s.trust.add(Folder::read(Path::new(&project)).unwrap());
        assert!(s.cleared(1, &copy).is_some(), "{project}");
        let other = at.folder(&format!("other-{index}"));
        std::fs::copy(Path::new(&copy).join(".git"), Path::new(&other).join(".git")).unwrap();
        s.threads[0].cwd = Some(other.clone());
        assert!(s.cleared(1, &other).is_none(), "{project}");
        assert!(crate::git_actions::read_status(&copy).is_some(), "{project}");
        assert_eq!(crate::worktrees::park(&copy), crate::worktrees::Parked::Removed, "{project}");
        // Another folder is asked about by itself.
        let git = repository(Path::new(&project)).unwrap();
        std::fs::write(Path::new(&other).join(".git"), format!("gitdir: {}\n", git.display())).unwrap();
        assert!(s.cleared(1, &other).is_none(), "{project}");
    }
}

#[test]
fn git_starts_with_a_yes_and_works_in_what_belongs_to_the_repository() {
    let at = Place::new("git");
    let project = at.folder("website");
    std::fs::write(at.0.join("website/a.txt"), "a\n").unwrap();
    repo(&project);
    let inner = at.folder("inner");
    repo(&inner);
    git(&project, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", &inner, "sub"]);
    let copy = at.0.join("copy").to_string_lossy().into_owned();
    git(&project, &["worktree", "add", "-q", "-b", "molly/copy", &copy]);
    let apart = at.folder("apart");
    git(&apart, &["init", "-q", "-b", "main", "--separate-git-dir", &at.0.join("apart.git").to_string_lossy()]);
    git(&apart, &["commit", "-q", "--allow-empty", "-m", "init"]);
    let apart_copy = at.0.join("apart-copy").to_string_lossy().into_owned();
    git(&apart, &["worktree", "add", "-q", "-b", "molly/apart", &apart_copy]);
    let plain = at.folder("plain");
    let mut s = at.molly("claude", &project);
    s.trust.tell_git();
    let status = |dir: &str| crate::git_actions::read_status(dir);
    let sub = format!("{project}/sub");
    let runs = |dir: &str| {
        let mut cmd = crate::agent::git_command();
        lets_git_run(cmd.current_dir(dir))
    };
    s.refresh_git();
    assert!(s.git_status().is_none() && status(&project).is_none(), "a plain folder to Molly");
    assert!(!runs(&project) && !runs(&sub) && !runs(&copy) && !runs(&format!("{project}/.git")));
    assert!(runs(&plain) && runs(&at.0.to_string_lossy()), "where there is no repository, one can be made or cloned");
    let why = crate::rail_jobs::read_changes(&project, None, Instant::now() + Duration::from_secs(5)).unwrap_err();
    assert_eq!(why, NO_GIT_YET);

    chat(&mut s, 1, "claude", &project);
    s.active_thread = Some(1);
    message(&mut s, 1);
    yes(&mut s);
    assert_eq!(s.git_status().map(|st| st.branch.as_str()), Some("main"), "it's read right after the yes");
    for dir in [&project, &sub, &copy] {
        assert!(status(dir).is_some(), "{dir}");
    }
    assert!(runs(&format!("{project}/.git")));
    assert!(!runs(&inner), "another repository is asked about by itself");
    assert!(!runs(&apart) && !runs(&apart_copy));
    s.trust.add(Folder::read(Path::new(&apart)).unwrap());
    assert!(status(&apart).is_some() && status(&apart_copy).is_some());

    for (index, dir) in [&copy, &sub, &apart, &apart_copy].into_iter().enumerate() {
        let other = at.folder(&format!("mismatched-{index}"));
        let record = record_in(&Path::new(dir).join(".git")).unwrap().canonicalize().unwrap();
        std::fs::write(Path::new(&other).join(".git"), format!("gitdir: {}\n", record.display())).unwrap();
        assert!(!runs(&other) && status(&other).is_none(), "{dir}");
        let err = crate::pull_requests::run_gh(&at.agent(), &["pr", "list"], &other).unwrap_err();
        assert_eq!(err.to_string(), NO_GIT_YET, "{dir}");
    }
    crate::worktrees::remove(&copy, true).unwrap();
    assert!(!Path::new(&copy).exists());
}

#[test]
fn a_folder_that_can_t_be_read_is_no_yes_and_the_message_stays() {
    let at = Place::new("unreadable");
    let gone = at.0.join("gone").to_string_lossy().into_owned();
    let mut s = at.molly("claude", &gone);
    chat(&mut s, 1, "claude", &gone);
    s.active_thread = Some(1);
    assert_eq!(s.copy_is_trusted(1, &Some(gone.clone())), GitStep::Unreadable);
    assert_eq!(s.restore_is_trusted(1, &Some(gone.clone())), GitStep::Unreadable);

    let failed = |s: &Molly| {
        let action = Some(crate::thread::NoticeAction::WorktreeFailed);
        s.threads[0].items.iter().any(|i| matches!(i, Item::Notice { action: a, .. } if *a == action))
    };
    s.threads[0].worktree_pending = true;
    message(&mut s, 1);
    assert!(failed(&s) && s.threads[0].held.len() == 1, "it says so, and Try again has the message");

    s.threads[0].items.clear();
    let t = &mut s.threads[0];
    (t.worktree_pending, t.worktree_parked, t.worktree_branch) = (false, true, Some("molly/gone".into()));
    s.restore_worktree(1);
    assert!(failed(&s) && s.threads[0].held.len() == 1 && s.agents.pids().is_empty());
}

#[test]
fn a_folder_can_go_on_github_before_an_agent_works_there() {
    let at = Place::new("made");
    let project = at.folder("website");
    let s = at.molly("claude", &project);
    s.trust.tell_git();
    crate::pull_requests::TEST_GH.set(Some(at.agent()));
    std::fs::write(Path::new(&project).join("a.txt"), "a\n").unwrap();
    let plan = crate::put_on_github::look(&project);
    assert!(plan.is_ok(), "{plan:?}");
    crate::git_actions::run(&project, &["init", "-q"]).unwrap();
    assert!(crate::git_actions::run(&project, &["status"]).is_err(), "one that was there already");
    repository_made(Path::new(&project));
    assert!(crate::git_actions::run(&project, &["status"]).is_ok());
    assert!(!s.trust.covers(Path::new(&project)), "an agent still needs a yes");
}

#[test]
fn pull_requests_say_what_changes_says_until_the_folder_is_trusted() {
    let at = Place::new("pull-requests");
    let project = at.folder("website");
    repo(&project);
    let mut s = at.molly("claude", &project);
    s.trust.tell_git();
    crate::pull_requests::TEST_GH.set(Some(at.agent()));
    s.route = Route::PullRequests;
    s.refresh_pull_requests();
    assert!(at.started().is_empty(), "it waits as Changes does");
    let mut rt = Runtime::new(s, crate::shell::view, (1240.0, 780.0), Env::new(false, 1.0));
    rt.set_system_reduced_motion(true);
    rt.settle_all();
    rt.frame(0.0);
    let says = |words: &str| rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains(words)));
    assert!(says(NO_GIT_YET) && !says("Couldn't load"));
}
