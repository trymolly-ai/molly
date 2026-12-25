//! What the question goes by, on every system: these start no stand-in programs.

use super::*;
use crate::tests::hermetic;

struct Place(PathBuf);

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Place {
    fn new(name: &str) -> Place {
        let root = std::env::temp_dir().join(format!("molly-trust-all-{name}-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        Place(root)
    }

    /// As a person picks it: not in the system's own long form.
    fn folder(&self, name: &str) -> String {
        std::fs::create_dir_all(self.0.join(name)).unwrap();
        self.0.join(name).to_string_lossy().into_owned()
    }
}

fn git(dir: &str, args: &[&str]) {
    let who =
        ["-c", "user.name=T", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "protocol.file.allow=always"];
    let out = crate::desktop::command("git").args(who).args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn repo(dir: &str) {
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
}

/// Molly with one chat in `project`, and nothing trusted.
fn molly(project: &str) -> Molly {
    let mut s = hermetic();
    s.trust.everything = false;
    s.projects.push(crate::state::Project { id: 1, name: "website".into(), path: project.into() });
    let mut t = Thread::new(1, "Chat".into(), Some(1));
    (t.provider, t.cwd) = ("claude".into(), Some(project.into()));
    s.threads.push(t);
    s.trust.tell_git();
    s
}

fn runs(dir: &str) -> bool {
    lets_git_run(crate::agent::git_command().current_dir(dir))
}

fn yes(s: &mut Molly, folder: &str) {
    s.trust.add(Folder::read(Path::new(folder)).unwrap());
}

#[test]
fn a_yes_covers_the_folder_however_its_written_and_no_other() {
    let at = Place::new("written");
    let project = at.folder("Website");
    let other = at.folder("Website-2");
    std::fs::create_dir_all(Path::new(&project).join("src")).unwrap();
    let mut s = molly(&project);
    assert!(s.cleared(1, &project).is_none() && s.untrusted(1).is_some());
    yes(&mut s, &project);
    let given = s.cleared(1, &project).unwrap();
    assert!(given.fits(crate::desktop::command("git").current_dir(&project)));
    assert!(!given.fits(crate::desktop::command("git").current_dir(&other)));
    let mut same = vec![format!("{project}/"), format!("{project}/src/.."), format!("{project}/.")];
    same.push(Path::new(&project).canonicalize().unwrap().to_string_lossy().into_owned());
    if Path::new(&project.to_uppercase()).exists() {
        same.extend([project.to_uppercase(), project.to_lowercase()]);
    }
    if cfg!(windows) {
        same.push(project.replace('\\', "/"));
    }
    for same in same {
        assert!(s.trust.covers(Path::new(&same)), "{same}");
    }
    for no in [&other, &at.0.to_string_lossy().into_owned()] {
        assert!(!s.trust.covers(Path::new(no)), "{no}");
    }
}

#[test]
fn a_yes_is_kept_and_a_folder_put_in_its_place_is_asked_about() {
    let at = Place::new("kept");
    let project = at.folder("website");
    let mut s = molly(&project);
    yes(&mut s, &project);
    let saved = serde_json::to_string(&s.trust.to_save().unwrap()).unwrap();
    let read = || {
        let mut from = serde_json::Deserializer::from_str(&saved);
        let mut again = molly(&project);
        again.trust.folders = kept(&mut from).unwrap().unwrap().folders;
        again.trust.covers(Path::new(&project))
    };
    assert!(read(), "{saved}");
    let aside = at.0.join("aside");
    std::fs::rename(&project, &aside).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    std::fs::create_dir(&project).unwrap();
    // Windows can give a new folder the dates of the one that just had its name.
    assert!(cfg!(windows) || !read(), "moved away, and another one made");
    std::fs::remove_dir(&project).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    std::fs::create_dir(&project).unwrap();
    assert!(cfg!(windows) || !read(), "deleted, and made again");
    std::fs::remove_dir(&project).unwrap();
    std::fs::rename(&aside, &project).unwrap();
    assert!(read(), "the same one, back");
}

#[test]
fn git_waits_for_a_yes_and_works_in_copies_and_submodules() {
    let at = Place::new("git");
    let (project, inner, plain) = (at.folder("website"), at.folder("inner"), at.folder("plain"));
    repo(&project);
    repo(&inner);
    // As `git submodule add` leaves it, without the shell script that is.
    let modules = Path::new(&project).join(".git").join("modules");
    std::fs::create_dir_all(&modules).unwrap();
    let made = at.folder("website/sub");
    git(&project, &["init", "-q", "-b", "main", "--separate-git-dir", ".git/modules/sub", "sub"]);
    git(&made, &["commit", "-q", "--allow-empty", "-m", "init"]);
    git(&made, &["config", "core.worktree", "../../../sub"]);
    std::fs::write(Path::new(&made).join(".git"), "gitdir: ../.git/modules/sub\n").unwrap();
    let copy = at.0.join("copy").to_string_lossy().into_owned();
    git(&project, &["worktree", "add", "-q", "-b", "molly/copy", &copy]);
    let sub = Path::new(&project).join("sub").to_string_lossy().into_owned();
    let mut s = molly(&project);
    for dir in [&project, &copy, &sub, &inner] {
        assert!(!runs(dir) && crate::git_actions::read_status(dir).is_none(), "{dir}");
    }
    assert!(runs(&plain), "no repository there");
    yes(&mut s, &project);
    for dir in [&project, &copy, &sub] {
        assert!(runs(dir), "{dir}");
        assert!(crate::git_actions::read_status(dir).is_some(), "{dir}");
    }
    assert!(!runs(&inner));
    s.threads[0].worktree_branch = Some("molly/copy".into());
    assert!(s.cleared(1, &copy).is_some(), "a copy goes by its project");
    let stray = at.folder("stray");
    std::fs::copy(Path::new(&copy).join(".git"), Path::new(&stray).join(".git")).unwrap();
    assert!(!runs(&stray) && s.cleared(1, &stray).is_none(), "one that only says so doesn't");
    crate::worktrees::remove(&copy, true).unwrap();
    assert!(!Path::new(&copy).exists());
}

#[test]
fn the_question_names_the_folder_as_a_person_knows_it() {
    let at = Place::new("named");
    let project = at.folder("website");
    let mut s = molly(&project);
    s.threads[0].held.push(Prompt::new("Hi", Vec::new()));
    s.active_thread = Some(1);
    s.trust.waiting.insert(1, false);
    let folder = Folder::read(Path::new(&project)).unwrap();
    s.open_question(folder, 1);
    let mut rt = rune::Runtime::new(s, crate::shell::view, (1240.0, 780.0), rune::Env::new(false, 1.0));
    rt.frame(0.0);
    let says = crate::tests::texts_in(&rt, "dialog-trust-folder");
    assert!(says.iter().any(|line| line.contains("website")), "{says:?}");
    assert!(!says.iter().any(|line| line.contains(r"\\?\")), "{says:?}");
}

#[test]
fn a_restore_cut_off_waits_for_the_yes_and_then_finishes() {
    let at = Place::new("cut");
    let project = at.folder("website");
    git(&project, &["init", "-q", "-b", "main"]);
    git(&project, &["config", "core.autocrlf", "false"]);
    let write = |file: &str, text: &str| std::fs::write(Path::new(&project).join(file), text).unwrap();
    let read = |file: &str| std::fs::read_to_string(Path::new(&project).join(file)).unwrap();
    let heads = ["old\n", "work\n"].map(|text| {
        ["back", "half", "next", "mine"].iter().for_each(|f| write(f, text));
        git(&project, &["add", "."]);
        git(&project, &["commit", "-q", "-m", "x"]);
        let out = crate::desktop::command("git").args(["-C", &project, "rev-parse", "HEAD"]).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    });
    write("back", "old\n");
    write("half", "ol");
    let mut s = molly(&project);
    git(&project, &["update-ref", &format!("{}-restoring", s.ref_prefix(1)), &heads[1]]);
    let work = serde_json::json!({ "thread": 1, "dir": project, "to": heads[0], "step": { "Restore": "hello" } });
    s.checkpoints.underway = Some(serde_json::from_value(work).unwrap());
    s.finish_restore();
    s.drain_jobs();
    assert!(s.checkpoints.underway.is_some() && s.checkpoints.restoring.is_none());
    assert_eq!(read("half"), "ol");
    write("mine", "written since\n");
    yes(&mut s, &project);
    s.finish_restore();
    let end = Instant::now() + Duration::from_secs(30);
    while s.checkpoints.underway.is_some() && Instant::now() < end {
        s.drain_jobs();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(s.checkpoints.underway.is_none());
    assert_eq!(["back", "half", "next", "mine"].map(read), ["old\n", "old\n", "old\n", "written since\n"]);
}

/// A folder reached by a link can have a name that isn't text.
#[test]
fn a_folder_whose_name_isnt_text_doesnt_stop_saving() {
    #[cfg(unix)]
    let name = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"bad\xff").to_owned();
    #[cfg(windows)]
    let name = <std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&[98, 0xD800, 99]);
    let folder = Folder {
        path: std::env::temp_dir().join(name),
        mark: Folder::read(&std::env::temp_dir()).unwrap().mark,
        repo: None,
    };
    let mut s = molly("x");
    s.trust.add(folder);
    assert!(serde_json::to_string(&s.trust.to_save().unwrap()).is_ok());
}

#[test]
fn a_copy_is_followed_to_the_project_it_was_made_from() {
    let place = Place::new("led");
    let (project, copy) = (place.folder("shop"), place.0.join("copy"));
    repo(&project);
    git(&project, &["worktree", "add", "-q", copy.to_str().unwrap()]);
    let known = Known::default();
    let found = known.copied_repository(&copy, Some(Path::new(&project)));
    assert!(found.is_some() && found == known.repository(Path::new(&project)));
    let here = copy.join("a");
    assert_eq!(known.led(here.clone(), &copy, None), Some(here));
}

/// By the paths alone: there's no such computer.
#[cfg(windows)]
#[test]
fn a_copy_of_a_shared_project_is_followed_once_the_project_is_known() {
    let place = Place::new("led-shared");
    let copy = place.folder("copy");
    let record = Path::new("//nas/work/shop/.git/worktrees/copy");
    std::fs::write(Path::new(&copy).join(".git"), format!("gitdir: {}\n", record.display())).unwrap();
    let copy = Path::new(&copy);
    assert_eq!(named_in(&copy.join(".git")).as_deref(), Some(record));
    let shop = Path::new(r"\\nas\work\shop");
    let trusted =
        |path: &str| Known { folders: vec![Folder { path: path.into(), mark: None, repo: None }], ..Known::default() };
    let follows = |known: &Known, project| known.led(record.into(), copy, project).is_some();
    assert!(follows(&trusted(r"\\?\UNC\nas\work\shop"), None));
    assert!(follows(&Known { ran: [shop.into()].into(), ..Known::default() }, None));
    assert!(follows(&Known::default(), Some(shop)));
    assert!(follows(&Known { ran: [copy.into()].into(), ..Known::default() }, None), "the copy has a yes itself");
    // Anything else waits for the question.
    for known in [Known::default(), trusted(r"\\?\C:\shop")] {
        assert!(!follows(&known, None) && !follows(&known, Some(Path::new(r"C:\shop"))));
        assert!(!known.lets_git_into(copy));
        assert_eq!(known.copied_repository(copy, None), None);
        assert!(!covered(&known.folders, &known.ran, copy));
    }
}

/// By the paths alone, as above.
#[cfg(windows)]
#[test]
fn a_repository_kept_apart_is_known_by_the_trusted_folder_that_names_it() {
    let place = Place::new("apart");
    let (project, copy) = (place.folder("app"), place.folder("copy"));
    let names = |link: &str| std::fs::write(Path::new(&project).join(".git"), format!("gitdir: {link}\n")).unwrap();
    let known = Known { ran: [PathBuf::from(&project)].into(), ..Known::default() };
    let copy = Path::new(&copy);
    let follows = |known: &Known, link: &str| known.led(link.into(), copy, None).is_some();
    for (link, repo) in [
        ("//nas/work/shop/.git/modules/app", "//nas/work/shop/.git/modules/app"),
        ("//nas/work/shop/.git/worktrees/app", "//nas/work/shop/.git"),
        ("//nas/work/store/app.git", "//nas/work/store/app.git"),
    ] {
        names(link);
        let record = format!("{repo}/worktrees/copy");
        assert!(follows(&known, &record) && !follows(&Known::default(), &record), "{link}");
        for other in ["//nas/work/other/.git/worktrees/copy", "//other/work/shop/.git/worktrees/copy"] {
            assert!(!follows(&known, other), "{link}: {other}");
            std::fs::write(copy.join(".git"), format!("gitdir: {other}\n")).unwrap();
            assert!(!known.lets_git_into(copy) && !covered(&known.folders, &known.ran, copy), "{link}: {other}");
        }
    }
    // A yes that no longer holds, because the folder has another `.git` now, opens nothing.
    let record = "//nas/work/store/app.git/worktrees/copy";
    let mut was = Folder::read(Path::new(&project)).unwrap();
    let yes = |folder: &Folder| Known { folders: vec![folder.clone()], ..Known::default() };
    assert!(follows(&yes(&Folder::read(Path::new(&project)).unwrap()), record));
    was.repo = Some(Mark { number: Some(1), born: None });
    assert!(!follows(&yes(&was), record));
}
