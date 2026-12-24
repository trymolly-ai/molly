use super::*;
use sha2::{Digest, Sha256};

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
