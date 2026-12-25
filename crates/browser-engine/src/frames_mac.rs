//! macOS: the graphics card's own surfaces go to Molly's Mach port, one message each, uncopied.

use std::cell::RefCell;
use std::ffi::{CString, c_char, c_void};
use std::time::Duration;

use browser_shared::message::{Frames as How, Layer};
use cef::AcceleratedPaintInfo;
use libc::mach_port_t;

use crate::tabs::{SETTINGS, Tab};
use crate::view;

const COMPLEX: u32 = 0x8000_0000;
const MOVE_SEND: u8 = 17;
const COPY_SEND: u32 = 19;
const SEND: i32 = 1;
const SEND_TIMEOUT: i32 = 0x10;

#[repr(C)]
struct Header {
    bits: u32,
    size: u32,
    remote: mach_port_t,
    local: mach_port_t,
    voucher: mach_port_t,
    id: i32,
}

/// One picture, in the system's layout for a message with one port, then what Molly reads.
#[repr(C, packed(4))]
struct Message {
    header: Header,
    parts: u32,
    surface: mach_port_t,
    unused: u32,
    unused_too: u16,
    right: u8,
    kind: u8,
    tab: u64,
    n: u64,
    layer: u32,
    w: u32,
    h: u32,
}

const _: () = assert!(size_of::<Message>() == 68);

unsafe extern "C" {
    static bootstrap_port: mach_port_t;
    fn bootstrap_look_up(bootstrap: mach_port_t, name: *const c_char, port: *mut mach_port_t) -> i32;
    fn mach_msg(
        message: *mut Header,
        what: i32,
        size: u32,
        room: u32,
        from: mach_port_t,
        timeout: u32,
        notify: mach_port_t,
    ) -> i32;
    fn mach_msg_destroy(message: *mut Header);
}

#[link(name = "IOSurface", kind = "framework")]
unsafe extern "C" {
    fn IOSurfaceCreateMachPort(surface: *const c_void) -> mach_port_t;
    fn IOSurfaceGetWidth(surface: *const c_void) -> usize;
    fn IOSurfaceGetHeight(surface: *const c_void) -> usize;
}

#[derive(Default)]
pub struct Frames {}

impl Frames {
    pub fn start_again(&self) {}
}

thread_local! {
    /// Molly's port and the name it was found under. It's kept as long as the engine runs.
    static PORT: RefCell<Option<(String, mach_port_t)>> = const { RefCell::new(None) };
}

/// Whether Chromium should hand over its own surfaces: only when Molly's port is there.
pub fn shared(how: &How) -> bool {
    port(how).is_some()
}

fn port(how: &How) -> Option<mach_port_t> {
    let How::Port(name) = how else { return None };
    PORT.with_borrow_mut(|known| {
        if let Some((_, port)) = known.as_ref().filter(|(known, _)| known == name) {
            return Some(*port);
        }
        let (text, mut port) = (CString::new(name.as_str()).ok()?, 0);
        // SAFETY: the name ends with a zero, and the port is one number.
        let found = unsafe { bootstrap_look_up(bootstrap_port, text.as_ptr(), &mut port) } == 0 && port != 0;
        if !found {
            eprintln!("Molly's port for pictures isn't there");
            return None;
        }
        *known = Some((name.clone(), port));
        Some(port)
    })
}

/// Sends a surface without waiting: a Molly that's busy mustn't hold up the engine.
pub fn pass_on(tab: &Tab, layer: Layer, info: &AcceleratedPaintInfo, next: impl FnOnce() -> u64) {
    let surface = info.shared_texture_io_surface.cast_const();
    if surface.is_null() {
        return;
    }
    // SAFETY: the surface lives during Chromium's call, which this is in.
    let (w, h) = unsafe { (IOSurfaceGetWidth(surface), IOSurfaceGetHeight(surface)) };
    // Molly draws all of it, so one with more than the page in it is as wrong as one of a single pixel.
    let content = &info.extra.content_rect;
    let size =
        if view::fits((content.width, content.height), (w as f64, h as f64)) { (w as i32, h as i32) } else { (1, 1) };
    if view::wrong(tab, layer, size) {
        return;
    }
    let Some(port) = SETTINGS.with(|s| port(&s.frames.borrow())) else { return };
    // SAFETY: as above. The right that's made goes with the message.
    let right = unsafe { IOSurfaceCreateMachPort(surface) };
    if right == 0 {
        return;
    }
    let mut message = Message {
        header: Header {
            bits: COMPLEX | COPY_SEND,
            size: size_of::<Message>() as u32,
            remote: port,
            local: 0,
            voucher: 0,
            id: 0,
        },
        parts: 1,
        surface: right,
        unused: 0,
        unused_too: 0,
        right: MOVE_SEND,
        kind: 0,
        tab: tab.number,
        n: next(),
        layer: (layer == Layer::List).into(),
        w: w as u32,
        h: h as u32,
    };
    let header = (&raw mut message).cast::<Header>();
    // SAFETY: the message is whole and as long as it says. One that wasn't sent still has its rights,
    // which are given back.
    unsafe {
        if mach_msg(header, SEND | SEND_TIMEOUT, size_of::<Message>() as u32, 0, 0, 0, 0) == 0 {
            return;
        }
        mach_msg_destroy(header);
    }
    // Molly has a thread that takes them as they come, so there's room again within moments.
    view::paint_again(tab.number, layer, Duration::from_millis(4));
}
