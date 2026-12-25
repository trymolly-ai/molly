//! Windows: pictures go to Molly in textures that both open by name.
//!
//! Chromium's own texture is only good while it's shown, so each is copied into one of three that
//! take turns. Molly raises a fence to a picture's number once it has read it, and only then is its
//! texture used again.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use browser_shared::message::{Carried, Frames as How, Layer};
use cef::AcceleratedPaintInfo;
use windows::Win32::Foundation::{GENERIC_ALL, HANDLE, HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_FENCE_FLAG_NONE, D3D11_FENCE_FLAG_SHARED, D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device1, ID3D11Device5,
    ID3D11DeviceContext4, ID3D11Fence, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4, IDXGIResource1};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Error, HSTRING, Interface, Owned, PCWSTR, Result};

use crate::tabs::Tab;
use crate::{channel, text, view};

/// One shown, one waiting, one being written.
const TURNS: usize = 3;
/// How long copying may take, in milliseconds, before the picture is given up. Windows takes a card for
/// hung after as long and resets it (`TdrDelay`), so nothing comes later. Every tab waits meanwhile. For
/// a page and its list that's still less than the 5 seconds after which Molly says that the browser isn't
/// answering.
const TIME_TO_COPY: u32 = 2000;

/// The graphics card that Chromium and Molly draw with.
struct Card {
    device: ID3D11Device5,
    context: ID3D11DeviceContext4,
    /// How far the copying is, and what tells it.
    done: ID3D11Fence,
    event: Owned<HANDLE>,
    copies: Cell<u64>,
}

thread_local! {
    /// Made once. None of it works on a computer without a card of its own.
    static CARD: Option<Rc<Card>> = Card::new().inspect_err(|e| eprintln!("pictures can't be shared: {e}")).ok().map(Rc::new);
}

fn card() -> Option<Rc<Card>> {
    CARD.with(Clone::clone)
}

/// The card Molly named, as two numbers with a comma between.
pub fn named_card() -> Option<(i32, u32)> {
    let named = std::env::var("MOLLY_BROWSER_GPU").ok()?;
    let (high, low) = named.split_once(',')?;
    Some((high.parse().ok()?, low.parse().ok()?))
}

impl Card {
    fn new() -> Result<Self> {
        // SAFETY: each call gets places of the right type for what it gives, which are checked after.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1()?;
            let adapter: IDXGIAdapter1 = match named_card() {
                Some((high, low)) => factory.EnumAdapterByLuid(LUID { LowPart: low, HighPart: high })?,
                None => factory.EnumAdapters1(0)?,
            };
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device: ID3D11Device5 = device.ok_or_else(Error::empty)?.cast()?;
            let mut done = None;
            device.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut done)?;
            Ok(Self {
                context: context.ok_or_else(Error::empty)?.cast()?,
                done: done.ok_or_else(Error::empty)?,
                event: Owned::new(CreateEventW(None, false, false, PCWSTR::null())?),
                copies: Cell::new(0),
                device,
            })
        }
    }

    /// Copies a part of `from` over all of `to`, and waits until the card has done it.
    fn copy(&self, from: &ID3D11Texture2D, part: &D3D11_BOX, to: &ID3D11Texture2D) -> Result<()> {
        let copy = self.copies.get() + 1;
        self.copies.set(copy);
        // SAFETY: both textures are this device's, and the part lies in both.
        unsafe {
            self.context.CopySubresourceRegion(to, 0, 0, 0, 0, from, 0, Some(part));
            self.context.Signal(&self.done, copy)?;
            self.context.Flush();
            if self.done.GetCompletedValue() >= copy {
                return Ok(());
            }
            self.done.SetEventOnCompletion(copy, *self.event)?;
            // An event from an earlier copy that came too late wakes it early.
            while self.done.GetCompletedValue() < copy {
                if WaitForSingleObject(*self.event, TIME_TO_COPY).0 != 0 {
                    return Err(Error::empty());
                }
            }
        }
        Ok(())
    }
}

/// The name stays while its handle is open.
struct Named {
    name: String,
    _handle: Owned<HANDLE>,
}

/// A name that no other program can guess.
fn name() -> Result<String> {
    text::random().map(|word| format!("molly-{word}")).map_err(|_| Error::empty())
}

struct Sheet {
    texture: ID3D11Texture2D,
    named: Named,
    n: Cell<u64>,
}

struct Turns {
    size: (u32, u32),
    sheets: Vec<Sheet>,
}

impl Turns {
    fn new(card: &Card, (w, h): (u32, u32)) -> Result<Self> {
        let sheet = || {
            let about = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32,
            };
            let (mut texture, name) = (None, name()?);
            // SAFETY: the description and the name live through the calls. The handle is closed once,
            // with the sheet.
            unsafe {
                card.device.CreateTexture2D(&about, None, Some(&mut texture))?;
                let texture: ID3D11Texture2D = texture.ok_or_else(Error::empty)?;
                let handle =
                    texture.cast::<IDXGIResource1>()?.CreateSharedHandle(None, GENERIC_ALL.0, &HSTRING::from(&name))?;
                Ok(Sheet { texture, named: Named { name, _handle: Owned::new(handle) }, n: Cell::new(0) })
            }
        };
        Ok(Self { size: (w, h), sheets: (0..TURNS).map(|_| sheet()).collect::<Result<_>>()? })
    }
}

