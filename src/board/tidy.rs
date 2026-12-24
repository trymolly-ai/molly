//! Setting things straight: each stays where it is against the others, and only the gaps between
//! them and the lines they stand along are made even. What has no place yet, and is joined by
//! arrows, gets one along them.

use super::model::{ARROW_GAP, GAP, bounds};
use super::wire::{self, Hold, Wire};

/// An arrow between two of the things, by their places in the list, and the size of its words.
pub(super) struct Link {
    pub ends: [usize; 2],
    pub words: [f32; 2],
}

/// How far apart two edges can be and still have been meant to line up.
const NEAR: f32 = 40.0;
/// How much of an arrow stays to be seen beside its words.
const SEEN: f32 = 52.0;
/// How much of the lower of two things has to be level with the other for them to be beside each
/// other, and not one above the other.
const LEVEL: f32 = 0.25;
/// How often what lines up is brought together. Each time carries it one thing further.
const ROUNDS: usize = 64;

/// Whether two things follow each other across (0) or down (1).
fn axis(a: [f32; 4], b: [f32; 4]) -> usize {
    let shared = |i: usize| ((a[i] + a[i + 2]).min(b[i] + b[i + 2]) - a[i].max(b[i])) / a[i + 2].min(b[i + 2]).max(1.0);
    usize::from(shared(1) <= LEVEL || shared(1) < shared(0))
}

/// Where the corner of each thing goes, from 0. No two are nearer to each other than `GAP`, things
/// along an arrow have the room to see it, and `over` is what each needs above it.
pub(super) fn straighten(rects: &[[f32; 4]], over: &[f32], links: &[Link]) -> Vec<[f32; 2]> {
    let [x, y] = [0, 1].map(|i| even(i, rects, over, links));
    x.into_iter().zip(y).map(|(x, y)| [x, y]).collect()
}

/// `straighten` along one axis.
fn even(i: usize, rects: &[[f32; 4]], over: &[f32], links: &[Link]) -> Vec<f32> {
    let half = |n: usize| rects[n][i + 2] / 2.0;
    let middle = |n: usize| rects[n][i] + half(n);
    let follow = |a: usize, b: usize| axis(rects[a], rects[b]) == i;
    let (along, across): (Vec<&Link>, Vec<&Link>) = links.iter().partition(|link| follow(link.ends[0], link.ends[1]));
    let mut order: Vec<usize> = (0..rects.len()).collect();
    order.sort_by(|&a, &b| middle(a).total_cmp(&middle(b)));

    let joined: Vec<bool> = (0..rects.len()).map(|n| along.iter().any(|link| link.ends.contains(&n))).collect();
    let gap = |a: usize, b: usize| {
        let least = if i == 1 { over[b].max(GAP) } else { GAP };
        if !joined[a] || !joined[b] {
            return least;
        }
        let words =
            along.iter().filter(|link| link.ends == [a, b] || link.ends == [b, a]).map(|link| link.words[i].ceil());
        words.filter(|w| *w > 0.0).map(|w| w + SEEN).fold(ARROW_GAP.max(least), f32::max)
    };
    // What each has to keep clear of on its way back to 0, in the order they get their places.
    let mut before: Vec<Vec<(usize, f32)>> = vec![Vec::new(); rects.len()];
    for (n, &b) in order.iter().enumerate() {
        before[b] = order[..n].iter().filter(|&&a| follow(a, b)).map(|&a| (a, rects[a][i + 2] + gap(a, b))).collect();
    }

    // What an arrow joins across lines up by the middle, and the rest by the edge they start at.
    let mut lined: Vec<[(usize, f32); 2]> = Vec::new();
    let mut centred = vec![false; rects.len()];
    for &&Link { ends: [a, b], .. } in &across {
        if (middle(a) - middle(b)).abs() > half(a).min(half(b)) {
            continue;
        }
        lined.push([(a, half(a)), (b, half(b))]);
        (centred[a], centred[b]) = (true, true);
    }
    for (n, &a) in order.iter().enumerate().filter(|(_, a)| !centred[**a]) {
        let near = |b: &usize| !centred[*b] && !follow(a, *b) && (rects[a][i] - rects[*b][i]).abs() <= NEAR;
        lined.extend(order[n + 1..].iter().copied().filter(near).map(|b| [(a, 0.0), (b, 0.0)]));
    }

    let mut at = vec![0.0f32; rects.len()];
    for round in 0..=ROUNDS {
        for &b in &order {
            at[b] = before[b].iter().map(|&(a, clear)| at[a] + clear).fold(at[b], f32::max);
        }
        if round == ROUNDS {
            break;
        }
        let mut moved = false;
        for pair in &lined {
            let line = pair.iter().map(|&(n, by)| at[n] + by).fold(0.0, f32::max);
            for &(n, by) in pair {
                let to = (line - by).round();
                if to > at[n] {
                    (at[n], moved) = (to, true);
                }
            }
        }
        if !moved {
            break;
        }
    }
    at
}

