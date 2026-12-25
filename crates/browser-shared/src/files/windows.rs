//! Opening files one part of the path at a time, on Windows.

// Opens files the way the system says, which the standard library has no words for.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::ptr;

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT,
    FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
};
use windows_sys::Win32::Foundation::{
    INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_NAME_NORMALIZED,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK, FileAttributeTagInfo,
    FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetDriveTypeW, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetFileType, GetFinalPathNameByHandleW, QueryDosDeviceW, SYNCHRONIZE,
    VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::IO::{DeviceIoControl, IO_STATUS_BLOCK};
use windows_sys::Win32::System::Ioctl::FSCTL_GET_REPARSE_POINT;

use super::names::{is_storage, link_target};
use super::{Found, denied};

/// The disk, the file's number on it, and when it was made. Another file can't get the number
/// while this one is open.
pub type Id = (u32, u64, u64);

/// Not to read a folder, only to go through it.
const FOLDER: u32 = FILE_READ_ATTRIBUTES | SYNCHRONIZE;

/// The root of the drive that `path` starts with.
pub fn root(path: &str) -> io::Result<File> {
    let letter = path.chars().next().filter(char::is_ascii_alphabetic).ok_or(ErrorKind::InvalidInput)?;
    if !is_disk_here(letter) {
        return Err(denied("not on a disk of this computer"));
    }
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    let root = OpenOptions::new().access_mode(FOLDER).custom_flags(flags).open(format!("{letter}:\\"))?;
    if kind(&root)?.0 & FILE_ATTRIBUTE_DIRECTORY != 0 { Ok(root) } else { Err(denied("not a folder")) }
}

pub fn folder(parent: &File, name: &str) -> io::Result<Found> {
    let folder = open_at(parent, name, FOLDER, FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT)?;
    let (attributes, tag) = kind(&folder)?;
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return Ok(Found::Folder(folder));
    }
    if is_storage(tag) {
        return filled(parent, name, folder, FOLDER, FILE_DIRECTORY_FILE).map(Found::Folder);
    }
    link(&folder).map(Found::Link)
}

pub fn file(parent: &File, name: &str) -> io::Result<File> {
    let file = open_at(parent, name, FILE_GENERIC_READ, FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT)?;
    let (attributes, tag) = kind(&file)?;
    if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return Err(denied("not a file"));
    }
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return Ok(file);
    }
    if is_storage(tag) {
        filled(parent, name, file, FILE_GENERIC_READ, FILE_NON_DIRECTORY_FILE)
    } else {
        Err(denied("a link"))
    }
}

/// Whether a file may be written under this name: there's none, or a plain one.
pub fn is_free(parent: &File, name: &str) -> io::Result<bool> {
    match open_at(parent, name, FOLDER, FILE_OPEN_REPARSE_POINT) {
        Ok(there) => Ok(kind(&there)?.0 & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) == 0),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
    }
}

pub fn id(file: &File) -> io::Result<Id> {
    let mut found = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file is open, and there's room for the answer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut found) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let long = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    let made = found.ftCreationTime;
    Ok((
        found.dwVolumeSerialNumber,
        long(found.nFileIndexHigh, found.nFileIndexLow),
        long(made.dwHighDateTime, made.dwLowDateTime),
    ))
}

/// Where the open file is now: with a drive letter, long names, and no link in the path.
pub fn true_path(file: &File) -> io::Result<String> {
    let mut path = vec![0_u16; 32 * 1024];
    // SAFETY: the file is open, and the length is the room there is.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            path.as_mut_ptr(),
            path.len() as u32,
            FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
        )
    };
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    let path = String::from_utf16(path.get(..length as usize).ok_or(ErrorKind::InvalidData)?)
        .map_err(|_| ErrorKind::InvalidData)?;
    // A server's starts with `\\?\UNC\`.
    let path = path.strip_prefix(r"\\?\").filter(|path| path.get(1..3) == Some(r":\"));
    path.map(str::to_owned).ok_or_else(|| denied("not on a disk of this computer"))
}

/// Opens `name`, one part of a path, in `parent`.
fn open_at(parent: &File, name: &str, access: u32, how: u32) -> io::Result<File> {
    let mut name: Vec<u16> = name.encode_utf16().collect();
    let length = u16::try_from(name.len() * 2).map_err(|_| ErrorKind::InvalidInput)?;
    let name = UNICODE_STRING { Length: length, MaximumLength: length, Buffer: name.as_mut_ptr() };
    let what = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut handle = INVALID_HANDLE_VALUE;
    let mut answer = IO_STATUS_BLOCK::default();
    // Sharing it all, so that the person can still rename and delete their files.
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    let how = how | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_FOR_BACKUP_INTENT;
    // SAFETY: the folder is open, and the name and the room for the answers outlive the call.
    let status = unsafe {
        NtCreateFile(&mut handle, access, &what, &mut answer, ptr::null(), 0, share, FILE_OPEN, how, ptr::null(), 0)
    };
    if status < 0 {
        // SAFETY: it only looks the number up.
        return Err(io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32));
    }
    // SAFETY: just opened, and nobody else has it.
    Ok(unsafe { File::from_raw_handle(handle) })
}

/// Opens a cloud file or another kept in a special way again, so that Windows fetches what's in it.
/// Without the flag against links, so it only counts when it's still the file it was.
fn filled(parent: &File, name: &str, before: File, access: u32, how: u32) -> io::Result<File> {
    let file = open_at(parent, name, access, how)?;
    let (attributes, tag) = kind(&file)?;
    let plain = attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 || is_storage(tag);
    if plain && id(&file)? == id(&before)? { Ok(file) } else { Err(denied("it changed meanwhile")) }
}

