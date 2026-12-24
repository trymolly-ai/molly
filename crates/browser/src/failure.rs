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

/// What an error from the system means when starting the engine.
pub(crate) fn of_start(error: &io::Error) -> Why {
    let code = error.raw_os_error().unwrap_or_default();
    match error.kind() {
        io::ErrorKind::StorageFull => Why::DiskFull,
        io::ErrorKind::NotFound => Why::Damaged,
        io::ErrorKind::OutOfMemory => Why::OutOfMemory,
        // A bad program, or one for another kind of processor.
        _ if cfg!(windows) && matches!(code, 2 | 3 | 193 | 216) => Why::Damaged,
        _ if cfg!(windows) && matches!(code, 39 | 112) => Why::DiskFull,
        _ => Why::CouldntStart,
    }
}

/// What an error means when the profile folder is made or opened.
pub(crate) fn of_saving(error: &io::Error) -> Why {
    match of_start(error) {
        Why::DiskFull => Why::DiskFull,
        _ => Why::CouldntSave,
    }
}

/// What the end of a program means that nobody asked to stop.
pub(crate) fn of_end(exit: Exit, answered: bool) -> Why {
    match exit.code.unwrap_or_default() {
        // The system found a part of it missing or not fit to run.
        0xC000_007B | 0xC000_0135 | 0xC000_0139 => return Why::Damaged,
        // A policy lets only signed programs run.
        0xC000_0428 => return Why::CouldntStart,
        0xC000_0017 | 0xC000_012D | 0xE000_0008 => return Why::OutOfMemory,
        // A stack that couldn't grow, or a program that gave up: mostly for lack of memory, when there is a lack.
        0xC000_00FD | 0xC000_0409 if exit.starved => return Why::OutOfMemory,
        _ => {}
    }
    match answered {
        true => Why::Stopped,
        false if exit.broken_seal => Why::Damaged,
        false => Why::QuitStarting,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(code: u32) -> Exit {
        Exit { code: Some(code), ..Exit::default() }
    }

    #[test]
    fn an_end_says_what_a_person_can_do_about_it() {
        assert_eq!(of_end(end(1), false), Why::QuitStarting);
        assert_eq!(of_end(end(1), true), Why::Stopped);
        assert_eq!(of_end(end(0xC000_0135), false), Why::Damaged);
        assert_eq!(of_end(end(0xC000_0428), false), Why::CouldntStart);
        assert_eq!(of_end(end(0xE000_0008), true), Why::OutOfMemory);
        assert_eq!(of_end(end(0xC000_0409), true), Why::Stopped);
        assert_eq!(of_end(Exit { starved: true, ..end(0xC000_0409) }, true), Why::OutOfMemory);
        assert_eq!(of_end(Exit { signal: Some(9), broken_seal: true, ..Exit::default() }, false), Why::Damaged);
    }

    #[test]
    fn a_start_that_fails_tells_missing_files_from_forbidden_ones() {
        assert_eq!(of_start(&io::ErrorKind::NotFound.into()), Why::Damaged);
        assert_eq!(of_start(&io::ErrorKind::PermissionDenied.into()), Why::CouldntStart);
        assert_eq!(of_start(&io::ErrorKind::StorageFull.into()), Why::DiskFull);
        assert_eq!(of_saving(&io::ErrorKind::PermissionDenied.into()), Why::CouldntSave);
    }
}
