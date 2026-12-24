//! A tab keeps one frame handle for its lifetime. The socket reader and the retained Rune
//! element share it, including when a reconnect paints before the UI has read the tab list.

use rune::{El, SurfaceFit, Waker};

#[cfg(any(target_os = "linux", windows))]
use rune::NativeSurface;

#[cfg(not(any(target_os = "linux", windows)))]
pub use rune::NativeSurface as TabSurface;

#[cfg(target_os = "linux")]
#[derive(Clone, Default)]
pub struct TabSurface {
    native: NativeSurface,
    pixels: rune::Pixels,
}

#[cfg(target_os = "linux")]
impl TabSurface {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&self) {
        self.pixels.set(0, 0, Vec::new());
        self.native.clear();
    }
}

#[cfg(target_os = "linux")]
impl std::ops::Deref for TabSurface {
    type Target = NativeSurface;
    fn deref(&self) -> &Self::Target { &self.native }
}

#[cfg(target_os = "linux")]
impl std::fmt::Debug for TabSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.native.fmt(f) }
}

#[cfg(windows)]
#[derive(Clone, Default)]
pub struct TabSurface {
    native: NativeSurface,
    cpu: std::sync::Arc<std::sync::Mutex<CpuSurface>>,
}

#[cfg(windows)]
impl std::fmt::Debug for TabSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.native.fmt(f)
    }
}

#[cfg(windows)]
#[derive(Default)]
struct CpuSurface {
    pixels: rune::Pixels,
    frame_id: Option<u64>,
    waker: Option<Waker>,
}

#[cfg(windows)]
impl TabSurface {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&self) {
        self.native.clear();
        let mut cpu = self.cpu.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        cpu.frame_id = None;
        cpu.pixels.set(0, 0, Vec::new());
    }

    pub fn set_waker(&self, waker: Waker) {
        self.native.set_waker(waker.clone());
        self.cpu.lock().unwrap_or_else(std::sync::PoisonError::into_inner).waker = Some(waker);
    }

    pub fn has_frame(&self) -> bool {
        self.cpu.lock().unwrap_or_else(std::sync::PoisonError::into_inner).frame_id.is_some()
            || self.native.latest().is_some()
    }

    #[cfg(feature = "engine")]
    pub(crate) fn push_shared(&self, texture: rune::native_surface::windows::SharedTexture, frame_id: u64) {
        self.native.push_shared(texture, frame_id).ok();
    }
}

pub(crate) fn preview() -> TabSurface {
    let surface = TabSurface::new();
    #[cfg(windows)]
    let native = &surface.native;
    #[cfg(not(windows))]
    let native = &surface;
    native.push_bytes(rune::native_surface::synthetic(640, 360, 0), 1).ok();
    surface
}

/// Shows `page` (premultiplied BGRA) in a synthetic tab made by [`preview`].
pub(crate) fn preview_page(surface: &TabSurface, width: u32, height: u32, page: Vec<u8>) {
    use rune::native_surface::{ByteFrame, ColorInfo, Format};
    #[cfg(windows)]
    let native = &surface.native;
    #[cfg(not(windows))]
    let native = &surface;
    native.push_bytes(ByteFrame { width, height, format: Format::Bgra, color: ColorInfo::default(), planes: [page, Vec::new()] }, 2).ok();
}

pub(crate) fn wake_window(surface: &TabSurface, waker: &Waker) {
    surface.set_waker(waker.clone());
}

/// The newest frame's size in pixels. One the CPU drew on Windows counts as `asked`.
pub(crate) fn size(surface: &TabSurface, asked: (u32, u32)) -> Option<(u32, u32)> {
    #[cfg(windows)]
    if surface.cpu.lock().unwrap_or_else(std::sync::PoisonError::into_inner).frame_id.is_some() {
        return Some(asked);
    }
    let _ = asked;
    #[cfg(windows)]
    let surface = &surface.native;
    surface.latest().map(|frame| (frame.size[0], frame.size[1]))
}