/// The attributes and the tag that says what else it is. An error for a pipe or a device.
fn kind(file: &File) -> io::Result<(u32, u32)> {
    // SAFETY: the file is open.
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK {
        return Err(denied("not on a disk"));
    }
    let mut found = FILE_ATTRIBUTE_TAG_INFO::default();
    let room = size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32;
    // SAFETY: the file is open, and `room` is the size of what's filled in.
    let done = unsafe {
        GetFileInformationByHandleEx(file.as_raw_handle(), FileAttributeTagInfo, (&raw mut found).cast(), room)
    };
    if done == 0 { Err(io::Error::last_os_error()) } else { Ok((found.FileAttributes, found.ReparseTag)) }
}

/// Where an open link points, read without following it.
fn link(link: &File) -> io::Result<String> {
    // The most that Windows keeps for one.
    let mut data = vec![0_u8; 16 * 1024];
    let mut length = 0;
    // SAFETY: the link is open, the length is the room there is, and it waits for the answer.
    let done = unsafe {
        DeviceIoControl(
            link.as_raw_handle(),
            FSCTL_GET_REPARSE_POINT,
            ptr::null(),
            0,
            data.as_mut_ptr().cast::<c_void>(),
            data.len() as u32,
            &mut length,
            ptr::null_mut(),
        )
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    data.get(..length as usize).and_then(link_target).ok_or_else(|| denied("a link to no path"))
}

/// Whether the drive is a disk in this computer, also when it stands for a folder on another drive.
fn is_disk_here(letter: char) -> bool {
    /// Someone who makes a drive of a folder (`subst`) has one or two on top of each other. A drive
    /// that's refused for this only opens in another app, and a circle has to end.
    const MOST_DRIVES: usize = 4;
    let mut drive = letter;
    for _ in 0..=MOST_DRIVES {
        let Some(device) = device(&format!("{drive}:")) else { return false };
        let other = device.strip_prefix(r"\??\").filter(|path| path.get(1..2) == Some(":"));
        match other.and_then(|path| path.chars().next()) {
            Some(other) => drive = other,
            // In this order: the second question already goes to a network drive's server.
            None => return is_volume_here(&device) && is_fixed(letter),
        }
    }
    false
}

/// What a name such as `C:` stands for in Windows' own list of devices. Only the list is read.
fn device(name: &str) -> Option<String> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut device = [0_u16; 4096];
    // SAFETY: the name ends with a zero, and the length is the room there is.
    let length = unsafe { QueryDosDeviceW(name.as_ptr(), device.as_mut_ptr(), device.len() as u32) };
    // The first is the one that counts.
    (length != 0).then(|| up_to_zero(&device))
}

/// Whether the device is one of the volumes that Windows has on this computer, found as Microsoft
/// shows in "Displaying Volume Paths". A server's folder isn't, nor one of a virtual machine's host,
/// whatever its driver is called. It reads names only, so it neither asks nor waits for any drive.
fn is_volume_here(wanted: &str) -> bool {
    let mut volume = [0_u16; 64];
    // SAFETY: the length is the room there is.
    let search = unsafe { FindFirstVolumeW(volume.as_mut_ptr(), volume.len() as u32) };
    if search == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut found = false;
    loop {
        // `\\?\Volume{…}\`, which the list of devices has without what's around it.
        let name = up_to_zero(&volume);
        let name = name.strip_prefix(r"\\?\").and_then(|name| name.strip_suffix('\\'));
        found = found || name.and_then(device).is_some_and(|device| device == wanted);
        // SAFETY: the search is open, and the length is the room there is.
        if found || unsafe { FindNextVolumeW(search, volume.as_mut_ptr(), volume.len() as u32) } == 0 {
            break;
        }
    }
    // SAFETY: the search is open, and nothing uses it after this.
    unsafe { FindVolumeClose(search) };
    found
}

/// Whether the drive is one that stays, and not a stick or a disc.
fn is_fixed(letter: char) -> bool {
    const DRIVE_FIXED: u32 = 3;
    let root: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
    // SAFETY: the name ends with a zero.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

fn up_to_zero(text: &[u16]) -> String {
    String::from_utf16_lossy(text.split(|unit| *unit == 0).next().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_volume_of_this_computer_is_a_disk_here() {
        let windows = std::env::var("SystemDrive").unwrap();
        let disk = device(&windows).unwrap();
        assert!(is_volume_here(&disk) && is_disk_here(windows.chars().next().unwrap()), "{windows} is {disk}");
        assert!(!is_volume_here(&format!(r"{disk}\folder")));
        for elsewhere in [
            r"\Device\Mup",
            r"\Device\Mup\server\share",
            r"\Device\LanmanRedirector\;Z:0000000000012345\server\volume",
            r"\Device\WebDavRedirector\;Y:0\server\dav",
            r"\Device\RdpDr\;Z:1\tsclient\c",
            r"\Device\hgfs\;Z:0\vmware-host",
            r"\Device\vmci",
            r"\Device\VBoxMiniRdr\;E:\vboxsvr\x",
            // Called a disk, and still none that Windows has.
            r"\Device\mupvolume3",
            r"\Device\rdpdrdisk",
            r"\Device\xhgfsvolume1",
            r"\Device\HarddiskVolume999",
            r"\??\C:\folder",
            "",
        ] {
            assert!(!is_volume_here(elsewhere), "{elsewhere}");
        }
    }
}
