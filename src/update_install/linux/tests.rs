use super::*;
use sha2::{Digest, Sha256};

fn install(
    asset: &Installer,
    archive: &Path,
    current: &Path,
    launch: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<(), &'static str> {
    prepare(asset, archive, current)?.swap(launch)
}

fn asset_json(name: &str, bytes: &[u8]) -> serde_json::Value {
    serde_json::json!({"assets": [{
        "name": name,
        "browser_download_url": format!("{}/download/v1.2.3/{name}", crate::updates::RELEASES),
        "size": bytes.len(), "digest": format!("sha256:{:x}", Sha256::digest(bytes)),
    }]})
}

#[test]
fn verified_archive_replaces_the_install_and_errors_preserve_the_running_copy() {
    let root = std::env::temp_dir().join(format!("molly-update-test-{}", uuid::Uuid::now_v7()));
    let current = root.join("molly");
    let name = "Molly-1.2.3-linux-x64";
    let package = root.join(name);
    let archive = root.join(format!("{name}.tar.gz"));
    fs::create_dir_all(&current).unwrap();
    fs::create_dir(&package).unwrap();
    let script = |p: &Path, version| {
        let exe = p.join("molly");
        fs::write(&exe, format!("#!/bin/sh\nprintf '%s' '{version}'\n")).unwrap();
        fs::set_permissions(exe, fs::Permissions::from_mode(0o755)).unwrap();
    };
    script(&current, "old");
    script(&package, "new");
    fs::write(package.join("engine-marker"), "bundled").unwrap();
    assert!(
        crate::desktop::command("tar")
            .args(["-czf"])
            .arg(&archive)
            .arg("-C")
            .arg(&root)
            .arg(name)
            .status()
            .unwrap()
            .success()
    );
    let bytes = fs::read(&archive).unwrap();
    let asset = installer(&asset_json(&format!("{name}.tar.gz"), &bytes), "v1.2.3", "1.2.3", "x86_64").unwrap();
    let run = |exe: &Path| crate::desktop::command(exe).output().unwrap().stdout;

    let mut corrupt = bytes.clone();
    corrupt[0] ^= 1;
    fs::write(&archive, corrupt).unwrap();
    assert!(install(&asset, &archive, &current, |_| panic!("corrupt archive must not launch")).is_err());
    assert_eq!(run(&current.join("molly")), b"old");

    fs::write(&archive, &bytes).unwrap();
    assert!(
        install(&asset, &archive, &current, |exe| {
            assert_eq!(run(exe), b"new");
            Err(io::Error::other("fixture: exec failed"))
        })
        .is_err()
    );
    assert_eq!(run(&current.join("molly")), b"old");
    assert!(!current.join("engine-marker").exists());

    install(&asset, &archive, &current, |exe| {
        assert_eq!(run(exe), b"new");
        Ok(())
    })
    .unwrap();
    assert_eq!(run(&current.join("molly")), b"new");
    assert!(current.join("engine-marker").is_file());
    assert!(
        !fs::read_dir(&root)
            .unwrap()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with(".molly-update-"))
    );
    fs::remove_dir_all(root).unwrap();
}

