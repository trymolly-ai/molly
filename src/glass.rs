//! Glass: the window ground (the sidebar and the gutters around the pane cards) lets a blurred
//! view of the desktop through, using whatever the operating system offers:
//!
//! - macOS: a native material under the ground (Liquid Glass on macOS 26 and later, the system
//!   vibrancy before), tinted by `ground_glass`.
//! - Windows 11 (22H2 and later): Mica, drawn by the window manager behind the ground tint.
//! - Linux on Wayland: the compositor's blur, behind the thicker `ground_frost` tint, since that
//!   blur has no tint of its own.
//! - Anywhere else, and with "Reduce transparency" on, or the setting off: the solid ground.
//!
//! Pane cards, the composer and popovers stay opaque, so text never sits on the desktop.

use rune::{Color, Cx, El, SystemMaterial, Tx, WindowBackdrop, el};

use crate::state::{GlassOpacity, Molly};
use crate::theme::MollyColors;

/// How the window ground is drawn this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Solid,
    /// A native material under a thin tint (macOS).
    Material,
    /// The window manager's own backdrop behind a tint (Windows Mica).
    Mica,
    /// Compositor blur behind a thick tint (Wayland).
    Blur,
}

/// Whether this system can show glass at all.
pub fn available() -> bool {
    if cfg!(target_os = "macos") || cfg!(target_os = "windows") {
        return true;
    }
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

/// The whole-window backdrop this OS draws (macOS draws its glass as a material instead).
pub fn backdrop() -> WindowBackdrop {
    if cfg!(target_os = "windows") {
        WindowBackdrop::Mica
    } else if cfg!(target_os = "linux") {
        WindowBackdrop::Blur
    } else {
        WindowBackdrop::None
    }
}

/// Asks the window for transparency and its backdrop when the setting turns on, and takes them
/// back when it turns off. Run on every poll; it acts only when something changed.
pub fn sync(s: &mut Molly, tx: &mut Tx) {
    let want = s.settings.glass && s.settings.glass_opacity != GlassOpacity::Opaque && available();
    if want != s.glass_applied {
        s.glass_applied = want;
        tx.set_window_transparent(want);
        tx.set_window_backdrop(if want { backdrop() } else { WindowBackdrop::None });
    }
}

/// The look for this frame: solid until the window is transparent, while the person asks for
/// less transparency, and wherever the system turned the backdrop down.
pub fn look(s: &Molly, cx: &Cx<Molly>) -> Look {
    if !s.settings.glass
        || s.settings.glass_opacity == GlassOpacity::Opaque
        || !s.glass_applied
        || cx.system_reduced_transparency()
    {
        return Look::Solid;
    }
    if cfg!(target_os = "macos") {
        return Look::Material;
    }
    match cx.window_backdrop() {
        WindowBackdrop::Mica | WindowBackdrop::MicaAlt | WindowBackdrop::Acrylic => Look::Mica,
        WindowBackdrop::Blur => Look::Blur,
        _ => Look::Solid,
    }
}

/// The window ground's fill for `look`.
pub fn ground(look: Look, mc: &MollyColors) -> Color {
    match look {
        Look::Solid => mc.tray,
        Look::Material | Look::Mica => mc.ground_glass,
        Look::Blur => mc.ground_frost,
    }
}

/// What goes under the ground's children: the material's rect, covering the window. Its fill
/// is the solid ground, drawn only where the system can't show the material (the window not
/// yet transparent, too many materials), so that never reads as a grey flash.
pub fn underlay(look: Look, mc: &MollyColors) -> Option<El> {
    (look == Look::Material).then(|| {
        el().key("glass-material")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(mc.tray)
            .system_material(SystemMaterial::Glass)
    })
}