/// About what a page shows at its full size over the chat box.
const PAGE: [f32; 2] = [1_000.0, 420.0];

/// Where the corner of each thing goes, from 0, when all that's known is what the arrows say: each
/// step comes after those that lead to it, across, or down where that keeps more of it readable.
/// What no arrow joins stands over the rest if it was listed before them, else under.
pub(super) fn flow(holds: &[Hold], over: &[f32], links: &[Link]) -> Vec<[f32; 2]> {
    let sizes: Vec<[f32; 2]> = holds.iter().map(|hold| hold.size()).collect();
    let mut part: Vec<usize> = (0..sizes.len()).collect();
    for link in links {
        let [a, b] = link.ends.map(|n| part[n]);
        for p in &mut part {
            if *p == b {
                *p = a;
            }
        }
    }
    let joined = |n: usize| links.iter().any(|link| link.ends.contains(&n));
    let first = (0..sizes.len()).find(|&n| joined(n)).unwrap_or(sizes.len());
    let mut to = vec![[0.0; 2]; sizes.len()];
    let mut foot = 0.0;
    let mut wide = PAGE[0];
    for n in 0..first {
        to[n] = [0.0, foot + over[n]];
        foot = to[n][1] + sizes[n][1] + GAP;
    }
    let mut parts: Vec<usize> = Vec::new();
    for n in (0..sizes.len()).filter(|&n| joined(n)) {
        if !parts.contains(&part[n]) {
            parts.push(part[n]);
        }
    }
    for p in parts {
        let these: Vec<usize> = (0..sizes.len()).filter(|&n| part[n] == p).collect();
        let ways = [0, 1].map(|i| steps(i, &these, holds, over, links));
        let fits = |way: &(Vec<[f32; 2]>, [f32; 2])| (PAGE[0] / way.1[0]).min(PAGE[1] / way.1[1]).min(1.0);
        let (places, [w, h]) = if fits(&ways[1]) > fits(&ways[0]) { &ways[1] } else { &ways[0] };
        for (&n, at) in these.iter().zip(places) {
            to[n] = [at[0], foot + at[1]];
        }
        (foot, wide) = (foot + h + 2.0 * GAP, wide.max(*w));
    }
    let (mut x, mut tall) = (0.0, 0.0f32);
    for n in (first..sizes.len()).filter(|&n| !joined(n)) {
        if x > 0.0 && x + sizes[n][0] > wide {
            (x, foot, tall) = (0.0, foot + tall + GAP, 0.0);
        }
        to[n] = [x, foot + over[n]];
        (x, tall) = (x + sizes[n][0] + GAP, tall.max(over[n] + sizes[n][1]));
    }
    to
}

