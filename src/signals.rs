//! Being told to stop from outside (`pkill molly`, a Linux logout or shutdown) quits as the window's
//! close button does, so the last words typed are saved and agents are stopped. macOS and Windows
//! say when a session ends in ways Rune already hears.

use std::io::Read;
use std::os::fd::IntoRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicI32, Ordering};

static TOLD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn told(_: libc::c_int) {
    // SAFETY: errno belongs to this thread, and `write` may be called from a signal handler.
    unsafe {
        #[cfg(target_os = "macos")]
        let errno = libc::__error();
        #[cfg(not(target_os = "macos"))]
        let errno = libc::__errno_location();
        let was = *errno;
        libc::write(TOLD.load(Ordering::Relaxed), [1u8].as_ptr().cast(), 1);
        *errno = was;
    }
}

/// Calls `quit` once, on a thread of its own, the first time the system asks Molly to stop. Asked
/// again, Molly ends at once, so one that hangs can still be stopped.
pub fn on_stop(quit: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    let (mut heard, tell) = UnixStream::pair()?;
    std::thread::Builder::new().name("molly-signals".into()).spawn(move || {
        if heard.read_exact(&mut [0]).is_ok() {
            quit();
        }
    })?;
    tell.set_nonblocking(true)?;
    TOLD.store(tell.into_raw_fd(), Ordering::Relaxed);
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: both structs are plain data that `sigaction` fills or reads, and `told` only
        // does what a signal handler may.
        unsafe {
            let mut now: libc::sigaction = std::mem::zeroed();
            // One that was ignored on purpose (`nohup`) stays ignored.
            if libc::sigaction(signal, std::ptr::null(), &mut now) != 0 || now.sa_sigaction != libc::SIG_DFL {
                continue;
            }
            now.sa_sigaction = told as *const () as usize;
            now.sa_flags = libc::SA_RESETHAND | libc::SA_RESTART;
            libc::sigemptyset(&mut now.sa_mask);
            libc::sigaction(signal, &now, std::ptr::null_mut());
        }
    }
    Ok(())
}
