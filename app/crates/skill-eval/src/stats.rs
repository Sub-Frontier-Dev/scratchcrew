//! The pass rate of a scenario with its 95% Wilson score interval. The interval stays inside 0 and
//! 1 and holds for few attempts, where the normal interval does not.

/// The z value of a two-sided 95% interval.
const Z95: f64 = 1.959964;

/// The low and the high end of the 95% Wilson interval of `passes` in `attempts`. None for no attempt.
pub(crate) fn wilson(passes: u32, attempts: u32) -> Option<(f64, f64)> {
    if attempts == 0 {
        return None;
    }
    let (n, z2) = (f64::from(attempts), Z95 * Z95);
    let p = f64::from(passes) / n;
    let center = (p + z2 / (2.0 * n)) / (1.0 + z2 / n);
    let half = Z95 * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt() / (1.0 + z2 / n);
    Some(((center - half).max(0.0), (center + half).min(1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wilson_interval_matches_the_published_values() {
        // The values of Newcombe (1998), table I, method 3, and of the formula by hand.
        let close = |(lo, hi): (f64, f64), (want_lo, want_hi): (f64, f64)| (lo - want_lo).abs() < 5e-4 && (hi - want_hi).abs() < 5e-4;
        assert!(close(wilson(81, 263).unwrap(), (0.2553, 0.3662)), "{:?}", wilson(81, 263));
        assert!(close(wilson(15, 148).unwrap(), (0.0624, 0.1605)), "{:?}", wilson(15, 148));
        assert!(close(wilson(0, 20).unwrap(), (0.0, 0.1611)), "{:?}", wilson(0, 20));
        assert!(close(wilson(1, 29).unwrap(), (0.0061, 0.1718)), "{:?}", wilson(1, 29));
        assert!(close(wilson(3, 3).unwrap(), (0.4385, 1.0)), "all of three: {:?}", wilson(3, 3));
        assert_eq!(wilson(0, 0), None);
    }
}
