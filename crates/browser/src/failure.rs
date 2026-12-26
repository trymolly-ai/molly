//! Why there's no browser when there should be one, as far as a person can do something about it.

use std::io;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// A file is missing or broken, or belongs to another version.
    Damaged,
    /// It couldn't be started at all: a policy or a virus scanner may forbid it.
    CouldntStart,
    QuitStarting,
    Stopped,
    OutOfMemory,
    DiskFull,
    /// The folder it keeps its files in can't be written.
    CouldntSave,
    /// It runs but doesn't answer.
    Hung,
    /// It never showed a picture, with or without the graphics card.
    Drawing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub why: Why,
    /// The last the engine said, for a log or an agent. It never names a page.
    pub said: String,
}

impl From<Why> for Failure {
    fn from(why: Why) -> Self {
        Failure { why, said: String::new() }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.why {
            Why::Damaged => "the browser engine's files are damaged",
            Why::CouldntStart => "the browser engine couldn't start",
            Why::QuitStarting => "the browser engine quit while starting",
            Why::Stopped => "the browser engine stopped",
            Why::OutOfMemory => "the browser engine ran out of memory",
            Why::DiskFull => "the disk is full",
            Why::CouldntSave => "the browser engine's files couldn't be saved",
            Why::Hung => "the browser engine isn't answering",
            Why::Drawing => "the browser engine couldn't draw",
        })?;
        if self.said.is_empty() { Ok(()) } else { write!(f, ": {}", self.said) }
    }
}

/// How a program ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Exit {
    pub code: Option<u32>,
    pub signal: Option<i32>,
    /// The system had next to no memory left.
    pub starved: bool,
    /// macOS: what it's signed with no longer fits its files.
    pub broken_seal: bool,
}

/// What an error from the system means when starting the engine. The errors are put together by what a
/// person can do: install Molly again, free the disk, close something, or ask whoever looks after the
/// computer or its virus scanner.
pub(crate) fn of_start(error: &io::Error) -> Why {
    match error.kind() {
        io::ErrorKind::NotFound => return Why::Damaged,
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => return Why::DiskFull,
        io::ErrorKind::OutOfMemory => return Why::OutOfMemory,
        _ => {}
    }
    match error.raw_os_error().unwrap_or_default() {
        code if NO_PROGRAM_FOR_HERE.contains(&code) => Why::Damaged,
        code if NO_MEMORY_TO_START.contains(&code) => Why::OutOfMemory,
        // Forbidden, held by another program, or something nobody can act on.
        _ => Why::CouldntStart,
    }
}

/// The file is there and is no program, or one for another processor. By Microsoft's list of system
/// error codes: `BAD_EXE_FORMAT`, `EXE_MACHINE_TYPE_MISMATCH`, `FILE_CORRUPT`.
#[cfg(windows)]
const NO_PROGRAM_FOR_HERE: &[i32] = &[193, 216, 1392];
/// The same by execve's manual, and on a Mac by its own.
#[cfg(target_os = "macos")]
const NO_PROGRAM_FOR_HERE: &[i32] = &[libc::ENOEXEC, libc::EBADARCH, libc::EBADEXEC, libc::EBADMACHO];
#[cfg(not(any(windows, target_os = "macos")))]
const NO_PROGRAM_FOR_HERE: &[i32] = &[libc::ENOEXEC];

/// `NO_SYSTEM_RESOURCES` and `COMMITMENT_LIMIT`, which Rust has no kind for.
#[cfg(windows)]
const NO_MEMORY_TO_START: &[i32] = &[1450, 1455];
/// No room for another process.
#[cfg(not(windows))]
const NO_MEMORY_TO_START: &[i32] = &[libc::EAGAIN];

/// What an error means when the profile folder is made or opened.
pub(crate) fn of_saving(error: &io::Error) -> Why {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Why::DiskFull,
        _ => Why::CouldntSave,
    }
}

/// What the end of a program means that nobody asked to stop.
pub(crate) fn of_end(exit: Exit, answered: bool) -> Why {
    if let Some(why) = exit.code.and_then(|code| of_code(code, exit.starved)) {
        return why;
    }
    match answered {
        true => Why::Stopped,
        false if exit.broken_seal => Why::Damaged,
        false => Why::QuitStarting,
    }
}

