//! Where an arrow runs: out of the side of one card that faces the other, and into that one's.
//! Between cards that aren't level it bends, so it leaves and arrives straight.

use rune::Path;

/// How far a line keeps from the card it goes to.
const AWAY: f32 = 6.0;
/// How far out of a card a bent line goes before it turns, at least and at most.
const REACH: [f32; 2] = [24.0, 160.0];
/// The least room for a line with a head that says which way it goes. Closer cards are joined round
/// their sides.
const ROOM: f32 = 24.0;
/// How far out a line goes to get round them, at least and at most.
const ROUND: [f32; 2] = [32.0, 80.0];
/// Cards nearer to level than this are joined by a straight line.
const LEVEL: f32 = 1.0;
/// How long a head's two strokes are, and how far they open.
const HEAD: f32 = 9.0;
const OPEN: f32 = 0.5;
/// In how many straight pieces a bend is measured.
const PIECES: usize = 24;

/// How far from a card's corner a line has to leave it.
const CORNER: f32 = 16.0;

/// What an end of a line holds on to. A round one is only reached in the middle of its sides.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hold {
    Card([f32; 4]),
    Round([f32; 4]),
    Point([f32; 2]),
}

impl Hold {
    /// The same with its corner at `to`.
    pub fn at(self, to: [f32; 2]) -> Self {
        match self {
            Hold::Card([.., w, h]) => Hold::Card([to[0], to[1], w, h]),
            Hold::Round([.., w, h]) => Hold::Round([to[0], to[1], w, h]),
            Hold::Point(_) => Hold::Point(to),
        }
    }

    /// How wide and tall it is.
    pub fn size(self) -> [f32; 2] {
        match self {
            Hold::Card([.., w, h]) | Hold::Round([.., w, h]) => [w, h],
            Hold::Point(_) => [0.0; 2],
        }
    }
}

/// Where a level line can run between two cards, across the way it goes: in the middle of the
/// smaller one if it can, else in the middle of what they share.
fn shared(i: usize, a: ([f32; 4], bool), b: ([f32; 4], bool)) -> Option<f32> {
    let mid = |r: [f32; 4]| r[i] + r[i + 2] / 2.0;
    let holds = |(r, round): ([f32; 4], bool), at: f32| {
        if round { (at - mid(r)).abs() <= LEVEL } else { at >= r[i] + CORNER && at <= r[i] + r[i + 2] - CORNER }
    };
    let (small, large) = if a.1 || !b.1 && a.0[i + 2] <= b.0[i + 2] { (a, b) } else { (b, a) };
    let (lo, hi) = (a.0[i].max(b.0[i]), (a.0[i] + a.0[i + 2]).min(b.0[i] + b.0[i + 2]));
    [mid(small.0), mid(large.0), (lo + hi) / 2.0]
        .into_iter()
        .find(|&at| (holds(small, at) || at == mid(small.0)) && (holds(large, at) || at == mid(large.0)))
}

/// A line from its first point to its last, with the two points that bend it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wire(pub [[f32; 2]; 4]);

fn plus(a: [f32; 2], b: [f32; 2], k: f32) -> [f32; 2] {
    [a[0] + b[0] * k, a[1] + b[1] * k]
}
fn less(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}
fn unit(v: [f32; 2]) -> [f32; 2] {
    let far = v[0].hypot(v[1]);
    if far > 0.001 { [v[0] / far, v[1] / far] } else { [1.0, 0.0] }
}
fn middle([x, y, w, h]: [f32; 4]) -> [f32; 2] {
    [x + w / 2.0, y + h / 2.0]
}

/// The space between two cards, across and down. Less than none is how much they overlap.
fn apart(a: [f32; 4], b: [f32; 4]) -> [f32; 2] {
    [0, 1].map(|i| (b[i] - (a[i] + a[i + 2])).max(a[i] - (b[i] + b[i + 2])))
}

