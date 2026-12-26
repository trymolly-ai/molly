//! A disk of its own for a test that fills one: a disk image on a Mac, a virtual disk on Windows.
//! Linux only lets an administrator make one, so there `MOLLY_SMALL_DISK` names a folder on one.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub struct SmallDisk {
    /// An empty folder on the disk.
    pub folder: PathBuf,
    disk: PathBuf,
    fill: PathBuf,
    /// Where the disk itself is, if it was made for this.
    made: Option<PathBuf>,
    _alone: MutexGuard<'static, ()>,
}

/// Systems don't take well to making two at once.
static ALONE: Mutex<()> = Mutex::new(());

/// The most a disk may hold to be filled. A real one is never that small.
const SMALL: u64 = 256 << 20;
/// What is left free on a Mac. It writes anew what it changes, so with nothing at all left it may
/// refuse to empty a file, or even to delete one. The tests write far more than this at once.
const LEFT: Option<u64> = if cfg!(target_os = "macos") { Some(256 << 10) } else { None };

/// `None` where there is none and none can be made, as on Windows without an administrator's rights.
/// That never goes unnoticed in Checks.
pub fn small_disk() -> Option<SmallDisk> {
    let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let (disk, made) = match std::env::var_os("MOLLY_SMALL_DISK") {
        Some(disk) => (PathBuf::from(disk), None),
        None => {
            let place = std::env::temp_dir().join(format!("molly-disk-{}", uuid::Uuid::now_v7()));
            let disk = place.join("disk");
            std::fs::create_dir_all(&disk).unwrap();
            if let Err(e) = system::attach(&place) {
                assert!(cfg!(target_os = "linux") || std::env::var_os("CI").is_none(), "no small disk: {e}");
                eprintln!("skipped, no small disk: {e}");
                clear(&place);
                return None;
            }
            (disk, Some(place))
        }
    };
    // From here on, dropping it detaches it, also when what follows fails.
    let folder = disk.join(uuid::Uuid::now_v7().to_string());
    let disk = SmallDisk { fill: folder.with_extension("fill"), disk, folder, made, _alone: alone };
    disk.must_be_small();
    std::fs::create_dir(&disk.folder).unwrap();
    Some(disk)
}

/// Takes away what `attach` was given, but nothing that's on a disk still there.
fn clear(place: &Path) {
    if std::fs::remove_dir(place.join("disk")).is_ok() {
        let _ = std::fs::remove_dir_all(place);
    }
}

impl SmallDisk {
    /// Before anything is written, so a real disk is never filled, whatever went wrong.
    fn must_be_small(&self) {
        let (all, _) = size(&self.disk);
        assert!(all <= SMALL, "{} is on a disk of {} MB, not on a small one", self.disk.display(), all >> 20);
    }

    /// Leaves no room for anything, or next to none on a Mac.
    pub fn fill(&self) {
        self.must_be_small();
        let mut file = File::options().create(true).append(true).open(&self.fill).unwrap();
        let pieces: &[usize] = if LEFT.is_some() { &[1 << 20, 1 << 12] } else { &[1 << 20, 1 << 12, 1] };
        for &piece in pieces {
            let bytes = vec![7; piece];
            // Each piece is on the disk before the next, so what the system says is left is true.
            while LEFT.is_none_or(|left| size(&self.disk).1 >= left + piece as u64)
                && file.write_all(&bytes).and_then(|()| if piece > 1 { file.sync_data() } else { Ok(()) }).is_ok()
            {
            }
        }
    }

    pub fn make_room(&self) {
        std::fs::remove_file(&self.fill).expect("the disk gives back what filled it");
    }
}

impl Drop for SmallDisk {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.fill);
        let _ = std::fs::remove_dir_all(&self.folder);
        let Some(place) = &self.made else { return };
        match system::detach(place) {
            Ok(()) => clear(place),
            // A second panic would end all the tests, and hide why the first one failed.
            Err(e) if std::thread::panicking() => eprintln!("{} is still attached: {e}", place.display()),
            Err(e) => panic!("{} is still attached: {e}", place.display()),
        }
    }
}

/// How many bytes the disk `folder` is on holds, and how many are free.
#[cfg(unix)]
fn size(folder: &Path) -> (u64, u64) {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).unwrap();
    // SAFETY: a zeroed statvfs is valid, and the path is NUL-terminated and lives during the call.
    let mut disk: libc::statvfs = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::statvfs(folder.as_ptr(), &mut disk) }, 0, "{}", std::io::Error::last_os_error());
    let piece = disk.f_frsize as u64;
    (disk.f_blocks as u64 * piece, disk.f_bavail as u64 * piece)
}

#[cfg(windows)]
fn size(folder: &Path) -> (u64, u64) {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(folder: *const u16, free: *mut u64, all: *mut u64, free_to_anyone: *mut u64) -> i32;
    }
    let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut all) = (0, 0);
    // SAFETY: the path ends in a zero, both numbers outlive the call, and the last may be left out.
    let known = unsafe { GetDiskFreeSpaceExW(folder.as_ptr(), &mut free, &mut all, std::ptr::null_mut()) };
    assert_ne!(known, 0, "{}", std::io::Error::last_os_error());
    (all, free)
}

#[cfg(target_os = "macos")]
mod system {
    use std::path::Path;

