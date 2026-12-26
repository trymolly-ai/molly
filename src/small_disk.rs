//! A disk of its own for a test that fills one: a disk image on a Mac, a virtual disk on Windows.
//! Linux only lets an administrator make one, so there `MOLLY_SMALL_DISK` names a folder on one.

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

pub struct SmallDisk {
    /// An empty folder on the disk.
    pub folder: PathBuf,
    fill: PathBuf,
    /// Where the disk itself is, if it was made for this.
    made: Option<PathBuf>,
    _alone: MutexGuard<'static, ()>,
}

/// `None` where there is none and none can be made, as on Windows without an administrator's rights.
/// That never goes unnoticed in Checks.
pub fn small_disk() -> Option<SmallDisk> {
    // Systems don't take well to making two at once.
    static ALONE: Mutex<()> = Mutex::new(());
    let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let (disk, made) = match std::env::var_os("MOLLY_SMALL_DISK") {
        Some(disk) => (PathBuf::from(disk), None),
        None => {
            let place = std::env::temp_dir().join(format!("molly-disk-{}", uuid::Uuid::now_v7()));
            let disk = place.join("disk");
            std::fs::create_dir_all(&disk).unwrap();
            if let Err(e) = system::attach(&place) {
                let _ = std::fs::remove_dir_all(place);
                assert!(cfg!(target_os = "linux") || std::env::var_os("CI").is_none(), "no small disk: {e}");
                eprintln!("skipped, no small disk: {e}");
                return None;
            }
            (disk, Some(place))
        }
    };
    let folder = disk.join(uuid::Uuid::now_v7().to_string());
    let disk = SmallDisk { fill: disk.join("fill"), folder, made, _alone: alone };
    std::fs::create_dir(&disk.folder).unwrap();
    Some(disk)
}

impl SmallDisk {
    /// Leaves no room for anything.
    pub fn fill(&self) {
        let mut file = File::options().create(true).append(true).open(&self.fill).unwrap();
        for size in [1 << 20, 1 << 12, 1] {
            let bytes = vec![7; size];
            let mut most = (1_usize << 30) / size;
            while file.write_all(&bytes).and_then(|()| if size > 1 { file.sync_data() } else { Ok(()) }).is_ok() {
                most -= 1;
                assert!(most > 0, "{} is on a large disk", self.fill.display());
            }
        }
    }

    pub fn make_room(&self) {
        std::fs::remove_file(&self.fill).unwrap();
    }
}

impl Drop for SmallDisk {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.fill);
        let _ = std::fs::remove_dir_all(&self.folder);
        if let Some(place) = &self.made {
            system::detach(place);
            // Not what's on the disk, if it's still there.
            let _ = std::fs::remove_dir(place.join("disk"));
            let _ = std::fs::remove_dir_all(place);
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::path::Path;

    fn hdiutil(args: &[&str]) -> Result<(), String> {
        let out = crate::desktop::command("/usr/bin/hdiutil").args(args).output().map_err(|e| e.to_string())?;
        if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).into_owned()) }
    }

    /// A Mac that is busy with another disk says so, and takes it a moment later.
    fn patiently(args: &[&str]) -> Result<(), String> {
        for _ in 0..9 {
            if hdiutil(args).is_ok() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        hdiutil(args)
    }

    pub fn attach(place: &Path) -> Result<(), String> {
        let (image, disk) = (place.join("disk.dmg"), place.join("disk"));
        let (image, disk) = (image.to_str().unwrap(), disk.to_str().unwrap());
        patiently(&["create", "-ov", "-size", "48m", "-fs", "APFS", "-volname", "Molly test", image])?;
        patiently(&["attach", "-nobrowse", "-mountpoint", disk, image])
    }

    pub fn detach(place: &Path) {
        let _ = patiently(&["detach", "-force", place.join("disk").to_str().unwrap()]);
    }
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
        if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stdout).into_owned()) }
    }

    pub fn attach(place: &Path) -> Result<(), String> {
        let create = format!("create vdisk file=\"{}\" maximum=64 type=expandable", place.join("disk.vhdx").display());
        let assign = format!("assign mount=\"{}\"", place.join("disk").display());
        let format = "format fs=ntfs quick label=molly";
        diskpart(place, &[&create, "select", "attach vdisk", "create partition primary", format, &assign])
            .inspect_err(|_| detach(place))
    }

    pub fn detach(place: &Path) {
        let _ = diskpart(place, &["select", "detach vdisk"]);
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use std::path::Path;

    pub fn attach(_: &Path) -> Result<(), String> {
        Err("set MOLLY_SMALL_DISK to a folder on a disk of a few megabytes".into())
    }

    pub fn detach(_: &Path) {}
}