/// An installed copy that says "old", and a checked archive whose `molly` is the script `new`.
fn an_update_to(new: &str) -> (PathBuf, PathBuf, PathBuf, Installer) {
    let root = std::env::temp_dir().join(format!("molly-update-test-{}", uuid::Uuid::now_v7()));
    let (current, name) = (root.join("molly"), "Molly-1.2.3-linux-x64");
    for (folder, script) in [(&current, "#!/bin/sh\nprintf old\n"), (&root.join(name), new)] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("molly"), script).unwrap();
        fs::set_permissions(folder.join("molly"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let archive = root.join(format!("{name}.tar.gz"));
    let packed = crate::desktop::command("tar").arg("-czf").arg(&archive).arg("-C").arg(&root).arg(name).status();
    assert!(packed.unwrap().success());
    let bytes = fs::read(&archive).unwrap();
    let asset = installer(&asset_json(&format!("{name}.tar.gz"), &bytes), "v1.2.3", "1.2.3", "x86_64").unwrap();
    (root, current, archive, asset)
}

#[test]
fn an_update_that_cant_start_leaves_the_molly_there_was() {
    // What the system does with a program that needs a library or a glibc this computer lacks.
    let (root, current, archive, asset) = an_update_to("#!/bin/sh\nexit 127\n");
    let result = install(&asset, &archive, &current, |exe| crate::desktop::command(exe).spawn().map(drop));
    let left = crate::desktop::command(current.join("molly")).output().unwrap();
    fs::remove_dir_all(root).unwrap();
    assert_eq!(left.stdout, b"old", "the copy that worked is still the one installed");
    assert!(result.is_err(), "and the person is told");
}

#[test]
fn a_new_copy_has_to_run_and_finish_to_count_as_working() {
    let (root, current, ..) = an_update_to("#!/bin/sh\n");
    let exe = current.join("molly");
    let runs = |script: &str| {
        fs::write(&exe, script).unwrap();
        starts(&exe, Duration::from_millis(300))
    };
    let found = [runs("#!/bin/sh\nkill -SEGV $$\n"), runs("not a program"), runs("#!/bin/sh\nexec sleep 60\n")];
    fs::remove_dir_all(root).unwrap();
    assert_eq!(found, [false, false, false]);
    assert!(starts(Path::new("/bin/true"), Duration::from_secs(10)));
}

/// How much of `file` is only in memory, so a power cut loses it. `None` where the system can't
/// say (Linux before 6.5) or keeps the whole folder in memory.
fn not_on_disk_yet(file: &Path) -> Option<u64> {
    let file = File::open(file).unwrap();
    // SAFETY: a zeroed statfs is valid, and the descriptor is open during the call.
    let kind = unsafe {
        let mut fs: libc::statfs = std::mem::zeroed();
        assert_eq!(libc::fstatfs(file.as_raw_fd(), &mut fs), 0);
        fs.f_type
    };
    // cachestat(2) has this number on every processor. All of the file, then its five counts.
    let (range, mut pages) = ([0u64, 0], [0u64; 5]);
    // SAFETY: both buffers have the size the call reads and writes, and live during it.
    let asked = unsafe { libc::syscall(451, file.as_raw_fd(), range.as_ptr(), pages.as_mut_ptr(), 0) };
    (kind != libc::TMPFS_MAGIC && asked == 0).then_some(pages[1] + pages[2])
}

#[test]
fn an_update_is_on_the_disk_before_it_takes_the_old_mollys_place() {
    let (root, current, archive, asset) = an_update_to("#!/bin/sh\nprintf new\n");
    let mut waiting = None;
    install(&asset, &archive, &current, |exe| {
        waiting = not_on_disk_yet(exe);
        Ok(())
    })
    .unwrap();
    fs::remove_dir_all(root).unwrap();
    assert_eq!(waiting.unwrap_or(0), 0, "a power cut now would leave no Molly that opens");
}

#[test]
fn an_update_clears_what_a_cut_off_one_left_and_nothing_else() {
    let (root, current, archive, asset) = an_update_to("#!/bin/sh\n");
    let make = |name: String| {
        fs::create_dir_all(root.join(&name).join("Molly-1.2.2-linux-x64")).unwrap();
        root.join(name)
    };
    // Molly was killed while it unpacked one. Another Molly still unpacks the next.
    let left = make(format!("{STAGE}{}", uuid::Uuid::now_v7()));
    let in_use = make(format!("{STAGE}{}", uuid::Uuid::now_v7()));
    let held = File::open(&in_use).unwrap();
    held.try_lock().unwrap();
    let theirs = [make(format!("{STAGE}notes")), make("com.chloevpin.molly".into())];
    install(&asset, &archive, &current, |_| Ok(())).unwrap();
    let found = [&left, &in_use, &theirs[0], &theirs[1]].map(|folder| folder.exists());
    drop(held);
    // A program that another test starts just now has the lock too, for a moment.
    let until = Instant::now() + Duration::from_secs(10);
    while in_use.exists() && Instant::now() < until {
        clear_cut_off(&current);
        std::thread::sleep(Duration::from_millis(10));
    }
    let later = in_use.exists();
    fs::remove_dir_all(root).unwrap();
    assert_eq!(found, [false, true, true, true]);
    assert!(!later, "that one goes once its Molly is gone too");
}