/// `these` in a line of steps along `i`, those of one step beside each other, and the size it comes to.
fn steps(i: usize, these: &[usize], holds: &[Hold], over: &[f32], links: &[Link]) -> (Vec<[f32; 2]>, [f32; 2]) {
    let j = 1 - i;
    let place = |n: usize| these.iter().position(|&t| t == n);
    let links: Vec<([usize; 2], f32)> =
        links.iter().filter_map(|link| Some(([place(link.ends[0])?, place(link.ends[1])?], link.words[i]))).collect();
    let (size, over) = (|n: usize| holds[these[n]].size(), |n: usize| over[these[n]]);
    // An arrow that leads back to where it came from says nothing about what's first.
    let mut ahead: Vec<Vec<usize>> = vec![Vec::new(); these.len()];
    for &([a, b], _) in &links {
        let (mut seen, mut left) = (vec![false; these.len()], vec![b]);
        while let Some(n) = left.pop() {
            if !std::mem::replace(&mut seen[n], true) {
                left.extend(&ahead[n]);
            }
        }
        if !seen[a] {
            ahead[a].push(b);
        }
    }
    let mut step = vec![0usize; these.len()];
    for _ in 0..these.len() {
        let was = step.clone();
        for a in 0..these.len() {
            for &b in &ahead[a] {
                step[b] = step[b].max(step[a] + 1);
            }
        }
        if step == was {
            break;
        }
    }
    let mut at = vec![[0.0f32; 2]; these.len()];
    let mut along = 0.0;
    for s in 0..=step.iter().copied().max().unwrap_or(0) {
        // In the order of what leads to them, so fewer arrows cross.
        let mut row: Vec<usize> = (0..these.len()).filter(|&n| step[n] == s).collect();
        let from = |n: usize| {
            let mids: Vec<f32> =
                (0..these.len()).filter(|&a| ahead[a].contains(&n)).map(|a| at[a][j] + size(a)[j] / 2.0).collect();
            if mids.is_empty() { 0.0 } else { mids.iter().sum::<f32>() / mids.len() as f32 }
        };
        let order: Vec<f32> = (0..these.len()).map(|n| if step[n] == s { from(n) } else { 0.0 }).collect();
        row.sort_by(|&a, &b| order[a].total_cmp(&order[b]));
        let gap = |n: usize| if j == 1 { over(n).max(2.0 * GAP) } else { 2.0 * GAP };
        let long = row.iter().enumerate().map(|(k, &n)| size(n)[j] + if k == 0 { 0.0 } else { gap(n) }).sum::<f32>();
        let deep = row.iter().map(|&n| size(n)[i]).fold(0.0, f32::max);
        if s > 0 {
            let words = links
                .iter()
                .filter(|([a, b], _)| step[*a].min(step[*b]) < s && step[*a].max(step[*b]) >= s)
                .map(|(_, w)| w.ceil());
            let least = if i == 1 { row.iter().map(|&n| over(n)).fold(ARROW_GAP, f32::max) } else { ARROW_GAP };
            along += words.filter(|w| *w > 0.0).map(|w| w + SEEN).fold(least, f32::max);
        }
        let mut across = -long / 2.0;
        for (k, &n) in row.iter().enumerate() {
            if k > 0 {
                across += gap(n);
            }
            at[n][i] = along + ((deep - size(n)[i]) / 2.0).round();
            at[n][j] = across.round();
            across += size(n)[j];
        }
        along += deep;
    }
    // One that goes past a step, forward or back, has a clear way there.
    let rect = |at: &[[f32; 2]], n: usize| [at[n][0], at[n][1], size(n)[0], size(n)[1]];
    let past = links.iter().filter(|([a, b], _)| step[*a].abs_diff(step[*b]) > 1);
    // What makes way for one can come to be in the way of another.
    for &([a, b], _) in past.clone().chain(past.clone()).chain(past) {
        for s in step[a].min(step[b]) + 1..step[a].max(step[b]) {
            let line: Vec<[f32; 2]> =
                Wire::between(holds[these[a]].at(at[a]), holds[these[b]].at(at[b])).points().collect();
            let row: Vec<usize> = (0..these.len()).filter(|&n| step[n] == s).collect();
            let near = |[x, y, w, h]: [f32; 4]| [x - GAP / 2.0, y - GAP / 2.0, w + GAP, h + GAP];
            if !row.iter().any(|&n| wire::crosses(&line, near(rect(&at, n)))) {
                continue;
            }
            let first = row.iter().map(|&n| at[n][j]).fold(f32::INFINITY, f32::min);
            let past = line.iter().map(|p| p[j]).fold(f32::NEG_INFINITY, f32::max) + GAP;
            for n in row {
                at[n][j] += (past - first).max(0.0).round();
            }
        }
    }
    let all = bounds((0..these.len()).map(|n| {
        let [x, y, w, h] = rect(&at, n);
        [x, y - over(n), w, h + over(n)]
    }))
    .unwrap_or_default();
    (at.into_iter().map(|[x, y]| [x - all[0], y - all[1]]).collect(), [all[2], all[3]])
}

#[cfg(test)]
mod tests {
    use proptest::collection::vec;
    use proptest::prelude::*;

    use super::super::model::overlaps;
    use super::*;

