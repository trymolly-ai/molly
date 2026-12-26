//! macOS: the main thread sleeps in the system's run loop. Chromium's timers and its surfaces
//! depend on that loop.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::Duration;

use objc2::rc::autoreleasepool;

#[repr(C)]
struct SourceContext {
    version: isize,
    info: *mut c_void,
    unused: [*const c_void; 7],
    perform: extern "C" fn(*mut c_void),
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: *const c_void;
    static kCFRunLoopCommonModes: *const c_void;
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopSourceCreate(allocator: *const c_void, order: isize, context: *mut SourceContext) -> *mut c_void;
    fn CFRunLoopAddSource(on: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopSourceSignal(source: *mut c_void);
    fn CFRunLoopWakeUp(run_loop: *mut c_void);
    fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_one: u8) -> i32;
}

/// Its only use is to make the run loop return.
static WAKER: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

extern "C" fn nothing(_: *mut c_void) {}

pub fn start() {
    let mut context = SourceContext { version: 0, info: null_mut(), unused: [null(); 7], perform: nothing };
    // SAFETY: the context has CoreFoundation's layout for version 0 and is copied before the call
    // returns. The source is never freed.
    unsafe {
        let source = CFRunLoopSourceCreate(null(), 0, &mut context);
        if source.is_null() {
            return;
        }
        CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
        WAKER.store(source, Ordering::Release);
        CFRunLoopSourceSignal(source);
    }
}

pub fn wake() {
    let source = WAKER.load(Ordering::Acquire);
    if source.is_null() {
        return;
    }
    // SAFETY: the source lives as long as the engine, and both calls may come from any thread.
    unsafe {
        CFRunLoopSourceSignal(source);
        CFRunLoopWakeUp(CFRunLoopGetMain());
    }
}

pub fn wait(most: Duration) {
    // SAFETY: called on the main thread, with one of the system's own modes.
    autoreleasepool(|_| unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, most.as_secs_f64(), 1) });
}
