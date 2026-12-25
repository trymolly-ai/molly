//! Made-up text for tests, the same every time.

pub struct Random(u64);

impl Random {
    pub fn new() -> Random {
        Random(0x9e37_79b9_7f4a_7c15)
    }

    pub fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % most
    }

    /// Up to `most` of the `pieces`, one after another, with an odd character here and there.
    pub fn text(&mut self, pieces: &[&str], most: usize) -> String {
        let mut text = String::new();
        for _ in 0..self.below(most + 1) {
            match self.below(8) {
                0 => text.push(char::from_u32(self.below(0x3100) as u32).unwrap_or('x')),
                1 => text.push(char::from(self.below(128) as u8)),
                _ => text.push_str(pieces[self.below(pieces.len())]),
            }
        }
        text
    }
}
