//! The Windows scan for local servers: `netstat` names the listening ports and their process
//! ids, and a process snapshot names each process, its parent and its program. Windows' own
//! services, windowed desktop apps (Discord, an editor's helper), and Molly's own agents stay
//! out, as on a Mac.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

use super::{DevServer, Probes, agents_own, netstat_listeners, run, server, windowed};

pub(super) fn scan(agents: &[u32], probes: &Probes, seen: &mut Probes) -> Vec<DevServer> {
    let Some(out) = run("netstat", &["-ano"]) else { return Vec::new() };
    let mine = std::process::id();
    let listening: BTreeMap<u32, Vec<u16>> =
        netstat_listeners(&out).into_iter().filter(|(pid, _)| *pid != mine).collect();
    if listening.is_empty() {
        return Vec::new();
    }
    let processes = processes();
    let system = std::env::var_os("SystemRoot").map(PathBuf::from);
    let mut out: Vec<DevServer> = Vec::new();
    for (pid, ports) in listening {
        // No program (the System process serving HTTP.sys), or one of Windows' own.
        let Some(exe) = image_path(pid) else { continue };
        if system.as_deref().is_some_and(|root| exe.starts_with(root))
            || header(&exe).is_some_and(|bytes| windowed(&bytes))
        {
            continue;
        }
        // Molly's own agents run their servers for Molly, not for the person.
        if agents_own(pid, agents, &processes) {
            continue;
        }
        let tool = exe.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        for port in ports {
            if out.iter().any(|s| s.port == port) {
                continue;
            }
            let Some(page) = probes.page(seen, pid, port) else { continue };
            out.push(server(port, page, &tool, ""));
        }
    }
    out.sort_by_key(|s| s.port);
    out
}

/// The start of a program file, where its PE header sits (an app's program can be hundreds of
/// megabytes; only this much is read).
fn header(exe: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(exe).ok()?.take(4096).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Whether the process runs a windowed program, when this user may read which.
pub(crate) fn windowed_program(pid: u32) -> Option<bool> {
    Some(windowed(&header(&image_path(pid)?)?))
}

/// Every process: its parent and its program's file name.
pub(crate) fn processes() -> BTreeMap<u32, (u32, String)> {
    let mut out = BTreeMap::new();
    // SAFETY: the snapshot handle is checked and closed; each entry is read only after
    // Process32FirstW/NextW filled it, with `dwSize` set as the API requires.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let name = &entry.szExeFile;
            let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            out.insert(entry.th32ProcessID, (entry.th32ParentProcessID, String::from_utf16_lossy(&name[..len])));
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    out
}

/// The full path of a process's program, when this user may read it.
fn image_path(pid: u32) -> Option<PathBuf> {
    // SAFETY: the process handle is checked and closed; the buffer's length goes in and the
    // written length comes back, never past the buffer.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(process);
        ok.then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}
