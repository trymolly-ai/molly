//! On a Mac the engine shares its pictures as surfaces the graphics card already has. They can't
//! go through the socket: they come to a Mach port, one message each.
//!
//! Others in the person's session could look the port up, so its name can't be guessed, and each
//! message is checked before anything in it is used.

#![allow(unsafe_code)]

use std::ffi::{CString, c_char};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use browser_shared::message::Layer;
use libc::{mach_msg_type_number_t, mach_port_t};
use objc2_core_foundation::CFRetained;
use objc2_io_surface::IOSurfaceRef;
use rune::native_surface::ColorInfo;
use rune::native_surface::macos::PixelBuffer;

use crate::engine::Inbox;
use crate::picture::{Frame, Sheet};

type KernReturn = i32;
const SUCCESS: KernReturn = 0;
const RIGHT_RECEIVE: u32 = 1;
const MAKE_SEND: u32 = 20;
const MOVED_SEND: u8 = 17;
const PORT_DESCRIPTOR: u8 = 0;
const COMPLEX: u32 = 0x8000_0000;
const RECEIVE: i32 = 2;
const RECEIVE_LARGE: i32 = 4;
const RECEIVE_TIMEOUT: i32 = 0x100;
const TIMED_OUT: KernReturn = 0x1000_4003;
/// How often the thread looks whether it should stop, in milliseconds. As seldom as an engine at rest
/// wakes, and nobody notices that it ends this much later.
const TURN: u32 = 100;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Header {
    bits: u32,
    size: u32,
    remote: mach_port_t,
    local: mach_port_t,
    voucher: mach_port_t,
    id: i32,
}

/// One picture, as the engine sends it.
#[repr(C, packed(4))]
#[derive(Clone, Copy, Default)]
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

/// Room for what the system adds to the end of a message.
#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct Room {
    message: Message,
    more: [u8; 256],
}

unsafe extern "C" {
    static bootstrap_port: mach_port_t;
    static mach_task_self_: mach_port_t;
    fn mach_port_allocate(task: mach_port_t, right: u32, name: *mut mach_port_t) -> KernReturn;
    fn mach_port_insert_right(task: mach_port_t, name: mach_port_t, right: mach_port_t, kind: u32) -> KernReturn;
    fn mach_port_mod_refs(task: mach_port_t, name: mach_port_t, right: u32, by: i32) -> KernReturn;
    fn mach_port_deallocate(task: mach_port_t, name: mach_port_t) -> KernReturn;
    fn bootstrap_register(bootstrap: mach_port_t, name: *const c_char, port: mach_port_t) -> KernReturn;
    fn mach_msg(
        message: *mut Header,
        what: i32,
        sends: mach_msg_type_number_t,
        room: mach_msg_type_number_t,
        port: mach_port_t,
        timeout: u32,
        notify: mach_port_t,
    ) -> KernReturn;
    fn mach_msg_destroy(message: *mut Header);
}

/// Takes in pictures until it's dropped.
pub(crate) struct FramePort {
    pub name: String,
    stop: Arc<AtomicBool>,
}

