use super::*;
use crate::tests::hermetic;

/// A folder of its own, with every link in its path followed.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("molly-drives-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// `at` is where drives appear, and these are connected.
fn drives(at: &Path, connected: &[&str]) -> Drives {
    Drives {
        places: vec![Place { at: at.into(), only_drives: true }],
        listed: Vec::new(),
        mounted: std::iter::once(PathBuf::from("/")).chain(connected.iter().map(|name| at.join(name))).collect(),
    }
}

const UNPLUGGED: Found = Found::Away(Away::Unplugged);

#[test]
fn only_a_folder_deleted_from_a_drive_that_is_there_is_gone() {
    let at = folder("rule");
    let work = at.join("Archive/work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(at.join("Archive/notes.txt"), "").unwrap();
    let find = |folder: &Path, connected: &[&str]| find(folder, None, || drives(&at, connected));

    assert_eq!(find(&work, &["Archive"]), Found::There);
    assert_eq!(find(&at.join("Archive/other"), &["Archive"]), Found::Gone);
    assert_eq!(find(&at.join("Archive/notes.txt"), &["Archive"]), Found::Gone, "a file isn't a folder");
    assert_eq!(find(&at.join("Archive/notes.txt/work"), &["Archive"]), Found::Gone);
    assert_eq!(find(&at.join("Backup/work"), &["Archive"]), UNPLUGGED);
    // Renamed: nothing says that it's the same drive.
    std::fs::rename(at.join("Archive"), at.join("Archive 2")).unwrap();
    assert_eq!(find(&work, &["Archive 2"]), UNPLUGGED);
    // On the startup disk.
    let home = folder("rule-home");
    assert_eq!(find(&home.join("work"), &[]), Found::Gone);
    for dir in [at, home] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_folder_a_drive_left_behind_is_not_the_drive() {
    let at = folder("left-behind");
    let drive = at.join("Archive");
    std::fs::create_dir_all(&drive).unwrap();
    let find = |folder: &Path, connected: &[&str]| find(folder, None, || drives(&at, connected));
    assert_eq!(find(&drive, &[]), UNPLUGGED, "the drive itself is the project");
    assert_eq!(find(&drive.join("work"), &[]), UNPLUGGED);
    assert_eq!(find(&drive, &["Archive"]), Found::There, "an empty drive is a drive");
    std::fs::create_dir_all(drive.join("work")).unwrap();
    assert_eq!(find(&drive.join("work"), &[]), UNPLUGGED, "nothing in it: only the place was kept");
    std::fs::write(drive.join("work/notes.txt"), "").unwrap();
    assert_eq!(find(&drive.join("work"), &[]), Found::There, "whatever it is, it can be worked in");
    let _ = std::fs::remove_dir_all(at);
}

/// A drive can come or go between the look at the folder and the look at the drives.
#[test]
fn a_drive_plugged_in_or_out_during_a_look_is_never_a_deleted_folder() {
    let at = folder("during");
    let work = at.join("Archive/work");
    std::fs::create_dir_all(at.join("elsewhere/work")).unwrap();
    let asked = std::cell::Cell::new(0);
    let coming = || {
        if asked.replace(asked.get() + 1) == 0 {
            plug_in(&at);
        }
        drives(&at, &["Archive"])
    };
    assert_eq!(find(&work, None, coming), Found::There);
    std::fs::remove_dir_all(&work).unwrap();
    asked.set(0);
    let going = || drives(&at, if asked.replace(asked.get() + 1) == 0 { &["Archive"] } else { &[] });
    assert_eq!(find(&work, None, going), UNPLUGGED);
    let _ = std::fs::remove_dir_all(at);
}

/// `/mnt` holds drives and people's own folders alike.
#[test]
fn a_folder_of_ones_own_beside_drives_can_be_deleted() {
    let at = folder("shared");
    std::fs::create_dir_all(at.join("own/other")).unwrap();
    std::fs::create_dir_all(at.join("usb")).unwrap();
    let shared = || Drives {
        places: vec![Place { at: at.clone(), only_drives: false }],
        listed: Vec::new(),
        mounted: vec!["/".into()],
    };
    assert_eq!(find(&at.join("own/work"), None, shared), Found::Gone);
    assert_eq!(find(&at.join("usb/work"), None, shared), UNPLUGGED, "an empty one waits for its drive");
    assert_eq!(find(&at.join("own"), None, shared), Found::There);
    let _ = std::fs::remove_dir_all(at);
}

#[cfg(unix)]
#[test]
fn a_link_to_a_drive_goes_with_the_drive() {
    let (at, home) = (folder("links"), folder("links-home"));
    let link = home.join("work");
    std::os::unix::fs::symlink(at.join("Archive/work"), &link).unwrap();
    let find = |connected: &[&str]| find(&link, None, || drives(&at, connected));
    assert_eq!(find(&[]), UNPLUGGED);
    assert_eq!(find(&["Archive"]), Found::Gone, "the drive is there and the folder isn't");
    std::fs::create_dir_all(at.join("Archive/work")).unwrap();
    assert_eq!(find(&[]), UNPLUGGED, "it leads to the empty folder a drive left behind");
    std::fs::remove_dir_all(at.join("Archive")).unwrap();
    // By way of another link, and one that leads to itself.
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(
        "../".to_owned() + at.file_name().unwrap().to_str().unwrap() + "/Archive",
        home.join("drive"),
    )
    .unwrap();
    std::os::unix::fs::symlink("drive/work", &link).unwrap();
    assert_eq!(find(&[]), UNPLUGGED);
    let round = home.join("round");
    std::os::unix::fs::symlink(&round, &round).unwrap();
    assert_eq!(resolved(&round.join("a")).file_name().unwrap(), "a", "it ends");
    for dir in [at, home] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_drive_put_somewhere_of_its_own_is_known_from_before_or_from_the_system_s_list() {
    let at = folder("custom");
    let nowhere = || Drives { places: Vec::new(), listed: Vec::new(), mounted: vec!["/".into()] };
    assert_eq!(find(&at.join("work"), None, nowhere), Found::Gone);
    assert_eq!(find(&at.join("work"), Some(&at), nowhere), UNPLUGGED, "it was on a drive that isn't there now");
    let connected = || Drives { mounted: vec!["/".into(), at.clone()], ..nowhere() };
    assert_eq!(find(&at.join("work"), Some(&at), connected), Found::Gone);
    let listed = || Drives { listed: vec![at.clone()], ..nowhere() };
    assert_eq!(find(&at.join("work"), None, listed), UNPLUGGED);
    let _ = std::fs::remove_dir_all(at);
}

#[test]
fn linux_s_lists_are_read() {
    let mounts = "22 1 8:2 / / rw,relatime shared:1 - ext4 /dev/sda2 rw\n\
        90 22 0:48 / /srv/auto rw - autofs systemd-1 rw\n\
        97 22 8:17 / /media/ada/My\\040Drive rw,nosuid shared:52 - vfat /dev/sdb1 rw\n";
    assert_eq!(mount_points(mounts), [PathBuf::from("/"), "/media/ada/My Drive".into()]);
    let fstab = "# <file system> <mount point>\nUUID=1 / ext4 defaults 0 1\nUUID=2 none swap sw 0 0\n  //nas/work\t/srv/my\\040work cifs noauto 0 0\n\n";
    assert_eq!(fstab_points(fstab), [PathBuf::from("/"), "/srv/my work".into()]);
}

/// A project on a made-up drive called Archive, with a chat in it, looked at once.
fn on_a_drive(name: &str) -> (Molly, PathBuf) {
    let at = folder(name);
    let work = at.join("Archive/work");
    std::fs::create_dir_all(work.join(".git")).unwrap();
    std::fs::write(work.join(".git/HEAD"), "ref: refs/heads/spring\n").unwrap();
    let mut s = hermetic();
    s.projects = vec![Project { id: 41, name: "Field notes".into(), path: work.to_string_lossy().into_owned() }];
    s.removed_projects.clear();
    s.threads = vec![Thread::new(7, "Sort the photographs".into(), Some(41))];
    s.active_project = Some(41);
    s.active_thread = Some(7);
    s.look_at_projects(|| drives(&at, &["Archive"]));
    (s, at)
}

fn unplug(at: &Path) {
    std::fs::rename(at.join("Archive"), at.join("elsewhere")).unwrap();
}

fn plug_in(at: &Path) {
    std::fs::rename(at.join("elsewhere"), at.join("Archive")).unwrap();
}

#[test]
fn a_project_whose_drive_is_unplugged_stays_and_works_again_once_it_is_back() {
    let (mut s, at) = on_a_drive("stays");
    assert_eq!(s.project_branches.get(&41).map(String::as_str), Some("spring"));
    s.project_icons.insert(41, Some("logo.svg".into()));
    s.collapsed_projects.insert(41);

    unplug(&at);
    s.look_at_projects(|| drives(&at, &[]));
    assert_eq!(s.project_away(41), Some(Away::Unplugged));
    assert_eq!((s.projects.len(), s.removed_projects.len(), s.active_thread), (1, 0, Some(7)));
    assert_eq!(s.chat_away(Some(7)), Some(Away::Unplugged));
    assert_eq!((s.workspace_root(), s.terminal_cwd()), (None, None), "never the home folder in its place");
    assert_eq!(s.project_branches.get(&41).map(String::as_str), Some("spring"));
    assert!(!at.join("Archive").exists(), "nothing made the folder");

    plug_in(&at);
    s.look_at_projects(|| drives(&at, &["Archive"]));
    assert_eq!(s.project_away(41), None);
    assert!(s.workspace_root().is_some());
    assert_eq!(s.project_icons.get(&41), Some(&Some("logo.svg".into())));
    assert!(s.collapsed_projects.contains(&41));
    let _ = std::fs::remove_dir_all(at);
}

#[test]
fn a_project_deleted_while_its_drive_was_away_leaves_once_the_drive_is_back() {
    let (mut s, at) = on_a_drive("deleted");
    unplug(&at);
    s.look_at_projects(|| drives(&at, &[]));
    std::fs::remove_dir_all(at.join("elsewhere/work")).unwrap();
    plug_in(&at);
    s.look_at_projects(|| drives(&at, &["Archive"]));
    assert!(s.projects.is_empty());
    assert_eq!(s.project_folders.left, BTreeSet::from([41]));
    assert_eq!(s.threads.len(), 1, "its chats are kept");
    assert!(!s.project_folders.there(&at.join("Archive/work").to_string_lossy()), "nothing is started in it");

    // Taken back out of the Trash.
    std::fs::create_dir_all(at.join("Archive/work")).unwrap();
    s.look_at_projects(|| drives(&at, &["Archive"]));
    assert_eq!((s.projects.len(), s.removed_projects.len()), (1, 0));
    assert!(s.project_folders.left.is_empty());
    let _ = std::fs::remove_dir_all(at);
}

#[test]
fn a_project_removed_by_hand_stays_removed() {
    let (mut s, at) = on_a_drive("by-hand");
    let project = s.projects.remove(0);
    s.removed_projects.push(project);
    s.look_at_projects(|| drives(&at, &["Archive"]));
    assert!(s.projects.is_empty(), "its folder is there, and was all along");
    let _ = std::fs::remove_dir_all(at);
}

#[test]
fn a_message_to_an_away_project_stays_in_the_box() {
    let (mut s, at) = on_a_drive("message");
    unplug(&at);
    s.look_at_projects(|| drives(&at, &[]));
    s.composer = rune::TextEdit::new("By year, then by place");
    s.send_composer();
    assert_eq!(s.composer.text, "By year, then by place");
    assert!(s.threads[0].items.is_empty() && s.threads[0].held.is_empty());
    assert!(!at.join("Archive").exists());
    let _ = std::fs::remove_dir_all(at);
}

/// What a schedule or a workflow sends has no box to stay in.
#[test]
fn a_message_sent_by_itself_waits_in_the_chat() {
    let (mut s, at) = on_a_drive("held");
    unplug(&at);
    s.look_at_projects(|| drives(&at, &[]));
    let prompt = Prompt { text: "The weekly summary".into(), ..Default::default() };
    assert!(s.hold_for_drive(7, prompt).is_none());
    assert!(keeps_message(&s.threads[0]));
    assert!(matches!(s.threads[0].items.last(), Some(Item::Notice { text, .. })
        if text == "Connect the drive with this project to continue. Your message waits until then."));
    plug_in(&at);
    s.look_at_projects(|| drives(&at, &["Archive"]));
    assert!(s.threads[0].held.is_empty(), "it went out");
    assert!(
        !s.threads[0]
            .items
            .iter()
            .any(|item| matches!(item, Item::Notice { action: Some(NoticeAction::FolderMissing), .. }))
    );
    let _ = std::fs::remove_dir_all(at);
}

/// Molly was closed as the drive came back, so nothing is away when it opens again.
#[test]
fn a_waiting_message_goes_out_after_a_restart_with_the_drive_there() {
    let (mut s, at) = on_a_drive("restart");
    unplug(&at);
    s.look_at_projects(|| drives(&at, &[]));
    assert!(s.hold_for_drive(7, Prompt { text: "The weekly summary".into(), ..Default::default() }).is_none());
    plug_in(&at);
    let saved = std::mem::take(&mut s.project_folders);
    s.project_folders = ProjectFolders { left: saved.left, drives: saved.drives, ..Default::default() };
    s.threads[0].provider = "claude".into();
    for p in &mut s.providers {
        (p.path, p.enabled) = (None, true);
    }
    s.look_at_projects(|| drives(&at, &["Archive"]));
    assert!(keeps_message(&s.threads[0]), "its agent hasn't been found yet");
    for p in &mut s.providers {
        (p.path, p.installed) = (Some("/nonexistent/agent".into()), true);
    }
    s.look_at_projects(|| drives(&at, &["Archive"]));
    assert!(!s.threads[0].waiting_for_folder());
    let _ = std::fs::remove_dir_all(at);
}

/// Before the next look has noticed.
#[test]
fn a_send_right_after_a_folder_was_deleted_knows_that_it_is_gone() {
    let (mut s, at) = on_a_drive("just-deleted");
    let work = at.join("Archive/work");
    assert!(s.project_folders.there(&work.to_string_lossy()));
    std::fs::remove_dir_all(&work).unwrap();
    assert_eq!(s.waits_for_one_of(Some(7), || drives(&at, &["Archive"])), None, "no drive to wait for");
    assert!(!s.project_folders.there(&work.to_string_lossy()));
    let _ = std::fs::remove_dir_all(at);
}

/// Nothing looks for a folder that is in no project: the chat asks for another one.
#[test]
fn a_message_for_a_folder_outside_every_project_is_not_kept_for_a_drive() {
    let (mut s, at) = on_a_drive("outside");
    s.threads[0].cwd = Some(at.join("Backup/loose").to_string_lossy().into_owned());
    assert!(s.hold_for_drive(7, Prompt { text: "Go on".into(), ..Default::default() }).is_some());
    assert!(s.threads[0].held.is_empty());
    let _ = std::fs::remove_dir_all(at);
}

/// Only what is on the drive that doesn't answer is held up by it.
#[test]
fn a_look_stuck_on_one_drive_lets_the_next_go_on_without_it() {
    let (mut s, at) = on_a_drive("stuck");
    let home = folder("stuck-home");
    s.projects.push(Project { id: 42, name: "Website".into(), path: home.to_string_lossy().into_owned() });
    let here = || drives(&at, &["Archive"]);
    let (asks, _) = s.folders_to_look_for(&here());
    let look = Look { asks: Arc::new(asks), desk: Arc::default() };
    look.desk().at = Some((0, Instant::now()));
    s.project_folders.stuck.push(look);
    let (asks, waiting) = s.folders_to_look_for(&here());
    assert_eq!(waiting, [41]);
    assert_eq!(asks.iter().map(|ask| ask.id).collect::<Vec<_>>(), [42]);
    let drive = &s.project_folders.stuck[0];
    assert!(
        drive.holds_up(&at.join("Archive/other").to_string_lossy(), &here(), Duration::ZERO),
        "what else is on it waits too"
    );
    assert!(!drive.holds_up(&home.to_string_lossy(), &here(), Duration::ZERO));
    assert!(s.folder_is_away(41, Away::Silent));

    // It answers after all.
    let answer = s.project_folders.stuck[0].asks[0].look(here);
    {
        let mut desk = s.project_folders.stuck[0].desk();
        desk.seen.push(answer);
        desk.done = true;
    }
    assert!(s.land_looks(PATIENCE));
    assert_eq!(s.project_away(41), None);
    assert!(s.project_folders.stuck.is_empty());
    for dir in [at, home] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Typing asks whether the chat's folder is there many times a letter, and a slow drive takes its
/// time over every answer.
#[test]
fn a_folder_in_use_is_asked_for_once_between_looks() {
    let at = std::env::temp_dir().join(format!("molly-known-{}", uuid::Uuid::now_v7()));
    let [copy, other] = ["copy", "other"].map(|name| at.join(name));
    let [dir, unused] = [&copy, &other].map(|p| p.to_string_lossy().into_owned());
    for folder in [&copy, &other] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let mut folders = ProjectFolders::default();
    let look = |folders: &mut ProjectFolders| {
        let looks = folders.known.get_mut().look();
        let asked = looks.len();
        for look in looks {
            look();
        }
        (asked, !folders.known.get_mut().land().is_empty())
    };
    // Nothing looks again yet, so every answer is the disk's own.
    assert!(folders.there(&dir));
    std::fs::remove_dir(&copy).unwrap();
    assert!(!folders.there(&dir));

    assert_eq!(look(&mut folders), (0, false));
    assert!(!folders.there(&dir));
    std::fs::create_dir(&copy).unwrap();
    assert!(folders.there(&dir) && folders.there(&unused), "one made just now is seen at once");
    std::fs::remove_dir(&copy).unwrap();
    assert!(folders.there(&dir), "the disk isn't asked again before the next look");
    assert_eq!(look(&mut folders), (2, true));
    assert!(!folders.there(&dir), "the look found it gone");
    assert_eq!(look(&mut folders), (0, false), "what nobody asks about isn't looked at");

    // A drive that doesn't answer is waited for once, and away from the window.
    std::fs::create_dir(&copy).unwrap();
    assert!(folders.there(&dir));
    let waiting = folders.known.get_mut().look();
    assert!(folders.there(&dir) && folders.there(&unused));
    assert_eq!(folders.known.get_mut().look().len(), 1, "only the other one");
    drop(waiting);
    std::fs::remove_dir_all(at).unwrap();
}

/// The Files, Changes and terminal tabs ask through here.
#[test]
fn the_tools_folder_is_asked_for_once_between_looks() {
    let copy = std::env::temp_dir().join(format!("molly-known-copy-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&copy).unwrap();
    let mut s = hermetic();
    let mut t = Thread::new(7, "Chat".into(), None);
    (t.cwd, t.worktree_branch) = (Some(copy.to_string_lossy().into_owned()), Some("molly/copy".into()));
    s.threads.push(t);
    s.active_thread = Some(7);
    s.project_folders.known.get_mut().kept = true;
    assert!(s.workspace_root().is_some() && s.chat_folder_path(7).is_some());
    std::fs::remove_dir(&copy).unwrap();
    assert!(s.workspace_root().is_some() && s.chat_folder_path(7).is_some());
    // A terminal opened there before the next look isn't given up on for good.
    let dir = copy.to_string_lossy().into_owned();
    s.term_started.insert(dir.clone());
    s.term_error = Some((dir.clone(), "gone".into()));
    for look in s.project_folders.known.get_mut().look() {
        look();
    }
    assert!(s.land_known());
    assert!(s.term_error.is_none() && !s.term_started.contains(&dir));
    assert!(s.workspace_root().is_none() && s.chat_folder_path(7).is_none());
}
