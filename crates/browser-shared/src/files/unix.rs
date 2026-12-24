//! Opening files one part of the path at a time, on macOS and Linux.

// Opens files the way the system says, which the standard library has no words for.
#![allow(unsafe_code)]

use std::ffi::{CStr, CString, OsStr, c_int};
use std::fs::File;
use std::io::{self, ErrorKind};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;

use super::{Found, denied};

/// The disk and the file's number on it. Another file can't get the number while this one is open.
pub type Id = (u64, u64);

/// Only to go through it: reading isn't asked for, since a folder on the way may forbid it.
#[cfg(target_os = "linux")]
const FOLDER: c_int = libc::O_PATH | libc::O_DIRECTORY;
#[cfg(not(target_os = "linux"))]
const FOLDER: c_int = libc::O_RDONLY | libc::O_DIRECTORY;

pub fn root(_path: &str) -> io::Result<File> {
    local(open_at(libc::AT_FDCWD, c"/", FOLDER)?)
}

pub fn folder(parent: &File, name: &str) -> io::Result<Found> {
    let name = CString::new(name)?;
    match open_at(parent.as_raw_fd(), &name, FOLDER) {
        Ok(folder) => Ok(Found::Folder(local(folder)?)),
        // What the systems say of a link here.
        Err(e) if matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
            link(parent, &name)?.map(Found::Link).ok_or(e)
        }
        Err(e) => Err(e),
    }
}

/// Opens a plain file. It doesn't wait for anyone at the other end of a pipe.
pub fn file(parent: &File, name: &str) -> io::Result<File> {
    let file =
        local(open_at(parent.as_raw_fd(), &CString::new(name)?, libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOCTTY)?)?;
    if file.metadata()?.is_file() { Ok(file) } else { Err(denied("not a file")) }
}

/// Whether a file may be written under this name: there's none, or a plain one.
pub fn is_free(parent: &File, name: &str) -> io::Result<bool> {
    let name = CString::new(name)?;
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: the folder is open, the name ends with a zero, and there's room for the answer.
    if unsafe { libc::fstatat(parent.as_raw_fd(), name.as_ptr(), stat.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) } == -1 {
        let e = io::Error::last_os_error();
        return if e.kind() == ErrorKind::NotFound { Ok(true) } else { Err(e) };
    }
    // SAFETY: the call succeeded, so it filled this in.
    Ok(unsafe { stat.assume_init() }.st_mode & libc::S_IFMT == libc::S_IFREG)
}

pub fn id(file: &File) -> io::Result<Id> {
    let found = file.metadata()?;
    Ok((found.dev(), found.ino()))
}

/// Where the open file is now, with no link in the path.
#[cfg(target_os = "linux")]
pub fn true_path(file: &File) -> io::Result<String> {
    let path = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    let path = path.into_os_string().into_string().map_err(|_| ErrorKind::InvalidData)?;
    // What Linux says of a file that's gone, or that's outside what this process can reach.
    if path.starts_with('/') && !path.ends_with(" (deleted)") { Ok(path) } else { Err(ErrorKind::NotFound.into()) }
}

/// Where the open file is now, with no link in the path.
#[cfg(not(target_os = "linux"))]
pub fn true_path(file: &File) -> io::Result<String> {
    let mut path = [0_u8; libc::PATH_MAX as usize];
    // SAFETY: the file is open, and this call writes at most `PATH_MAX` bytes.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let path = CStr::from_bytes_until_nul(&path).map_err(|_| ErrorKind::InvalidData)?;
    Ok(path.to_str().map_err(|_| ErrorKind::InvalidData)?.to_owned())
}

/// Never opens a link, and programs that Molly starts don't get the file.
fn open_at(parent: c_int, name: &CStr, how: c_int) -> io::Result<File> {
    // SAFETY: the name ends with a zero, and without `O_CREAT` there's no further argument.
    let fd = unsafe { libc::openat(parent, name.as_ptr(), how | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: just opened, and nobody else has it.
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Where the link points, or `None` when it isn't one.
fn link(parent: &File, name: &CStr) -> io::Result<Option<String>> {
    let mut target = [0_u8; libc::PATH_MAX as usize];
    // SAFETY: the folder is open, the name ends with a zero, and the length is the room there is.
    let length =
        unsafe { libc::readlinkat(parent.as_raw_fd(), name.as_ptr(), target.as_mut_ptr().cast(), target.len()) };
    if length == -1 {
        let e = io::Error::last_os_error();
        return if e.raw_os_error() == Some(libc::EINVAL) { Ok(None) } else { Err(e) };
    }
    // One that fills the room may have been cut.
    let target = target[..target.len() - 1].get(..length as usize).ok_or(ErrorKind::InvalidData)?;
    Ok(Some(OsStr::from_bytes(target).to_str().ok_or(ErrorKind::InvalidData)?.to_owned()))
}

/// The file back if it's on a disk of this computer. Reading elsewhere could tell a server who
/// the person is, or hang.
fn local(file: File) -> io::Result<File> {
    let mut disk = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the file is open, and there's room for the answer.
    if unsafe { libc::fstatfs(file.as_raw_fd(), disk.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded, so it filled this in.
    if is_local(&unsafe { disk.assume_init() }) { Ok(file) } else { Err(denied("not on a disk of this computer")) }
}

#[cfg(target_os = "linux")]
fn is_local(disk: &libc::statfs) -> bool {
    /// NFS, the two SMBs, CIFS, the automounter, NCP, Coda, AFS, 9P and Ceph.
    const AWAY: [u32; 10] =
        [0x6969, 0x517b, 0xfe53_4d42, 0xff53_4d42, 0x0187, 0x564c, 0x7375_7245, 0x5346_414f, 0x0102_1997, 0x00c3_6400];
    // The type's width differs between C libraries, and only its low half counts.
    !AWAY.contains(&(disk.f_type as u32))
}

#[cfg(not(target_os = "linux"))]
fn is_local(disk: &libc::statfs) -> bool {
    disk.f_flags & libc::MNT_LOCAL as u32 != 0
}
