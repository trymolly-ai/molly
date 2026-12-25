//! Chromium keeps the programs that run pages in a sandbox, and Windows lets nothing in there read
//! a file unless the file says so. An installer doesn't see to that, so it's checked before each
//! start, and what's missing is added: to the engine's own files, and nothing else.

use std::fs::File;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::*;

use super::wide;
use crate::place::is_link;

/// Everything that runs in a sandbox of the common kind, and of the strict one.
const SANDBOXES: [&str; 2] = ["S-1-15-2-1", "S-1-15-2-2"];
const READ_AND_RUN: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
/// How deep the engine's folders go.
const DEPTH: usize = 4;

pub(super) fn allow_sandbox(folder: &Path) -> io::Result<()> {
    let who = SANDBOXES.map(Sid::new);
    let [Ok(any), Ok(strict)] = &who else { return Err(io::Error::last_os_error()) };
    allow(folder, &[any, strict], DEPTH)
}

fn allow(path: &Path, who: &[&Sid; 2], deeper: usize) -> io::Result<()> {
    let is_folder = {
        let file = open(path, READ_CONTROL)?;
        let is_folder = file.metadata()?.is_dir();
        if !may_read(&file, who, is_folder)? {
            give(&open(path, READ_CONTROL | WRITE_DAC)?, who, is_folder)?;
        }
        is_folder
    };
    if !is_folder {
        return Ok(());
    }
    if deeper == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for inside in std::fs::read_dir(path)? {
        allow(&inside?.path(), who, deeper - 1)?;
    }
    Ok(())
}

/// Opens the file itself. A link is refused: whoever put it there would choose what gets opened up.
fn open(path: &Path, access: u32) -> io::Result<File> {
    let file = File::options()
        .access_mode(access | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if is_link(&file.metadata()?) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

/// A group of programs, by the number Windows knows it by.
struct Sid(PSID);

impl Sid {
    fn new(number: &str) -> io::Result<Sid> {
        let mut sid = null_mut();
        // SAFETY: the text ends in a zero. What Windows makes is freed with this.
        if unsafe { ConvertStringSidToSidW(wide(number.as_ref()).as_ptr(), &mut sid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Sid(sid))
    }
}

impl Drop for Sid {
    // SAFETY: Windows made it, and only this has it.
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

/// Runs `with` on the list of who may do what with a file.
fn rules<T>(file: &File, with: impl FnOnce(*mut ACL) -> io::Result<T>) -> io::Result<T> {
    let (mut list, mut all) = (null_mut(), null_mut());
    // SAFETY: the file is open. The list is a part of `all`, which is freed once `with` is done.
    unsafe {
        let error = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut list,
            null_mut(),
            &mut all,
        );
        if error != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        let result = with(list);
        LocalFree(all);
        result
    }
}

fn may_read(file: &File, who: &[&Sid; 2], is_folder: bool) -> io::Result<bool> {
    rules(file, |list| {
        // No list at all lets everybody in, but no sandbox.
        if list.is_null() {
            return Ok(false);
        }
        // SAFETY: Windows gave the list, and each entry says what it is before it's read as that.
        Ok(who.iter().all(|sid| unsafe {
            (0..u32::from((*list).AceCount)).any(|i| {
                let mut entry = null_mut();
                if GetAce(list, i, &mut entry) == 0 {
                    return false;
                }
                let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
                let flags = u32::from((*entry).Header.AceFlags);
                let passed_on = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
                u32::from((*entry).Header.AceType) == ACCESS_ALLOWED
                    && (*entry).Mask & READ_AND_RUN == READ_AND_RUN
                    && flags & INHERIT_ONLY_ACE == 0
                    && (!is_folder || flags & passed_on == passed_on)
                    && EqualSid((&raw const (*entry).SidStart).cast_mut().cast(), sid.0) != 0
            })
        }))
    })
}

const ACCESS_ALLOWED: u32 = 0;

fn give(file: &File, who: &[&Sid; 2], is_folder: bool) -> io::Result<()> {
    let passed_on = if is_folder { SUB_CONTAINERS_AND_OBJECTS_INHERIT } else { NO_INHERITANCE };
    let more = who.map(|sid| EXPLICIT_ACCESS_W {
        grfAccessPermissions: READ_AND_RUN,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: passed_on,
        Trustee: TRUSTEE_W {
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
            ptstrName: sid.0.cast(),
            ..Default::default()
        },
    });
    rules(file, |list| {
        let mut longer = null_mut();
        // SAFETY: both lists and the groups live through the calls. The new list is freed at the end.
        let error = unsafe {
            let mut error = SetEntriesInAclW(more.len() as u32, more.as_ptr(), list, &mut longer);
            if error == ERROR_SUCCESS {
                error = SetSecurityInfo(
                    file.as_raw_handle(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    longer,
                    null_mut(),
                );
                LocalFree(longer.cast());
            }
            error
        };
        if error == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(error as i32)) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engines_files_open_up_to_its_sandbox_and_a_link_among_them_is_refused() {
        let folder = std::env::temp_dir().join(format!("molly-engine-access-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("locales")).unwrap();
        std::fs::write(folder.join("locales/en-US.pak"), "").unwrap();
        let who = SANDBOXES.map(|sid| Sid::new(sid).unwrap());
        let who = [&who[0], &who[1]];
        let reads = |path: &Path| may_read(&open(path, READ_CONTROL).unwrap(), &who, path.is_dir()).unwrap();
        assert!(!reads(&folder));
        allow_sandbox(&folder).unwrap();
        for path in [folder.clone(), folder.join("locales"), folder.join("locales/en-US.pak")] {
            assert!(reads(&path), "{path:?}");
        }
        let outside = folder.with_extension("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(folder.join("link"))
            .arg(&outside)
            .output()
            .unwrap();
        assert!(made.status.success());
        assert!(allow_sandbox(&folder).is_err());
        assert!(!reads(&outside));
        std::fs::remove_dir(folder.join("link")).unwrap();
        std::fs::remove_dir_all(folder).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }
}