impl FramePort {
    /// None when the system won't have it. Pictures then come the slow way.
    pub fn open(inbox: Arc<Inbox>) -> Option<FramePort> {
        let mut secret = [0_u8; 16];
        std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom").ok()?, &mut secret).ok()?;
        let name = format!("com.chloevpin.molly.frames.{:032x}", u128::from_le_bytes(secret));
        let known = CString::new(name.clone()).ok()?;
        let mut port = 0;
        // SAFETY: plain calls about a port that's ours from the first of them on.
        unsafe {
            if mach_port_allocate(mach_task_self_, RIGHT_RECEIVE, &mut port) != SUCCESS {
                return None;
            }
            if mach_port_insert_right(mach_task_self_, port, port, MAKE_SEND) != SUCCESS
                || bootstrap_register(bootstrap_port, known.as_ptr(), port) != SUCCESS
            {
                close(port);
                return None;
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stops = stop.clone();
        thread::spawn(move || {
            while !stops.load(Ordering::Relaxed) {
                if let Some((tab, layer, frame)) = receive(port) {
                    inbox.put_frame(tab, layer, frame);
                }
            }
            close(port);
        });
        Some(FramePort { name, stop })
    }
}

impl Drop for FramePort {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn close(port: mach_port_t) {
    // SAFETY: only this file has the port, and nothing reads it any more.
    unsafe {
        mach_port_deallocate(mach_task_self_, port);
        mach_port_mod_refs(mach_task_self_, port, RIGHT_RECEIVE, -1);
    }
}

/// The next picture. None when none came for a while, or what came isn't one.
fn receive(port: mach_port_t) -> Option<(u64, Layer, Frame)> {
    let mut room = Room { message: Message::default(), more: [0; 256] };
    let header = (&raw mut room).cast::<Header>();
    // SAFETY: the room is as large as it's said to be. A message too large for it stays where it
    // was, and is taken out and thrown away below.
    let result = unsafe {
        mach_msg(header, RECEIVE | RECEIVE_LARGE | RECEIVE_TIMEOUT, 0, size_of::<Room>() as u32, port, TURN, 0)
    };
    if result == TIMED_OUT {
        return None;
    }
    if result != SUCCESS {
        // SAFETY: with no room at all the message is destroyed by the system.
        unsafe { mach_msg(header, RECEIVE | RECEIVE_TIMEOUT, 0, 0, port, 0, 0) };
        thread::sleep(std::time::Duration::from_millis(1));
        return None;
    }
    let message = room.message;
    if !is_whole(&message) {
        // SAFETY: the system filled it in, and it's used no more. This gives back every right in it.
        unsafe { mach_msg_destroy(header) };
        return None;
    }
    let port = message.surface;
    let surface = IOSurfaceRef::lookup_from_mach_port(port);
    // SAFETY: the right came with the message, and the surface has a hold of its own now.
    unsafe { mach_port_deallocate(mach_task_self_, port) };
    let surface = surface?;
    let size = (surface.width() as u32, surface.height() as u32);
    if size != (message.w, message.h) {
        return None;
    }
    // SAFETY: the surface is alive, whole, and the engine writes no more to it while it's shown.
    let picture =
        unsafe { PixelBuffer::from_iosurface(CFRetained::as_ptr(&surface).as_ptr().cast(), ColorInfo::default()) }
            .ok()?;
    let layer = if message.layer == 0 { Layer::Page } else { Layer::List };
    Some((message.tab, layer, Frame::checked(message.n, size, Sheet::Surface(picture))?))
}

/// Whether a message is just what the engine sends: one port with a surface behind it, and numbers.
fn is_whole(message: &Message) -> bool {
    let Header { bits, size, .. } = message.header;
    bits & COMPLEX != 0
        && size as usize == size_of::<Message>()
        && message.parts == 1
        && message.kind == PORT_DESCRIPTOR
        && message.right == MOVED_SEND
        && !matches!(message.surface, 0 | u32::MAX)
        && message.layer <= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_that_isnt_a_picture_is_never_used() {
        let whole = Message {
            header: Header { bits: COMPLEX, size: size_of::<Message>() as u32, ..Header::default() },
            parts: 1,
            surface: 7,
            right: MOVED_SEND,
            kind: PORT_DESCRIPTOR,
            w: 1,
            h: 1,
            ..Message::default()
        };
        assert!(is_whole(&whole));
        assert!(!is_whole(&Message { parts: 2, ..whole }));
        assert!(!is_whole(&Message { surface: 0, ..whole }));
        assert!(!is_whole(&Message { surface: u32::MAX, ..whole }));
        assert!(!is_whole(&Message { right: 18, ..whole }));
        assert!(!is_whole(&Message { layer: 9, ..whole }));
        assert!(!is_whole(&Message { header: Header { size: 24, ..whole.header }, ..whole }));
        assert!(!is_whole(&Message { header: Header { bits: 0, ..whole.header }, ..whole }));
    }
}