/// The middle of the side of `r` that `way` faces.
fn side([x, y, w, h]: [f32; 4], way: [f32; 2]) -> [f32; 2] {
    let [mx, my] = middle([x, y, w, h]);
    [mx + way[0] * (w / 2.0 + AWAY), my + way[1] * (h / 2.0 + AWAY)]
}

/// Where the line from the middle of `r` to `p` leaves it.
fn edge(r: [f32; 4], p: [f32; 2]) -> [f32; 2] {
    let mid = middle(r);
    let to = less(p, mid);
    let k = [(r[2] / 2.0 + AWAY) / to[0].abs().max(0.001), (r[3] / 2.0 + AWAY) / to[1].abs().max(0.001)];
    plus(mid, to, k[0].min(k[1]).min(1.0))
}

/// How far `p` is from the line through `points`.
pub fn far(points: &[[f32; 2]], p: [f32; 2]) -> f32 {
    points
        .windows(2)
        .map(|ab| {
            let (along, to) = (less(ab[1], ab[0]), less(p, ab[0]));
            let long = along[0] * along[0] + along[1] * along[1];
            let t = if long > 0.0 { ((to[0] * along[0] + to[1] * along[1]) / long).clamp(0.0, 1.0) } else { 0.0 };
            let gap = less(p, plus(ab[0], along, t));
            gap[0].hypot(gap[1])
        })
        .fold(f32::INFINITY, f32::min)
}

/// Whether the line through `points` goes through `[x, y, w, h]`.
pub fn crosses(points: &[[f32; 2]], [x, y, w, h]: [f32; 4]) -> bool {
    points.windows(2).any(|ab| {
        let along = less(ab[1], ab[0]);
        let (mut enter, mut leave) = (0.0f32, 1.0f32);
        for (at, by, lo, hi) in [(ab[0][0], along[0], x, x + w), (ab[0][1], along[1], y, y + h)] {
            if by.abs() < 1e-6 {
                if at < lo || at > hi {
                    return false;
                }
                continue;
            }
            let (a, b) = ((lo - at) / by, (hi - at) / by);
            (enter, leave) = (enter.max(a.min(b)), leave.min(a.max(b)));
        }
        enter <= leave
    })
}

impl Wire {
    fn straight(a: [f32; 2], b: [f32; 2]) -> Wire {
        Wire([a, plus(a, less(b, a), 1.0 / 3.0), plus(a, less(b, a), 2.0 / 3.0), b])
    }

    pub fn between(from: Hold, to: Hold) -> Wire {
        let (a, b) = match (from, to) {
            (Hold::Point(a), Hold::Point(b)) => return Wire::straight(a, b),
            (Hold::Card(r) | Hold::Round(r), Hold::Point(p)) => return Wire::straight(edge(r, p), p),
            (Hold::Point(p), Hold::Card(r) | Hold::Round(r)) => return Wire::straight(p, edge(r, p)),
            (Hold::Card(a) | Hold::Round(a), Hold::Card(b) | Hold::Round(b)) => (a, b),
        };
        let round = |hold| matches!(hold, Hold::Round(_));
        let [across, down] = apart(a, b);
        let (ma, mb) = (middle(a), middle(b));
        if across.max(down) < ROOM {
            return Wire::round(a, b, 1.0);
        }
        let way = if across >= down { [(mb[0] - ma[0]).signum(), 0.0] } else { [0.0, (mb[1] - ma[1]).signum()] };
        let (mut p, mut q) = (side(a, way), side(b, [-way[0], -way[1]]));
        let i = usize::from(way[0] != 0.0);
        if let Some(at) = shared(i, (a, round(from)), (b, round(to))) {
            (p[i], q[i]) = (at, at);
        }
        let off = if way[0] == 0.0 { p[0] - q[0] } else { p[1] - q[1] };
        if off.abs() <= LEVEL {
            return Wire::straight(p, q);
        }
        // Further where it has far to go sideways, so it still arrives straight.
        let out = (across.max(down) * 0.5).max(off.abs() * 0.3).clamp(REACH[0], REACH[1]);
        Wire([p, plus(p, way, out), plus(q, way, -out), q])
    }