    fn laid(rects: &[[f32; 4]], links: &[([usize; 2], [f32; 2])]) -> Vec<[f32; 4]> {
        let links: Vec<Link> = links.iter().map(|&(ends, words)| Link { ends, words }).collect();
        straighten(rects, &vec![0.0; rects.len()], &links)
            .into_iter()
            .zip(rects)
            .map(|([x, y], r)| [x, y, r[2], r[3]])
            .collect()
    }

    fn middle(r: [f32; 4]) -> [f32; 2] {
        [r[0] + r[2] / 2.0, r[1] + r[3] / 2.0]
    }

    #[test]
    fn a_flow_keeps_its_order_and_its_arrows_run_level() {
        // A title, four steps in a line with a taller one among them, and one under the third.
        let rects = [
            [0.0, 0.0, 420.0, 60.0],
            [8.0, 170.0, 152.0, 96.0],
            [240.0, 160.0, 176.0, 96.0],
            [512.0, 144.0, 168.0, 144.0],
            [790.0, 175.0, 176.0, 96.0],
            [500.0, 420.0, 200.0, 60.0],
        ];
        let to =
            laid(&rects, &[([1, 2], [0.0; 2]), ([2, 3], [0.0; 2]), ([3, 4], [40.0, 20.0]), ([3, 5], [50.0, 20.0])]);
        let [title, a, b, c, d, under] = to[..] else { panic!() };
        assert_eq!([title[0], title[1], a[0]], [0.0; 3], "all from one edge");
        assert!([a, b, d].iter().all(|r| middle(*r)[1] == middle(c)[1]), "{to:?}");
        assert_eq!([b[0] - a[0] - a[2], c[0] - b[0] - b[2]], [ARROW_GAP; 2]);
        assert_eq!(d[0] - c[0] - c[2], 40.0 + SEEN, "and its words leave some of the arrow to be seen");
        assert_eq!((middle(under)[0], under[1] - c[1] - c[3]), (middle(c)[0], 20.0 + SEEN));
        assert_eq!(c[1], title[3] + GAP);
        assert_eq!(
            laid(&to, &[([1, 2], [0.0; 2]), ([2, 3], [0.0; 2]), ([3, 4], [40.0, 20.0]), ([3, 5], [50.0, 20.0])]),
            to,
            "a second time changes nothing"
        );
    }

    #[test]
    fn loose_rows_become_a_grid_and_a_stack_stays_beside_what_is_tall() {
        let wall = laid(
            &[
                [3.0, 5.0, 240.0, 44.0],
                [262.0, 0.0, 240.0, 44.0],
                [530.0, 9.0, 240.0, 44.0],
                [10.0, 70.0, 240.0, 44.0],
                [250.0, 75.0, 240.0, 44.0],
            ],
            &[],
        );
        assert_eq!(
            wall.iter().map(|r| [r[0], r[1]]).collect::<Vec<_>>(),
            [[0.0, 0.0], [256.0, 0.0], [512.0, 0.0], [0.0, 60.0], [256.0, 60.0]]
        );
        let tall = laid(
            &[
                [0.0, 0.0, 390.0, 844.0],
                [430.0, 10.0, 240.0, 44.0],
                [420.0, 90.0, 240.0, 80.0],
                [440.0, 300.0, 240.0, 44.0],
            ],
            &[],
        );
        let named = straighten(&[[0.0, 0.0, 240.0, 44.0], [0.0, 90.0, 390.0, 844.0]], &[0.0, 48.0], &[]);
        assert_eq!(named[1], [0.0, 44.0 + 48.0], "with room for the name over a design");
        assert_eq!(
            tall.iter().map(|r| [r[0], r[1]]).collect::<Vec<_>>(),
            [[0.0, 0.0], [406.0, 0.0], [406.0, 60.0], [406.0, 156.0]]
        );
    }