pub(crate) fn draw(page: El, surface: &TabSurface) -> El {
    #[cfg(windows)]
    {
        let cpu = surface.cpu.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        return if cpu.frame_id.is_none() && surface.native.latest().is_some() {
            page.native_surface(&surface.native, SurfaceFit::Fill)
        } else {
            page.pixels_fit(&cpu.pixels, SurfaceFit::Fill)
        };
    }
    #[cfg(not(windows))]
    page.native_surface(surface, SurfaceFit::Fill)
}

pub(crate) fn draw_page(page: El, surface: &TabSurface, software: bool) -> El {
    #[cfg(target_os = "linux")]
    if software {
        return page.pixels_fit(&surface.pixels, SurfaceFit::Fill);
    }
    let _ = software;
    draw(page, surface)
}

#[cfg(all(feature = "engine", not(windows)))]
pub(crate) fn push_bgra(surface: &TabSurface, width: u32, height: u32, bgra: Vec<u8>, frame_id: u64) {
    use rune::native_surface::{ByteFrame, ColorInfo, Format};
    let frame = ByteFrame { width, height, format: Format::Bgra, color: ColorInfo::default(), planes: [bgra, Vec::new()] };
    #[cfg(target_os = "linux")]
    let mut rgba = frame.planes[0].clone();
    if surface.push_bytes(frame, frame_id).is_ok() {
        #[cfg(target_os = "linux")]
        {
            for px in rgba.chunks_exact_mut(4) {
                px.swap(0, 2);
                let alpha = u32::from(px[3]);
                if (1..255).contains(&alpha) {
                    for channel in &mut px[..3] {
                        *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
                    }
                }
            }
            surface.pixels.set(width, height, rgba);
        }
    }
}

#[cfg(all(windows, feature = "engine"))]
pub(crate) fn push_bgra(surface: &TabSurface, width: u32, height: u32, mut bgra: Vec<u8>, frame_id: u64) {
    let waker = {
        let mut cpu = surface.cpu.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if cpu.frame_id.is_some_and(|previous| frame_id <= previous) {
            return;
        }
        for pixel in bgra.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        cpu.pixels.set(width, height, bgra);
        cpu.frame_id = Some(frame_id);
        cpu.waker.clone()
    };
    if let Some(wake) = waker {
        wake();
    }
}

#[cfg(all(test, windows, feature = "engine"))]
#[test]
fn cpu_frames_reach_rune_as_rgba_pixels_without_a_native_texture() {
    let surface = TabSurface::new();
    push_bgra(&surface, 1, 1, vec![11, 22, 33, 255], 2);
    push_bgra(&surface, 1, 1, vec![0; 4], 1);
    assert!(surface.native.latest().is_none(), "CPU frames must use Rune Pixels, not NativeSurface");
    assert_eq!(surface.cpu.lock().unwrap().pixels.to_rgba(), Some((1, 1, vec![33, 22, 11, 255])));
    surface.clear();
    assert!(surface.cpu.lock().unwrap().frame_id.is_none());
}

#[cfg(all(test, target_os = "linux", feature = "engine"))]
#[test]
fn cef_frames_repaint_on_the_cpu_compositor() {
    let surface = TabSurface::new();
    let mut rt = rune::Runtime::new(
        surface.clone(),
        |surface, cx| draw_page(rune::el().key("page").size(8.0, 8.0), surface, cx.renderer_kind().is_cpu()),
        (8.0, 8.0),
        rune::Env::new(false, 1.0),
    );
    rt.set_renderer_kind(rune::RendererKind::Cpu);
    for (id, bgra, rgba) in [(1, [25, 60, 200, 255], [200, 60, 25, 255]), (2, [120, 40, 10, 255], [10, 40, 120, 255])] {
        push_bgra(&surface, 8, 8, bgra.repeat(64), id);
        rt.frame(id as f64);
        let (_, _, pixels) = rt.capture_subtree_pixels("page").unwrap().to_rgba().unwrap();
        assert_eq!(&pixels[..4], &rgba);
    }
}