    /// Round two cards that are too close for a line between them: out of the side both have free, and
    /// back into it, so it never runs through their words. `way`: 1 round the right or the foot, -1 round
    /// the left or the top.
    fn round(a: [f32; 4], b: [f32; 4], way: f32) -> Wire {
        let [across, down] = apart(a, b);
        let i = usize::from(across > down);
        let side = |r: [f32; 4]| if way > 0.0 { r[i] + r[i + 2] } else { r[i] };
        let (ma, mb) = (middle(a), middle(b));
        let furthest = if way > 0.0 { side(a).max(side(b)) } else { side(a).min(side(b)) };
        let past = furthest + way * (AWAY + ((ma[1 - i] - mb[1 - i]).abs() * 0.5).clamp(ROUND[0], ROUND[1]));
        let at = |mid: [f32; 2], out: f32| if i == 0 { [out, mid[1]] } else { [mid[0], out] };
        Wire([at(ma, side(a) + way * AWAY), at(ma, past), at(mb, past), at(mb, side(b) + way * AWAY)])
    }

    /// The way round the other side, for a line that goes round two close cards.
    pub fn other_way(from: Hold, to: Hold) -> Option<Wire> {
        let (Hold::Card(a) | Hold::Round(a), Hold::Card(b) | Hold::Round(b)) = (from, to) else { return None };
        let [across, down] = apart(a, b);
        (across.max(down) < ROOM).then(|| Wire::round(a, b, -1.0))
    }

    /// The way along the sides it joins: 0 when it leaves them up or down, 1 when it does sideways.
    pub fn along(&self) -> usize {
        let out = less(self.0[1], self.0[0]);
        usize::from(out[0].abs() > out[1].abs())
    }

    /// The same with end `n`, 0 or 1, moved `by` along its side. A level one moves whole, and so
    /// stays level.
    pub fn beside(mut self, n: usize, by: f32) -> Wire {
        let i = self.along();
        let level = (self.0[0][i] - self.0[3][i]).abs() <= LEVEL;
        for (k, p) in self.0.iter_mut().enumerate() {
            if level || k / 2 == n {
                p[i] += by;
            }
        }
        self
    }

    pub fn at(&self, t: f32) -> [f32; 2] {
        let [a, b, c, d] = self.0;
        let u = 1.0 - t;
        let k = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        [0, 1].map(|i| a[i] * k[0] + b[i] * k[1] + c[i] * k[2] + d[i] * k[3])
    }

    pub fn points(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        (0..=PIECES).map(|i| self.at(i as f32 / PIECES as f32))
    }

    pub fn middle(&self) -> [f32; 2] {
        self.at(0.5)
    }

    /// The rect it fills.
    pub fn bounds(&self) -> [f32; 4] {
        let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for p in self.points() {
            for i in 0..2 {
                (lo[i], hi[i]) = (lo[i].min(p[i]), hi[i].max(p[i]));
            }
        }
        [lo[0], lo[1], (hi[0] - lo[0]).max(1.0), (hi[1] - lo[1]).max(1.0)]
    }

    /// How far `p` is from it.
    pub fn far(&self, p: [f32; 2]) -> f32 {
        far(&self.points().collect::<Vec<_>>(), p)
    }