/// What one layer of a tab is sent in.
struct Sending {
    /// Molly raises it to the number of the last picture it read.
    read: ID3D11Fence,
    named: Named,
    turns: Turns,
    /// The textures of the size before, until Molly reads a picture of this one.
    before: Option<(Turns, u64)>,
}

impl Sending {
    fn new(card: &Card, size: (u32, u32)) -> Result<Self> {
        let (mut read, name) = (None, name()?);
        // SAFETY: as for the textures.
        unsafe {
            card.device.CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut read)?;
            let read: ID3D11Fence = read.ok_or_else(Error::empty)?;
            let handle = read.CreateSharedHandle(None, GENERIC_ALL.0, &HSTRING::from(&name))?;
            Ok(Self {
                read,
                named: Named { name, _handle: Owned::new(handle) },
                turns: Turns::new(card, size)?,
                before: None,
            })
        }
    }
}

#[derive(Default)]
pub struct Frames([RefCell<Option<Sending>>; 2]);

impl Frames {
    /// Molly dropped what it had, and never says it read that.
    pub fn start_again(&self) {
        for layer in &self.0 {
            layer.take();
        }
    }
}

/// Whether Chromium should hand over its own textures.
pub fn shared(how: &How) -> bool {
    *how == How::Textures && card().is_some()
}

pub fn pass_on(tab: &Tab, layer: Layer, info: &AcceleratedPaintInfo, next: impl FnOnce() -> u64) {
    match try_pass_on(tab, layer, info, next) {
        Ok(true) => {}
        // All three wait for Molly, which reads one as it draws: 8 ms apart at 120 a second.
        Ok(false) => view::paint_again(tab.number, layer, Duration::from_millis(8)),
        Err(e) => eprintln!("a picture couldn't be shared: {e}"),
    }
}

fn try_pass_on(tab: &Tab, layer: Layer, info: &AcceleratedPaintInfo, next: impl FnOnce() -> u64) -> Result<bool> {
    let content = &info.extra.content_rect;
    if view::wrong(tab, layer, (content.width, content.height)) {
        return Ok(true);
    }
    let card = card().ok_or_else(Error::empty)?;
    let handle = HANDLE(info.shared_texture_handle);
    let mut about = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: Chromium's handle is good during its call, which this is in, and `about` is written.
    let from: ID3D11Texture2D = unsafe { card.device.cast::<ID3D11Device1>()?.OpenSharedResource1(handle)? };
    // SAFETY: as above.
    unsafe { from.GetDesc(&mut about) };
    let part = part((content.x, content.y, content.width, content.height), (about.Width, about.Height));
    let size = (part.right - part.left, part.bottom - part.top);

    let mut sending = tab.view.frames.0[usize::from(layer == Layer::List)].borrow_mut();
    if sending.is_none() {
        *sending = Some(Sending::new(&card, size)?);
    }
    let Some(sending) = sending.as_mut() else { return Ok(true) };
    // SAFETY: a plain question about a fence that's alive.
    let read = unsafe { sending.read.GetCompletedValue() };
    if sending.before.as_ref().is_some_and(|(_, first)| read >= *first) {
        sending.before = None;
    }
    let resized = sending.turns.size != size;
    if resized {
        // Only one older size is kept, so a window being dragged doesn't fill the card's memory.
        if sending.before.is_some() {
            return Ok(false);
        }
        let turns = std::mem::replace(&mut sending.turns, Turns::new(&card, size)?);
        sending.before = Some((turns, u64::MAX));
    }
    let Some(sheet) = sending.turns.sheets.iter().find(|sheet| sheet.n.get() <= read) else { return Ok(false) };
    card.copy(&from, &part, &sheet.texture)?;
    let n = next();
    sheet.n.set(n);
    if let Some((_, first)) = &mut sending.before {
        *first = (*first).min(n);
    }
    channel::show(
        tab.number,
        layer,
        n,
        size,
        Carried::Texture { name: sheet.named.name.clone(), fence: sending.named.name.clone() },
        Vec::new(),
    );
    Ok(true)
}

/// The page's part of a texture, which can be bigger than the page. All of it, when that makes no sense.
fn part((x, y, w, h): (i32, i32, i32, i32), (width, height): (u32, u32)) -> D3D11_BOX {
    let within = |at: i32, length: i32, most: u32| {
        let (at, length) = (u32::try_from(at).ok()?, u32::try_from(length).ok().filter(|l| *l > 0)?);
        Some((at, at.checked_add(length).filter(|end| *end <= most)?))
    };
    let ((left, right), (top, bottom)) =
        within(x, w, width).zip(within(y, h, height)).unwrap_or(((0, width), (0, height)));
    D3D11_BOX { left, top, front: 0, right, bottom, back: 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pages_part_of_a_texture_is_copied() {
        let sides = |rect, size| {
            let b = part(rect, size);
            (b.left, b.top, b.right, b.bottom)
        };
        assert_eq!(sides((0, 0, 80, 60), (100, 100)), (0, 0, 80, 60));
        assert_eq!(sides((10, 5, 80, 60), (100, 100)), (10, 5, 90, 65));
        for senseless in [(0, 0, 0, 0), (0, 0, 200, 60), (-1, 0, 80, 60), (50, 0, 80, 60), (i32::MAX, 0, i32::MAX, 1)] {
            assert_eq!(sides(senseless, (100, 90)), (0, 0, 100, 90));
        }
    }
}
