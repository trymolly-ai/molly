//! Starting the engine on Windows: it gets the names of two pipes that only it may open, one for
//! each direction, and ends with Molly however Molly ends.

#![allow(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Pipes::*;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::*;

use crate::failure::Exit;

#[path = "windows_access.rs"]
mod access;

/// With less than this left for programs to ask for, one that broke down did so for want of memory. Here
/// Chromium itself begins to save (`kDefaultCommitAvailableModerateThreshold`). Its line for an emergency
/// is 200 MB, which can be over by now: this is only looked at once the engine gave its own memory back.
const NEXT_TO_NOTHING: u64 = 500 << 20;

pub(crate) struct Started {
    pub read: Box<dyn Read + Send>,
    pub write: Box<dyn Write + Send>,
    pub errors: Box<dyn Read + Send>,
    pub process: Process,
    pub cut: Cut,
}

pub(crate) fn start(mut command: Command, folder: &Path) -> io::Result<Started> {
    access::allow_sandbox(folder)?;
    let hears = Pipe::new(PIPE_ACCESS_OUTBOUND)?;
    // Molly only reads this one, but only what may also be written can be switched over later.
    let says = Pipe::new(PIPE_ACCESS_DUPLEX)?;
    command.env("MOLLY_BROWSER_CHANNEL", format!("{},{}", hears.name, says.name));
    let (errors, their_errors) = io::pipe()?;
    let job = Arc::new(job()?);
    let process = spawn(&command, &their_errors, job.clone())?;
    drop(their_errors);
    // It hasn't run yet, so nothing it starts can be outside the job.
    // SAFETY: the job, the process and its thread are open and ours.
    let runs = unsafe {
        AssignProcessToJobObject(job.as_raw_handle(), process.program.as_raw_handle()) != 0
            && ResumeThread(process.thread.as_raw_handle()) != u32::MAX
    };
    if !runs {
        let error = io::Error::last_os_error();
        // SAFETY: the process is open. It never ran, and may not be in the job.
        unsafe { TerminateProcess(process.program.as_raw_handle(), 1) };
        return Err(error);
    }
    let (write, read) = (hears.connected(&process)?, says.connected(&process)?);
    Ok(Started { read: Box::new(read), write: Box::new(write), errors: Box::new(errors), cut: Cut(job), process })
}

/// Ends the engine and all it started.
pub(crate) struct Cut(Arc<OwnedHandle>);

impl Cut {
    pub fn cut(&self) {
        // SAFETY: the job is open for as long as this is there.
        unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
    }
}

pub(crate) struct Process {
    program: OwnedHandle,
    thread: OwnedHandle,
    id: u32,
    job: Arc<OwnedHandle>,
}

impl Process {
    /// Whether its main thread ended within `patience`. Windows may take a minute to clear the rest.
    fn ended(&self, patience: Duration) -> bool {
        // SAFETY: the thread is open.
        unsafe { WaitForSingleObject(self.thread.as_raw_handle(), patience.as_millis() as u32) == WAIT_OBJECT_0 }
    }

    /// Waits a little for the program to end by itself, then ends it.
    pub fn end(&mut self, patience: Duration, _folder: &Path) -> Exit {
        let mut code = 0;
        // SAFETY: both are open, and `code` is there to be written.
        let left = self.ended(patience)
            && unsafe {
                GetExitCodeProcess(self.program.as_raw_handle(), &mut code) != 0 && code != STILL_ACTIVE as u32
                    || GetExitCodeThread(self.thread.as_raw_handle(), &mut code) != 0
            };
        Cut(self.job.clone()).cut();
        if left { Exit { code: Some(code), starved: starved(), ..Exit::default() } } else { Exit::default() }
    }
}

fn starved() -> bool {
    let mut memory = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: the struct says its own size.
    unsafe { GlobalMemoryStatusEx(&mut memory) != 0 && memory.ullAvailPageFile < NEXT_TO_NOTHING }
}

/// A job that ends all that's in it once Molly is gone.
fn job() -> io::Result<OwnedHandle> {
    let mut rules = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    rules.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: a job without a name, which no child inherits, and rules of the size given.
    unsafe {
        let job = owned(CreateJobObjectW(null(), null()))?;
        let size = size_of_val(&rules) as u32;
        if SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const rules).cast(),
            size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}

/// # Safety
/// `handle` is one a call just gave, and nobody else closes it.
unsafe fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: as above.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// One direction of the channel, waiting for the engine to open the other end.
struct Pipe {
    name: String,
    end: OwnedHandle,
}