    /// Its line, and a head at either end, moved by `[-x, -y]`.
    pub fn path(&self, [x, y]: [f32; 2], heads: [bool; 2]) -> Path {
        let [a, b, c, d] = self.0.map(|p| [p[0] - x, p[1] - y]);
        // Drawn as one stroke where it's straight, so its ink is even.
        let (along, long) = (less(d, a), less(d, a)[0].hypot(less(d, a)[1]).max(0.01));
        let off = |p: [f32; 2]| {
            let p = less(p, a);
            ((along[0] * p[1] - along[1] * p[0]) / long).abs()
        };
        let begun = Path::new().move_to(a);
        let mut path = if off(b).max(off(c)) < 0.05 { begun.line_to(d) } else { begun.cubic_to(b, c, d) };
        let tips = [(a, unit(less(a, if b == a { d } else { b }))), (d, unit(less(d, if c == d { a } else { c })))];
        for ((tip, way), _) in tips.into_iter().zip(heads).filter(|(_, head)| *head) {
            let stroke = |turn: f32| {
                let (sin, cos) = turn.sin_cos();
                plus(tip, [way[0] * cos - way[1] * sin, way[0] * sin + way[1] * cos], -HEAD)
            };
            path = path.move_to(stroke(OPEN)).line_to(tip).line_to(stroke(-OPEN));
        }
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_runs_between_the_sides_that_face_each_other() {
        let (a, b) = ([0.0, 0.0, 100.0, 40.0], [200.0, 0.0, 100.0, 40.0]);
        let level = Wire::between(Hold::Card(a), Hold::Card(b));
        assert_eq!((level.0[0], level.0[3]), ([100.0 + AWAY, 20.0], [200.0 - AWAY, 20.0]));
        assert!(level.far([150.0, 20.0]) < 0.1 && level.far([150.0, 60.0]) > 39.0);
        let below = Wire::between(Hold::Card(a), Hold::Card([140.0, 300.0, 100.0, 40.0]));
        assert_eq!((below.0[0], below.0[3]), ([50.0, 40.0 + AWAY], [190.0, 300.0 - AWAY]));
        assert_eq!(below.0[1][0], 50.0, "it leaves straight down");
    }

    #[test]
    fn a_line_between_cards_that_touch_goes_round_their_words() {
        let a = [0.0, 0.0, 240.0, 60.0];
        for b in [
            [0.0, 60.0, 240.0, 60.0],
            [0.0, 76.0, 240.0, 60.0],
            [0.0, 60.0, 300.0, 60.0],
            [240.0, 0.0, 240.0, 60.0],
            [250.0, 10.0, 240.0, 90.0],
        ] {
            let w = Wire::between(Hold::Card(a), Hold::Card(b));
            let points: Vec<_> = w.points().collect();
            assert!(!crosses(&points, a) && !crosses(&points, b), "{b:?}: {w:?}");
            assert!(less(w.0[3], w.0[0])[0].hypot(less(w.0[3], w.0[0])[1]) > 30.0);
        }
    }

    #[test]
    fn a_line_is_straight_wherever_it_can_be() {
        let (wide, small) = ([0.0, 0.0, 300.0, 40.0], [200.0, 200.0, 80.0, 40.0]);
        for (from, to) in [(wide, small), (small, wide)] {
            let w = Wire::between(Hold::Card(from), Hold::Card(to));
            assert_eq!((w.0[0][0], w.0[3][0]), (240.0, 240.0), "through the middle of the smaller one");
        }
        let round = Wire::between(Hold::Round(wide), Hold::Card(small));
        assert_eq!((round.0[0][0], round.0[3][0]), (150.0, 240.0), "a round one is only reached in its middle");
    }

    #[test]
    fn a_line_crosses_a_box_between_its_points() {
        let line = [[0.0, 0.0], [100.0, 100.0]];
        assert!(crosses(&line, [40.0, 45.0, 10.0, 10.0]));
        assert!(!crosses(&line, [60.0, 0.0, 10.0, 10.0]));
        assert!(crosses(&[[0.0, 5.0], [100.0, 5.0]], [40.0, 0.0, 10.0, 10.0]), "level");
    }

    #[test]
    fn a_line_to_a_point_leaves_the_card_toward_it() {
        let w = Wire::between(Hold::Card([0.0, 0.0, 100.0, 100.0]), Hold::Point([250.0, 50.0]));
        assert_eq!((w.0[0], w.0[3]), ([100.0 + AWAY, 50.0], [250.0, 50.0]));
        let inside = Wire::between(Hold::Card([0.0, 0.0, 100.0, 100.0]), Hold::Point([60.0, 50.0]));
        assert!(inside.bounds().iter().all(|v| v.is_finite()));
    }
}
