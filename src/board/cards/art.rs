//! Drawings: pictures made of SVG, which an agent writes. A drawing says its colours by name, as
//! in `fill="var(--blue)"`, so it's right in light and dark. Rune's reader draws it and opens
//! nothing outside it (`rune-image/src/svg.rs`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use rune::{Align, El, Image, SurfaceFit, col, el};
use rune_kit::Kit;

use crate::board::model::{MAX_ART, Tone};
use crate::state::Molly;
use crate::streamer::text;
use crate::theme::{self, MollyColors};

/// The most drawings kept ready to draw.
const KEPT: usize = 160;

/// The drawings on the page, each as large as it was last needed.
#[derive(Default)]
pub(crate) struct Drawings(RefCell<HashMap<u64, Kept>>);

#[derive(Default)]
struct Kept {
    /// How many points its long side was drawn for, and the picture.
    shown: Option<(f32, Image)>,
    /// The same one larger or smaller, on its way.
    next: Option<(f32, Image)>,
}

impl Drawings {
    /// Puts what has been drawn since the last call in place. Whether there was any.
    pub fn sync(&self) -> bool {
        let mut changed = false;
        for kept in self.0.borrow_mut().values_mut() {
            if let Some(next) = kept.next.take_if(|(_, image)| image.is_ready() || image.error().is_some()) {
                kept.shown = Some(next);
                changed = true;
            }
        }
        changed
    }

    /// Whether none is on its way.
    pub(crate) fn landed(&self) -> bool {
        self.0.borrow().values().all(|kept| kept.next.is_none())
    }
}

/// `svg` with the colours it names, and `currentColor` as the words' own.
pub(crate) fn coloured(svg: &str, mc: &MollyColors, dark: bool) -> String {
    let css = |c: rune::Color| {
        let [r, g, b] =
            [c.r, c.g, c.b].map(|v| (rune::color::extended_srgb_encode(v).clamp(0.0, 1.0) * 255.0).round() as u8);
        format!("#{r:02x}{g:02x}{b:02x}")
    };
    let mut out = svg.replace("currentColor", &css(mc.text)).replace("currentcolor", &css(mc.text));
    for (name, color) in [
        ("text", mc.text),
        ("muted", mc.text_muted),
        ("card", mc.composer_surface),
        ("page", mc.page_card),
        ("line", mc.text_quiet),
    ] {
        out = out.replace(&format!("var(--{name})"), &css(color));
    }
    for tone in &Tone::ALL[1..] {
        let toned = theme::toned(*tone, mc, dark);
        out = out
            .replace(&format!("var(--{})", tone.name()), &css(toned.hue))
            .replace(&format!("var(--{}-soft)", tone.name()), &css(toned.on.composer_surface));
    }
    out
}

/// Whether `svg` can be drawn, and how large it says it is. Waits for the drawing. What's wrong
/// is said to the agent that wrote it.
pub(crate) fn check(s: &Molly, svg: &str) -> Result<[f32; 2], String> {
    let long = svg.chars().count();
    if long > MAX_ART {
        return Err(format!("that's {long} characters of SVG; a drawing holds {MAX_ART}."));
    }
    let low = svg.to_ascii_lowercase();
    if low.contains("<text") {
        return Err("a drawing can't hold <text>. Put its words on the board as text, over it or beside it.".into());
    }
    if low.contains("<image") || low.contains("<foreignobject") {
        return Err("a drawing is shapes and paths only: no <image> and no HTML.".into());
    }
    let image = s.images.load_scaled(coloured(svg, &theme::colors(false), false).into_bytes(), 64.0, 1.0);
    image.wait().map_err(|why| {
        format!("the svg can't be drawn: {why}. It needs <svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=…>.")
    })?;
    Ok(image.intrinsic_size().filter(|size| size.iter().all(|v| v.is_finite() && *v > 0.0)).unwrap_or([4.0, 3.0]))
}

pub(super) fn drawing(s: &Molly, svg: &str, [w, h]: [f32; 2], scale: f32, k: &Kit, mc: &MollyColors, dark: bool) -> El {
    // In steps, so zooming doesn't draw it again on each frame.
    let want = w.max(h) * (scale * 1.01).log2().ceil().clamp(-3.0, 2.0).exp2();
    let mut hash = DefaultHasher::new();
    svg.hash(&mut hash);
    [mc.text, mc.page_card, mc.composer_surface].map(|c| [c.r, c.g, c.b].map(f32::to_bits)).hash(&mut hash);
    let mut all = s.drawings.0.borrow_mut();
    if all.len() >= KEPT {
        all.clear();
    }
    let kept = all.entry(hash.finish()).or_default();
    if kept.shown.as_ref().or(kept.next.as_ref()).is_none_or(|(size, _)| *size != want)
        && kept.next.as_ref().is_none_or(|(size, _)| *size != want)
    {
        let image = s.images.load_scaled(coloured(svg, mc, dark).into_bytes(), want, s.ui_scale);
        // The very same picture was still at hand.
        if image.is_ready() { kept.shown = Some((want, image)) } else { kept.next = Some((want, image)) }
    }
    match &kept.shown {
        Some((_, image)) if image.error().is_none() => el().size(w, h).pixels_fit(image.pixels(), SurfaceFit::Fit),
        Some(_) => col()
            .size(w, h)
            .center()
            .radius(theme::RADIUS_OVERLAY)
            .fill(mc.card_panel)
            .child(text("This drawing can’t be shown").font(k.ty.ui).color(mc.text_muted).align(Align::Center)),
        None => el().size(w, h),
    }
}
