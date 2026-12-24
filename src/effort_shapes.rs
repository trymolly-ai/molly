//! The four blocks behind every reasoning icon, in a 16 unit box like every other Molly icon.
//!
//! They never change place or number, whichever agent and however many levels it offers: a level
//! fills more of them, and a block not reached yet is a small dot.

/// The box the blocks are drawn in.
pub const BOX: f32 = 16.0;
pub const BLOCKS: usize = 4;
/// A block fills in this many parts, for levels in between two of them.
pub const PARTS: u8 = 4;
/// Every block full.
pub const FULL: u8 = BLOCKS as u8 * PARTS;

const SIDE: f32 = 5.2;
const PITCH: f32 = 6.7;
/// A dot waiting to grow, and how much ink it gets.
pub const DOT: f32 = 1.7;
const DOT_INK: f32 = 0.5;

/// The middles of the blocks, in the order they fill: along the ground, then on top.
pub const MIDDLES: [[f32; 2]; BLOCKS] = {
    let (near, far) = (8.0 - PITCH / 2.0, 8.0 + PITCH / 2.0);
    [[near, far], [far, far], [near, near], [far, near]]
};

/// A square with round corners. Its numbers all move on springs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub side: f32,
    /// How much of the ink shows, 0 to 1.
    pub ink: f32,
    /// How far the inside has emptied, down to a thin outline.
    pub hollow: f32,
    /// How far the ink has turned to orange.
    pub cue: f32,
}

/// What an icon shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fill {
    /// The agent decides: four outlines.
    Auto,
    /// This many `PARTS` of the blocks, up to `FULL`. None is no reasoning: four dots.
    Parts(u8),
}

/// The icon for one state, with the last `orange` of its grown blocks in orange.
pub fn draw(fill: Fill, orange: usize) -> [Block; BLOCKS] {
    let grown = match fill {
        Fill::Auto => BLOCKS as f32,
        Fill::Parts(parts) => f32::from(parts.min(FULL)) / f32::from(PARTS),
    };
    let reached = grown.ceil() as usize;
    std::array::from_fn(|i| Block {
        side: DOT + (SIDE - DOT) * (grown - i as f32).clamp(0.0, 1.0),
        ink: if i < reached { 1.0 } else { DOT_INK },
        hollow: if fill == Fill::Auto { 1.0 } else { 0.0 },
        cue: if i < reached && i + orange >= reached { 1.0 } else { 0.0 },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blocks_fill_one_after_another() {
        let ink = |parts| draw(Fill::Parts(parts), 0).iter().filter(|b| b.ink >= 1.0).map(|b| b.side).sum::<f32>();
        assert_eq!(ink(0), 0.0);
        assert!((1..=FULL).all(|p| ink(p) > ink(p - 1)));
        assert_eq!(ink(FULL), SIDE * BLOCKS as f32);
    }

    #[test]
    fn full_blocks_stay_inside_the_icon_and_apart() {
        for [x, y] in MIDDLES {
            assert!([x, y].iter().all(|n| n - SIDE / 2.0 >= 0.0 && n + SIDE / 2.0 <= BOX));
        }
        const { assert!(PITCH - SIDE > 1.0) };
    }
}