    #[test]
    fn steps_follow_their_arrows_and_a_way_back_goes_clear_of_what_is_between() {
        let laid = |all: &[[f32; 2]], links: &[[usize; 2]]| -> Vec<[f32; 4]> {
            let links: Vec<Link> = links.iter().map(|&ends| Link { ends, words: [0.0; 2] }).collect();
            let holds: Vec<Hold> = all.iter().map(|[w, h]| Hold::Card([0.0, 0.0, *w, *h])).collect();
            flow(&holds, &vec![0.0; all.len()], &links)
                .into_iter()
                .zip(all)
                .map(|([x, y], [w, h])| [x, y, *w, *h])
                .collect()
        };
        // One that splits and comes together again.
        let to = laid(&[[160.0, 80.0]; 4], &[[0, 1], [0, 2], [1, 3], [2, 3]]);
        assert!(to[0][0] < to[1][0] && to[1][0] == to[2][0] && to[2][0] < to[3][0], "{to:?}");
        assert_eq!([middle(to[0])[1], middle(to[3])[1]], [(middle(to[1])[1] + middle(to[2])[1]) / 2.0; 2]);
        // A long one goes down instead, where it can be read.
        let to = laid(&[[240.0, 44.0]; 6], &[[0, 1], [1, 2], [2, 3], [3, 4], [4, 5]]);
        assert!(to.windows(2).all(|w| w[1][1] == w[0][1] + 44.0 + ARROW_GAP && w[0][0] == w[1][0]), "{to:?}");
        // A loop, and a way past a step inside it, between boxes and between what's reached only in the
        // middle of its sides.
        let shape = [0.0, 0.0, 160.0, 96.0];
        for hold in [Hold::Card, Hold::Round] {
            let holds = [Hold::Card([0.0, 0.0, 240.0, 44.0]), hold(shape), Hold::Card(shape), hold(shape)];
            let links = [[0, 1], [1, 3], [1, 2], [2, 3], [3, 0]].map(|ends| Link { ends, words: [30.0, 20.0] });
            let to: Vec<Hold> =
                flow(&holds, &[0.0; 4], &links).into_iter().zip(holds).map(|(to, hold)| hold.at(to)).collect();
            for [from, past, step] in [[3, 0, 1], [3, 0, 2], [1, 3, 2]] {
                let line: Vec<_> = Wire::between(to[from], to[past]).points().collect();
                let (Hold::Card(r) | Hold::Round(r)) = to[step] else { unreachable!() };
                assert!(!wire::crosses(&line, r), "{from} to {past} past {step}: {to:?}");
            }
        }
        let to = laid(&[[160.0, 80.0]; 3], &[[0, 1], [1, 2], [2, 0]]);
        let back: Vec<_> = Wire::between(Hold::Card(to[2]), Hold::Card(to[0])).points().collect();
        assert!(!wire::crosses(&back, to[1]), "{to:?}");
    }

    proptest! {
        #[test]
        fn a_flow_puts_nothing_over_anything_else(
            rects in vec([0.0f32..1.0, 0.0f32..1.0, 40.0f32..400.0, 40.0f32..400.0], 1..12),
            links in vec(([0usize..12, 0usize..12], [0.0f32..200.0, 0.0f32..60.0]), 0..14),
        ) {
            let links: Vec<Link> = links.into_iter().filter(|([a, b], _)| a != b && *a < rects.len() && *b < rects.len()).map(|(ends, words)| Link { ends, words }).collect();
            let to: Vec<[f32; 4]> = flow(&rects.iter().map(|&r| Hold::Card(r)).collect::<Vec<_>>(), &vec![0.0; rects.len()], &links).into_iter().zip(&rects).map(|([x, y], r)| [x, y, r[2], r[3]]).collect();
            for a in 0..to.len() {
                prop_assert!(to[a][0] >= 0.0 && to[a][1] >= 0.0);
                for b in a + 1..to.len() { prop_assert!(!overlaps(to[a], to[b]), "{:?} {:?}", to[a], to[b]); }
            }
        }

        #[test]
        fn nothing_ends_up_over_anything_else_or_out_of_order(
            rects in vec([0.0f32..900.0, 0.0f32..900.0, 40.0f32..400.0, 40.0f32..400.0], 1..14),
            links in vec(([0usize..14, 0usize..14], [0.0f32..200.0, 0.0f32..60.0]), 0..8),
        ) {
            let links: Vec<_> = links.into_iter().filter(|([a, b], _)| a != b && *a < rects.len() && *b < rects.len()).collect();
            let to = laid(&rects, &links);
            for a in 0..to.len() {
                for b in a + 1..to.len() {
                    prop_assert!(!overlaps(to[a], to[b]), "{:?} {:?}", to[a], to[b]);
                    let i = axis(rects[a], rects[b]);
                    let [was, now] = [&rects, &to].map(|r| middle(r[a])[i] <= middle(r[b])[i]);
                    prop_assert!(was == now || middle(rects[a])[i] == middle(rects[b])[i], "{a} and {b} keep their order");
                }
            }
        }
    }
}