impl Pipe {
    fn new(direction: u32) -> io::Result<Pipe> {
        let mut secret = [0; 16];
        getrandom::fill(&mut secret).map_err(io::Error::other)?;
        let name = format!(r"\\.\pipe\molly-browser-{:032x}", u128::from_le_bytes(secret));
        // Only who made it may open it.
        let mut rules = null_mut();
        // SAFETY: the text ends in a zero, and `rules` is freed below.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide("D:P(A;;GA;;;OW)".as_ref()).as_ptr(),
                1,
                &mut rules,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: rules,
            bInheritHandle: 0,
        };
        // SAFETY: the name ends in a zero, and the attributes live through the call.
        let end = unsafe {
            owned(CreateNamedPipeW(
                wide(name.as_ref()).as_ptr(),
                direction | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                1 << 20,
                1 << 20,
                0,
                &attributes,
            ))
        };
        // SAFETY: Windows made it for us above, and nothing uses it any more.
        unsafe { LocalFree(rules) };
        Ok(Pipe { name, end: end? })
    }

    /// Waits for the engine to open it, for as long as the engine runs.
    fn connected(self, engine: &Process) -> io::Result<File> {
        let until = Instant::now() + Duration::from_secs(90);
        let pipe = self.end.as_raw_handle();
        // SAFETY: the pipe is open. It was made so that this returns at once.
        while unsafe { ConnectNamedPipe(pipe, null_mut()) } == 0 {
            let error = io::Error::last_os_error();
            match error.raw_os_error().map(|code| code as u32) {
                Some(ERROR_PIPE_CONNECTED) => break,
                Some(ERROR_PIPE_LISTENING) if Instant::now() > until => return Err(io::ErrorKind::TimedOut.into()),
                // It ended before it said a word. A pipe that's closed tells whoever reads it.
                Some(ERROR_PIPE_LISTENING) if engine.ended(Duration::from_millis(5)) => break,
                Some(ERROR_PIPE_LISTENING) => {}
                _ => return Err(error),
            }
        }
        let (mut client, wait) = (0, PIPE_READMODE_BYTE | PIPE_WAIT);
        // SAFETY: the pipe is open, and what's written lives through the calls.
        unsafe {
            let known = GetNamedPipeClientProcessId(pipe, &mut client) != 0 && client == engine.id;
            if !known && !engine.ended(Duration::ZERO) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            if !known {
                DisconnectNamedPipe(pipe);
            }
            if SetNamedPipeHandleState(pipe, &wait, null(), null()) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(File::from(self.end))
    }
}

/// Starts the program without running it yet. It inherits its standard error and nothing else,
/// whatever another thread starts at the same moment. Rust's own `Command` can't promise that.
fn spawn(command: &Command, errors: &impl AsRawHandle, job: Arc<OwnedHandle>) -> io::Result<Process> {
    let errors = errors.as_raw_handle();
    let program = wide(command.get_program());
    let mut line = OsString::from("\"");
    line.push(command.get_program());
    line.push("\"");
    // Only tests have any, and none that needs a quote.
    for word in command.get_args() {
        line.push(" ");
        line.push(word);
    }
    let folder = command.get_current_dir().map(|dir| wide(dir.as_os_str()));
    let environment = environment(command);
    // SAFETY: the list is made as large as Windows asks and deleted at the end; each text ends in a
    // zero; and all that's pointed at lives through the call.
    unsafe {
        if SetHandleInformation(errors, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut size = 0;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
        let mut list = vec![0_usize; size.div_ceil(size_of::<usize>())];
        let list: LPPROC_THREAD_ATTRIBUTE_LIST = list.as_mut_ptr().cast();
        if InitializeProcThreadAttributeList(list, 1, 0, &mut size) == 0 {
            return Err(io::Error::last_os_error());
        }
        let inherited = [errors];
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            inherited.as_ptr().cast(),
            size_of_val(&inherited),
            null_mut(),
            null(),
        );
        let mut how = STARTUPINFOEXW { lpAttributeList: list, ..Default::default() };
        how.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        how.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        how.StartupInfo.hStdError = errors;
        let mut made = PROCESS_INFORMATION::default();
        let flags = CREATE_NO_WINDOW | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;
        let started = CreateProcessW(
            program.as_ptr(),
            wide(&line).as_mut_ptr(),
            null(),
            null(),
            1,
            flags,
            environment.as_ptr().cast(),
            folder.as_ref().map_or(null(), |folder| folder.as_ptr()),
            &how.StartupInfo,
            &mut made,
        );
        let error = io::Error::last_os_error();
        DeleteProcThreadAttributeList(list);
        if started == 0 {
            return Err(error);
        }
        Ok(Process { program: owned(made.hProcess)?, thread: owned(made.hThread)?, id: made.dwProcessId, job })
    }
}

/// Molly's variables with the command's changes, as Windows takes them: each ends in a zero, and
/// so does the lot.
fn environment(command: &Command) -> Vec<u16> {
    let changes: Vec<_> = command.get_envs().collect();
    let same = |a: &OsStr, b: &OsStr| a.eq_ignore_ascii_case(b);
    let kept = std::env::vars_os().filter(|(name, _)| !changes.iter().any(|(changed, _)| same(name, changed)));
    let all =
        kept.chain(changes.iter().filter_map(|(name, value)| Some((name.to_os_string(), (*value)?.to_os_string()))));
    all.flat_map(|(name, value)| {
        [name.as_os_str(), OsStr::new("="), &value]
            .map(|part| part.encode_wide().collect::<Vec<_>>())
            .concat()
            .into_iter()
            .chain([0])
    })
    .chain([0])
    .collect()
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}
