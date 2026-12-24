//! How Molly moves: one calm, quick feel, from one place.
//!
//! - What leaves goes first, and fast. What replaces it then settles in, so two pages of words
//!   are never read through each other.
//! - What arrives travels a few points and comes to rest without passing it. Nothing bounces.
//! - Fades are timed and short; only travel is on a spring. A panel is solid well before it rests.
//! - Under Reduce Motion the travel goes and a short fade stays (Rune sees to that for transitions).

use rune::{Anim, Color, Curve, Easing, Effect, El, Spring, SpringPair, Transition, el};

/// Something coming to rest where it belongs.
const REST: Spring = Spring::new(0.26, 0.0);
/// Something carried across the page to a new place.
const CARRY: Spring = Spring::new(0.36, 0.0);
/// What's leaving is out of the way in this long: over before what follows can be read.
const OUT: Curve = Curve::tween(0.05, Easing::EASE_OUT);
/// What takes its place: hardly there until the other has gone. It eases in rather than waits,
/// since something that waits can't be pressed yet.
const IN: Curve = Curve::tween(0.18, Easing::cubic(0.45, 0.0, 0.2, 1.0));
/// A panel over the page: solid before the eye reaches its words.
const SOLID: Curve = Curve::tween(0.05, Easing::EASE_OUT);
const SHADE: Curve = Curve::tween(0.16, Easing::EASE_OUT);
const PANEL_OUT: Curve = Curve::tween(0.1, Easing::EASE_OUT);

/// Seconds a tooltip takes to come and to go. It only fades: next to the words it explains,
/// anything that moves is one more thing to look at.
pub(crate) const TIP: [f64; 2] = [0.1, 0.06];

/// How far a page rises as it arrives.
const RISE: f32 = 6.0;

fn rising(by: f32) -> Transition {
    Transition::asymmetric(Transition::offset(0.0, by).combined(Transition::opacity()), Transition::opacity())
}

/// A page, or part of one, that takes the place of another: a chat, the board, a settings section.
pub(crate) fn page(e: El) -> El {
    e.transition(rising(RISE)).transition_motion(REST, OUT).transition_opacity_motion(IN, OUT)
}

/// Words on the strip behind the chat box, which grows and folds as they change. The last ones go
/// at once: fading, they'd travel with the strip's edge.
pub(crate) fn turns(e: El) -> El {
    e.transition(Transition::opacity()).transition_motion(IN, Anim::INSTANT)
}

/// Something small that comes and goes in a line that stays, such as a header's button.
pub(crate) fn piece(e: El) -> El {
    e.transition(Transition::opacity()).transition_motion(IN, OUT)
}

/// A new row, `tall` points high, in a list whose other rows move down for it: it comes down with
/// them from over its place, at their own speed.
pub(crate) fn pushes(e: El, tall: f32) -> El {
    e.transition(rising(-tall)).transition_motion(rune::tok::motion::REFLOW, OUT).transition_opacity_motion(IN, OUT)
}

/// A column in the chat card, which the sidebar and the tools open beside. Its words wrap once,
/// for the width it lands at, and slide there with the card's edge.
pub(crate) fn beside(e: El, k: &rune_kit::Kit) -> El {
    e.hold_landing_width().offset_motion(crate::shell::sheet_spring(k))
}

/// A mark that follows the page or the pointer: it slides, stretches and changes colour on one
/// spring, and rests as soon as what it follows does.
pub(crate) fn follows(e: El) -> El {
    e.motion(REST).offset_motion(REST)
}

/// Something put on the board, where it stays: it comes forward the last bit.
pub(crate) fn placed(e: El) -> El {
    e.transition(Transition {
        springs: SpringPair::new(REST, REST),
        ..Transition::scale(0.94).combined(Transition::opacity())
    })
    .transition_motion(REST, OUT)
    .transition_opacity_motion(SHADE, OUT)
}

/// A line between things on the board, with its words: as they move it's drawn anew, all of it at
/// once.
pub(crate) fn line(e: El) -> El {
    e.instant_changes().transition(Transition::opacity()).transition_motion(SHADE, OUT)
}

/// Something whose own parts say how they arrive. It leaves as one, out of the way of what follows.
pub(crate) fn leaves(e: El) -> El {
    e.transition(Transition { insertion: Effect::IDENTITY, ..Transition::opacity() })
        .transition_motion(Anim::INSTANT, OUT)
}

/// Holds what opens under a row. It stays when that has gone, so the rows below uncover and cover it
/// as they pass, and two lines of words never cross.
pub(crate) fn fold(key: String) -> El {
    rune::col().key(key).w_full().clip_y()
}

/// A dialog over the window: `place` lays `card` out, over a shade of `ink`. The card is solid
/// almost at once and comes forward the last bit as the shade falls; they leave together.
pub(crate) fn dialog(place: El, ink: Color, card: El) -> El {
    let shade = el()
        .key("shade")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(ink)
        .a11y_hidden()
        .transition(Transition::opacity())
        .transition_motion(SHADE, Anim::INSTANT);
    let card = card
        .transition(Transition { springs: SpringPair::new(REST, REST), ..Transition::scale(0.97) })
        .transition_opacity_motion(SOLID, PANEL_OUT);
    // A press beside the card closes it, as Escape does, but the window around it is no button to read out.
    place
        .role("group")
        .transition(Transition { insertion: Effect::IDENTITY, ..Transition::opacity() })
        .transition_motion(Anim::INSTANT, PANEL_OUT)
        .child(shade)
        .child(card)
}

/// Something that turns into another as one page gives way to the next: whatever has the same
/// `name` there starts where this was seen and glides to its own place.
pub(crate) fn becomes(e: El, name: &'static str) -> El {
    e.matched(name).matched_crop().matched_motion(CARRY)
}

/// How the chat makes room for a message that was sent and closes up over a request that was
/// answered: in one glide, everything over it moving together.
pub(crate) fn settle(k: &rune_kit::Kit) -> Spring {
    if k.motion.control == Spring::NONE { Spring::NONE } else { REST }
}
