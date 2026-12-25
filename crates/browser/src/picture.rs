//! A page's newest picture, and how it gets on the screen: straight from the graphics card where
//! the system can share it, else from memory.

use std::cell::{Cell, RefCell};

use rune::native_surface::{ByteFrame, ColorInfo, Format};
use rune::{El, NativeSurface, Pixels, SurfaceFit};

/// The most pixels along a side: no screen or graphics card takes more.
const LONGEST: u32 = 16384;

/// One picture from the engine.
#[derive(Clone)]
pub(crate) struct Frame {
    pub n: u64,
    pub size: (u32, u32),
    pub sheet: Sheet,
}

#[derive(Clone)]
pub(crate) enum Sheet {
    /// Blue, green, red and alpha, row after row.
    Bytes(Vec<u8>),
    #[cfg(target_os = "macos")]
    Surface(rune::native_surface::macos::PixelBuffer),
    #[cfg(windows)]
    Texture(rune::native_surface::windows::SharedTexture),
}

impl Sheet {
    #[cfg(windows)]
    pub fn texture(name: String, fence: String, n: u64, (w, h): (u32, u32)) -> Sheet {
        Sheet::Texture(rune::native_surface::windows::SharedTexture::named(name, w, h).release_fence(fence, n))
    }
}

impl Frame {
    /// None when the sizes make no sense together.
    pub fn checked(n: u64, (w, h): (u32, u32), sheet: Sheet) -> Option<Frame> {
        if ![w, h].iter().all(|side| (1..=LONGEST).contains(side)) {
            return None;
        }
        #[allow(irrefutable_let_patterns)]
        if let Sheet::Bytes(bytes) = &sheet
            && bytes.len() as u64 != u64::from(w) * u64::from(h) * 4
        {
            return None;
        }
        Some(Frame { n, size: (w, h), sheet })
    }
}

#[derive(Default)]
enum Shown {
    #[default]
    Nothing,
    /// Not drawn yet, so it isn't known what draws.
    New(Frame),
    Card(NativeSurface),
    /// Where the processor draws the window.
    Memory(Pixels),
}

#[derive(Default)]
pub(crate) struct Picture {
    shown: RefCell<Shown>,
    size: Cell<Option<(u32, u32)>>,
    n: u64,
}

impl Picture {
    /// Its pixels across and down.
    pub fn size(&self) -> Option<(u32, u32)> {
        self.size.get()
    }

    /// Takes a newer picture. Whether it was newer.
    pub fn take(&mut self, frame: Frame, wake: &rune::Waker) -> bool {
        if frame.n <= self.n {
            return false;
        }
        self.n = frame.n;
        self.size.set(Some(frame.size));
        let shown = self.shown.get_mut();
        match (&*shown, frame) {
            (Shown::Card(surface), frame) => put(surface, frame),
            (Shown::Memory(pixels), Frame { size: (w, h), sheet: Sheet::Bytes(bytes), .. }) => {
                pixels.replace(w, h, turned(bytes));
            }
            (_, frame) => *shown = Shown::New(frame),
        }
        wake();
        true
    }

    pub fn clear(&mut self) {
        if let Shown::Card(surface) = self.shown.get_mut() {
            surface.clear();
        }
        *self = Picture::default();
    }

    /// Whether the graphics card couldn't show it.
    pub fn trouble(&self) -> bool {
        matches!(&*self.shown.borrow(), Shown::Card(surface) if surface.last_error().is_some())
    }

    /// Draws it over all of `el`. `software`: the processor draws the window.
    pub fn draw(&self, el: El, software: bool, wake: &rune::Waker) -> El {
        let mut shown = self.shown.borrow_mut();
        if matches!(*shown, Shown::New(_))
            && let Shown::New(frame) = std::mem::take(&mut *shown)
        {
            *shown = match frame {
                Frame { size: (w, h), sheet: Sheet::Bytes(bytes), .. } if software => {
                    Shown::Memory(Pixels::from_rgba(w, h, turned(bytes)))
                }
                frame => {
                    let surface = NativeSurface::new();
                    surface.set_waker(wake.clone());
                    put(&surface, frame);
                    Shown::Card(surface)
                }
            };
        }
        match &*shown {
            Shown::Card(surface) => el.native_surface(surface, SurfaceFit::Fill),
            Shown::Memory(pixels) => el.pixels_fit(pixels, SurfaceFit::Fill),
            Shown::Nothing | Shown::New(_) => el,
        }
    }
}

fn put(surface: &NativeSurface, frame: Frame) {
    let (width, height) = frame.size;
    // It's checked, so what can still go wrong shows up as the surface's own error.
    let _ = match frame.sheet {
        Sheet::Bytes(bytes) => surface.push_bytes(
            ByteFrame { width, height, format: Format::Bgra, color: ColorInfo::default(), planes: [bytes, Vec::new()] },
            frame.n,
        ),
        #[cfg(target_os = "macos")]
        Sheet::Surface(buffer) => surface.push(buffer, frame.n),
        #[cfg(windows)]
        Sheet::Texture(texture) => surface.push_shared(texture, frame.n),
    };
}

/// Red first, as memory pictures have it.
fn turned(mut bytes: Vec<u8>) -> Vec<u8> {
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(n: u64, w: u32, h: u32) -> Frame {
        Frame::checked(n, (w, h), Sheet::Bytes(vec![7; (w * h * 4) as usize])).unwrap()
    }

    #[test]
    fn a_picture_of_senseless_size_is_never_shown() {
        let of = |w, h, length| Frame::checked(1, (w, h), Sheet::Bytes(vec![0; length])).is_some();
        assert!(of(2, 3, 24));
        assert!(!of(2, 3, 23) && !of(2, 3, 28));
        assert!(!of(0, 3, 0) && !of(LONGEST + 1, 1, (LONGEST as usize + 1) * 4));
        assert!(!of(65536, 65536, 0), "what four bytes a pixel come to can't wrap around");
    }

    #[test]
    fn the_newest_picture_stays() {
        let wake: rune::Waker = std::sync::Arc::new(|| {});
        let mut picture = Picture::default();
        assert!(picture.take(frame(2, 4, 4), &wake));
        assert!(!picture.take(frame(1, 8, 8), &wake));
        assert_eq!(picture.size(), Some((4, 4)));
        let _ = picture.draw(rune::el(), true, &wake);
        assert!(picture.take(frame(3, 6, 5), &wake));
        assert_eq!(picture.size(), Some((6, 5)));
        picture.clear();
        assert_eq!(picture.size(), None);
        assert!(picture.take(frame(1, 2, 2), &wake), "a page that starts again counts from the start");
    }

    #[test]
    fn a_picture_drawn_by_the_processor_has_red_first() {
        assert_eq!(turned(vec![1, 2, 3, 4, 5, 6, 7, 8]), [3, 2, 1, 4, 7, 6, 5, 8]);
    }
}