/// What Windows says with a program's code, by Microsoft's list of NTSTATUS values, as far as a person
/// can do something about it. The names are Microsoft's too. Most codes say only that it broke down.
fn of_code(code: u32, starved: bool) -> Option<Why> {
    Some(match code {
        // A file of the engine's is missing, broken, or of another version.
        0xC000_007B // INVALID_IMAGE_FORMAT
        | 0xC000_0102 // FILE_CORRUPT_ERROR
        | 0xC000_0135 // DLL_NOT_FOUND
        | 0xC000_0138 // ORDINAL_NOT_FOUND
        | 0xC000_0139 // ENTRYPOINT_NOT_FOUND
        | 0xC000_0221 // IMAGE_CHECKSUM_MISMATCH
            => Why::Damaged,
        // Somebody forbids it: whoever looks after the computer, or a virus scanner.
        0xC000_0022 // ACCESS_DENIED
        | 0xC000_0361 // ACCESS_DISABLED_BY_POLICY_DEFAULT
        | 0xC000_0364 // ACCESS_DISABLED_BY_POLICY_OTHER
        | 0xC000_0428 // INVALID_IMAGE_HASH: only signed programs may run
        | 0xC000_0603 // IMAGE_CERT_REVOKED
        | 0xC000_0906 // VIRUS_INFECTED
        | 0xC000_0907 // VIRUS_DELETED
            => Why::CouldntStart,
        0xC000_0017 // NO_MEMORY
        | 0xC000_009A // INSUFFICIENT_RESOURCES
        | 0xC000_012D // COMMITMENT_LIMIT
        | 0xE000_0008 // Chromium's own (`kOomExceptionCode`)
            => Why::OutOfMemory,
        0xC000_007F => Why::DiskFull, // DISK_FULL
        // Any other that Windows calls an error, or a warning such as the one Chromium ends itself with:
        // a program breaks in many ways when it's given no memory.
        0x8000_0000.. if starved => Why::OutOfMemory,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(code: u32) -> Exit {
        Exit { code: Some(code), ..Exit::default() }
    }

    #[test]
    fn an_end_says_what_a_person_can_do_about_it() {
        for answered in [false, true] {
            assert_eq!(of_end(end(0xC000_0135), answered), Why::Damaged);
            assert_eq!(of_end(end(0xC000_0428), answered), Why::CouldntStart);
            assert_eq!(of_end(end(0xC000_0906), answered), Why::CouldntStart);
            assert_eq!(of_end(end(0xE000_0008), answered), Why::OutOfMemory);
            assert_eq!(of_end(end(0xC000_007F), answered), Why::DiskFull);
        }
        for says_nothing in [1, 0xC000_0005, 0xC000_0409, 0x8000_0003] {
            assert_eq!(of_end(end(says_nothing), false), Why::QuitStarting);
            assert_eq!(of_end(end(says_nothing), true), Why::Stopped);
        }
        assert_eq!(of_end(Exit { signal: Some(9), broken_seal: true, ..Exit::default() }, false), Why::Damaged);
        assert_eq!(of_end(Exit { signal: Some(9), broken_seal: true, ..Exit::default() }, true), Why::Stopped);
        assert_eq!(of_end(Exit { signal: Some(9), ..Exit::default() }, false), Why::QuitStarting);
    }

    #[test]
    fn a_crash_without_memory_is_for_want_of_it_and_leaving_by_itself_isnt() {
        let starved = |code| of_end(Exit { starved: true, ..end(code) }, true);
        for crash in [0xC000_0005, 0xC000_00FD, 0xC000_0409, 0x8000_0003] {
            assert_eq!(starved(crash), Why::OutOfMemory, "{crash:x}");
        }
        assert_eq!(starved(1), Why::Stopped);
        assert_eq!(starved(0xC000_0135), Why::Damaged);
    }

    #[test]
    fn a_start_that_fails_tells_missing_files_from_forbidden_ones() {
        assert_eq!(of_start(&io::ErrorKind::NotFound.into()), Why::Damaged);
        assert_eq!(of_start(&io::ErrorKind::PermissionDenied.into()), Why::CouldntStart);
        assert_eq!(of_start(&io::ErrorKind::StorageFull.into()), Why::DiskFull);
        assert_eq!(of_start(&io::ErrorKind::OutOfMemory.into()), Why::OutOfMemory);
        for code in NO_PROGRAM_FOR_HERE {
            assert_eq!(of_start(&io::Error::from_raw_os_error(*code)), Why::Damaged, "{code}");
        }
        for code in NO_MEMORY_TO_START {
            assert_eq!(of_start(&io::Error::from_raw_os_error(*code)), Why::OutOfMemory, "{code}");
        }
        assert_eq!(of_saving(&io::ErrorKind::PermissionDenied.into()), Why::CouldntSave);
        assert_eq!(of_saving(&io::ErrorKind::NotFound.into()), Why::CouldntSave);
        assert_eq!(of_saving(&io::ErrorKind::QuotaExceeded.into()), Why::DiskFull);
    }

    /// Windows' numbers for a full disk and missing files, which Rust has kinds for.
    #[cfg(windows)]
    #[test]
    fn windows_own_numbers_mean_the_same() {
        for (code, why) in [
            (2, Why::Damaged),
            (3, Why::Damaged),
            (8, Why::OutOfMemory),
            (14, Why::OutOfMemory),
            (39, Why::DiskFull),
            (112, Why::DiskFull),
            (5, Why::CouldntStart),
            (225, Why::CouldntStart),
            (577, Why::CouldntStart),
            (1260, Why::CouldntStart),
        ] {
            assert_eq!(of_start(&io::Error::from_raw_os_error(code)), why, "{code}");
        }
    }

    /// Started for real, as the engine is. None of them may reach the shell, which would run the last.
    #[cfg(unix)]
    #[test]
    fn a_file_thats_no_program_is_damaged() {
        use crate::system::{start, starts_as_a_mac_program};
        let folder = std::env::temp_dir().join(format!("molly-no-program-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (file, ran) = (folder.join("engine"), folder.join("ran"));
        let script = format!("echo > '{}'", ran.display());
        for bytes in [&b""[..], &[0x7f, 1, 2, 3, 0, 0], script.as_bytes()] {
            std::fs::write(&file, bytes).unwrap();
            std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
            let error = start(std::process::Command::new(&file), &folder).err().expect("no start");
            assert_eq!(of_start(&error), Why::Damaged, "{error}");
            assert_eq!(of_start(&starts_as_a_mac_program(&file).unwrap_err()), Why::Damaged);
        }
        assert!(!ran.exists());
        for start in [[0xcf, 0xfa, 0xed, 0xfe], [0xca, 0xfe, 0xba, 0xbe]] {
            std::fs::write(&file, start).unwrap();
            assert!(starts_as_a_mac_program(&file).is_ok());
        }
        if cfg!(target_os = "macos") {
            assert!(starts_as_a_mac_program(std::path::Path::new("/bin/sh")).is_ok());
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}
