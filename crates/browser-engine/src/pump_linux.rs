//! Linux: the main thread sleeps on a lock, and looks after GLib, where Chromium keeps its
//! connection to X11.

use std::ffi::{c_int, c_void};
use std::sync::{Condvar, LazyLock, Mutex, PoisonError};
use std::time::Duration;

static WOKEN: Mutex<bool> = Mutex::new(false);
static WAKES: Condvar = Condvar::new();

type Iterate = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

/// `g_main_context_iteration`, from the GLib that came in with libcef.
static ITERATE: LazyLock<Option<Iterate>> = LazyLock::new(|| {
    // SAFETY: the name ends with a zero, and the function has this type in every GLib 2.
    unsafe {
        let found = libc::dlsym(libc::RTLD_DEFAULT, c"g_main_context_iteration".as_ptr());
        (!found.is_null()).then(|| std::mem::transmute::<*mut c_void, Iterate>(found))
    }
});

pub fn start() {}

pub fn wake() {
    *WOKEN.lock().unwrap_or_else(PoisonError::into_inner) = true;
    WAKES.notify_one();
}

pub fn wait(most: Duration) {
    let woken = WOKEN.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut woken, _) = WAKES.wait_timeout_while(woken, most, |woken| !*woken).unwrap_or_else(PoisonError::into_inner);
    *woken = false;
    drop(woken);
    let Some(iterate) = *ITERATE else { return };
    // SAFETY: null is GLib's main context, which belongs to this thread. Zero means it doesn't wait.
    // Not all at once, or a flood would keep the pages waiting. The rest comes with the next turn.
    for _ in 0..32 {
        if unsafe { iterate(std::ptr::null_mut(), 0) } == 0 {
            break;
        }
    }
}
