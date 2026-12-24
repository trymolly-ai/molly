//! One cyclic order for keyboard and tab navigation. A selection can outlive a
//! shrinking result set. With no selection the first move enters from the edge.

pub fn adjacent(at: Option<usize>, len: usize, forward: bool) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let Some(i) = at.map(|i| i.min(last)) else { return Some(if forward { 0 } else { last }) };
    Some(if forward {
        if i == last { 0 } else { i + 1 }
    } else {
        i.checked_sub(1).unwrap_or(last)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn wrap_and_reverse(at in proptest::option::of(any::<usize>()), n in any::<usize>(), forward in any::<bool>()) {
            let next = adjacent(at, n, forward);
            if n == 0 {
                prop_assert_eq!(next, None);
            } else if let Some(i) = at {
                let clamped = i.min(n - 1);
                let expected = (clamped as u128 + if forward { 1 } else { n as u128 - 1 }) % n as u128;
                prop_assert_eq!(next, Some(expected as usize));
                prop_assert_eq!(adjacent(next, n, !forward), Some(clamped));
            } else {
                prop_assert_eq!(next, Some(if forward { 0 } else { n - 1 }));
            }
        }
    }
}
