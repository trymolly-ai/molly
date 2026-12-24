//! Writing over a person's file so that it's always whole: what was there until all of the new is
//! on disk. A plain write empties the file first, and a full disk or a crash leaves it like that.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    // A link stays one: the file it names is what changes.
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let before = match OpenOptions::new().write(true).open(path) {
        Ok(file) => Some(file.metadata()?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    // A pipe or a device has nothing to keep.
    if before.as_ref().is_some_and(|m| !m.is_file()) {
        return fs::write(path, bytes);
    }
    static WRITES: AtomicU32 = AtomicU32::new(0);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // The names a disk takes end at 255 bytes.
    let short: String = name.chars().take(40).collect();
    let part = path.with_file_name(format!(
        ".{short}.molly-{}-{}",
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = match OpenOptions::new().write(true).create_new(true).open(&part) {
        Ok(file) => file,
        // A folder that takes no new files can still hold one that may change.
        Err(_) if before.is_some() => return fs::write(path, bytes),
        Err(e) => return Err(e),
    };
    let written = file
        .write_all(bytes)
        .and_then(|()| match &before {
            Some(before) => file.set_permissions(before.permissions()),
            None => Ok(()),
        })
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    if fs::rename(&part, path).is_ok() {
        return Ok(());
    }
    // Windows won't put another file in the place of one that a program holds open.
    let _ = fs::remove_file(&part);
    fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("molly-whole-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_file_is_replaced_or_made_and_nothing_is_left_beside_it() {
        let dir = folder();
        let file = dir.join("notes.txt");
        write(&file, b"one").unwrap();
        write(&file, b"second").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"second");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert!(write(&dir.join("gone/notes.txt"), b"x").is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_stays_a_link_and_a_script_can_still_run() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder();
        let (real, link) = (dir.join("run.sh"), dir.join("link"));
        fs::write(&real, "old").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o750)).unwrap();
        std::os::unix::fs::symlink("run.sh", &link).unwrap();
        write(&link, b"new").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read(&real).unwrap(), b"new");
        assert_eq!(fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o750);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_nobody_may_change_stays() {
        let dir = folder();
        let file = dir.join("kept.txt");
        fs::write(&file, "kept").unwrap();
        let open = fs::metadata(&file).unwrap().permissions();
        let mut locked = open.clone();
        locked.set_readonly(true);
        fs::set_permissions(&file, locked).unwrap();
        assert!(write(&file, b"new").is_err());
        assert_eq!(fs::read(&file).unwrap(), b"kept");
        fs::set_permissions(&file, open).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    /// `MOLLY_SMALL_DISK` is a folder on a disk of a few megabytes.
    #[test]
    #[ignore = "needs a small disk to fill"]
    fn a_full_disk_leaves_the_file_as_it_was() {
        let dir = std::path::PathBuf::from(std::env::var("MOLLY_SMALL_DISK").unwrap());
        let (file, fill) = (dir.join("notes.txt"), dir.join("fill"));
        fs::write(&file, "what I wrote").unwrap();
        let mut filling = fs::File::create(&fill).unwrap();
        while filling.write_all(&[0; 4096]).is_ok() {}
        let long = vec![b'x'; 1 << 20];
        assert!(write(&file, &long).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"what I wrote");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2, "nothing half written is left");
        assert!(fs::write(&file, &long).is_err());
        assert_ne!(fs::read(&file).unwrap(), b"what I wrote", "a plain write loses it");
        fs::remove_file(fill).unwrap();
    }
}