    fn hdiutil(args: &[&str]) -> Result<String, String> {
        let out = crate::desktop::command("/usr/bin/hdiutil").args(args).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!("hdiutil {}: {}", args[0], String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    /// A Mac that is busy with another disk says so, and takes it a moment later.
    fn patiently(mut step: impl FnMut() -> Result<(), String>) -> Result<(), String> {
        for _ in 0..9 {
            if step().is_ok() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        step()
    }

    pub fn attach(place: &Path) -> Result<(), String> {
        let (image, disk) = (place.join("disk.dmg"), place.join("disk"));
        let (image, disk) = (image.to_str().unwrap(), disk.to_str().unwrap());
        let create = ["create", "-ov", "-size", "48m", "-fs", "APFS", "-volname", "Molly test", image];
        patiently(|| hdiutil(&create).map(drop))?;
        patiently(|| {
            hdiutil(&["attach", "-nobrowse", "-mountpoint", disk, image]).map(drop).map_err(|e| {
                // It may be attached and only not in its folder.
                match detach(place) {
                    Ok(()) => e,
                    // Skipping would hide it.
                    Err(still) => panic!("{e}, and it is still attached: {still}"),
                }
            })
        })
    }

    /// Asks the system which disk it is, since one that never got to its folder can't be named by that.
    pub fn detach(place: &Path) -> Result<(), String> {
        let name = place.file_name().unwrap().to_str().unwrap();
        patiently(|| match super::attached(&hdiutil(&["info"])?, name) {
            Some(disk) => hdiutil(&["detach", "-force", &disk]).map(drop),
            None => Ok(()),
        })
    }
}

/// The disk, like `/dev/disk4`, that `hdiutil info` names first for the image with `name` in its path.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn attached(info: &str, name: &str) -> Option<String> {
    let images = info.split("\n=====");
    let mut ours = images
        .filter(|image| image.lines().any(|line| line.trim_start().starts_with("image-path") && line.contains(name)));
    let disk = ours.next()?.lines().find(|line| line.starts_with("/dev/disk"))?;
    disk.split_whitespace().next().map(str::to_owned)
}

#[cfg(windows)]
mod system {
    use std::path::Path;

    fn diskpart(place: &Path, lines: &[&str]) -> Result<(), String> {
        let script = place.join("script.txt");
        let select = format!("select vdisk file=\"{}\"", place.join("disk.vhdx").display());
        let lines = lines.iter().map(|line| if *line == "select" { select.as_str() } else { line });
        std::fs::write(&script, lines.collect::<Vec<_>>().join("\r\n")).unwrap();
        // Without an administrator's rights this doesn't start, and nothing asks for them.
        let out = crate::desktop::command("diskpart").arg("/s").arg(script).output().map_err(|e| e.to_string())?;
        if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stdout).trim().to_owned()) }
    }

    pub fn attach(place: &Path) -> Result<(), String> {
        let create = format!("create vdisk file=\"{}\" maximum=64 type=expandable", place.join("disk.vhdx").display());
        let assign = format!("assign mount=\"{}\"", place.join("disk").display());
        let format = "format fs=ntfs quick label=molly";
        // In one go: attaching selects the new disk, which selecting its file again later doesn't.
        let steps = [&create, "select", "attach vdisk", "create partition primary", format, &assign];
        diskpart(place, &steps).map_err(|e| match detach(place) {
            Ok(()) => e,
            // Skipping would hide it.
            Err(still) => panic!("{e}, and it is still attached: {still}"),
        })
    }

    /// One that was never attached, or no longer is, can't be detached either. Windows says so in
    /// its own language, but it only lets go of the file of a disk that isn't attached.
    pub fn detach(place: &Path) -> Result<(), String> {
        diskpart(place, &["select", "detach vdisk"]).or_else(|e| match std::fs::remove_file(place.join("disk.vhdx")) {
            Ok(()) => Ok(()),
            Err(gone) if gone.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(held) => Err(format!("{e} ({held})")),
        })
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use std::path::Path;

    pub fn attach(_: &Path) -> Result<(), String> {
        Err("set MOLLY_SMALL_DISK to a folder on a disk of a few megabytes".into())
    }

    pub fn detach(_: &Path) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn a_large_disk_is_never_filled() {
    let folder = std::env::temp_dir().join(format!("molly-large-disk-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir(&folder).unwrap();
    if size(&folder).0 > SMALL {
        let (disk, fill) = (folder.clone(), folder.join("fill"));
        let large = SmallDisk {
            fill,
            disk,
            folder: folder.join("none"),
            made: None,
            _alone: ALONE.lock().unwrap_or_else(|e| e.into_inner()),
        };
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| large.fill())).is_err());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "nothing was written");
    }
    std::fs::remove_dir_all(folder).unwrap();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn the_right_disk_is_detached() {
    let info = "framework       : 671\ndriver          : 671\n\
        ================================================\nimage-path      : /Users/a/Other.dmg\n\
        /dev/disk4\tGUID_partition_scheme\t\n/dev/disk5s1\t41504653\t/Volumes/Other\n\
        ================================================\nimage-path      : /private/tmp/molly-disk-1/disk.dmg\n\
        image-type      : read/write\n/dev/disk6\tGUID_partition_scheme\t\n/dev/disk7\tEF57347C\t\n";
    assert_eq!(attached(info, "molly-disk-1").as_deref(), Some("/dev/disk6"));
    assert_eq!(attached(info, "molly-disk-2"), None);
}
