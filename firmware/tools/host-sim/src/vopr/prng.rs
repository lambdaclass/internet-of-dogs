//! Deterministic randomness for the VOPR, in plain std Rust (no external
//! crates).
//!
//! [`Rng`] is `xoshiro256**` seeded from a `u64` through `SplitMix64`. Every
//! stream of decisions derives its own generator from `(seed, stream,
//! index)` ([`Rng::derive`]), so one consumer drawing more numbers never
//! shifts the numbers another consumer sees.

#![forbid(unsafe_code)]

use std::ops::RangeInclusive;

/// One `SplitMix64` step: advances `state` and returns the next output.
#[must_use]
pub fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A stateless 64-bit mix of `value` (one `SplitMix64` output).
#[must_use]
pub fn mix64(value: u64) -> u64 {
    let mut state = value;
    splitmix64(&mut state)
}

/// `xoshiro256**` pseudo-random generator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng {
    s0: u64,
    s1: u64,
    s2: u64,
    s3: u64,
}

impl Rng {
    /// A generator whose state is four `SplitMix64` outputs of `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        let mut state = seed;
        let mut rng = Self {
            s0: splitmix64(&mut state),
            s1: splitmix64(&mut state),
            s2: splitmix64(&mut state),
            s3: splitmix64(&mut state),
        };
        if rng.s0 | rng.s1 | rng.s2 | rng.s3 == 0 {
            // The all-zero state is a fixed point of xoshiro.
            rng.s0 = 1;
        }
        rng
    }

    /// An independent generator for decision `index` of `stream` under
    /// `seed`.
    #[must_use]
    pub fn derive(seed: u64, stream: u64, index: u64) -> Self {
        Self::new(mix64(seed ^ mix64(stream ^ mix64(index))))
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        let result = self.s1.wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s1 << 17;
        self.s2 ^= self.s0;
        self.s3 ^= self.s1;
        self.s1 ^= self.s2;
        self.s0 ^= self.s3;
        self.s2 ^= t;
        self.s3 = self.s3.rotate_left(45);
        result
    }

    /// Uniform in `0..bound` (`bound > 0`), without modulo bias (Lemire).
    fn below(&mut self, bound: u64) -> u64 {
        if bound == 0 {
            return 0;
        }
        let threshold = bound.wrapping_neg() % bound;
        loop {
            let product = u128::from(self.next_u64()) * u128::from(bound);
            let low = u64::try_from(product & u128::from(u64::MAX)).unwrap_or(u64::MAX);
            if low >= threshold {
                return u64::try_from(product >> 64).unwrap_or(0);
            }
        }
    }

    /// Uniform in `range` (inclusive). An empty range yields its start.
    pub fn gen_range_u64(&mut self, range: RangeInclusive<u64>) -> u64 {
        let (low, high) = (*range.start(), *range.end());
        if high <= low {
            return low;
        }
        match (high - low).checked_add(1) {
            Some(span) => low + self.below(span),
            None => self.next_u64(),
        }
    }

    /// Uniform in `range` (inclusive). An empty range yields its start.
    pub fn gen_range_u32(&mut self, range: RangeInclusive<u32>) -> u32 {
        let value = self.gen_range_u64(u64::from(*range.start())..=u64::from(*range.end()));
        u32::try_from(value).unwrap_or(*range.start())
    }

    /// Uniform in `range` (inclusive). An empty range yields its start.
    pub fn gen_range_usize(&mut self, range: RangeInclusive<usize>) -> usize {
        let (low, high) = (*range.start(), *range.end());
        let value = self.gen_range_u64(
            u64::try_from(low).unwrap_or(u64::MAX)..=u64::try_from(high).unwrap_or(u64::MAX),
        );
        usize::try_from(value).unwrap_or(low)
    }

    /// Uniform in `range` (inclusive). An empty range yields its start.
    pub fn gen_range_i32(&mut self, range: RangeInclusive<i32>) -> i32 {
        let (low, high) = (*range.start(), *range.end());
        if high <= low {
            return low;
        }
        let span = u64::try_from(i64::from(high) - i64::from(low)).unwrap_or(0);
        let offset = i64::try_from(self.gen_range_u64(0..=span)).unwrap_or(0);
        i32::try_from(i64::from(low) + offset).unwrap_or(low)
    }

    /// `true` with probability `pct` percent (`pct >= 100`: always).
    pub fn gen_bool_pct(&mut self, pct: u8) -> bool {
        self.gen_range_u32(0..=99) < u32::from(pct)
    }

    /// A uniformly chosen element, `None` for an empty slice.
    pub fn choose<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            return None;
        }
        items.get(self.gen_range_usize(0..=items.len() - 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_is_deterministic_and_in_range() {
        let mut a = Rng::new(0x5eed);
        let mut b = Rng::new(0x5eed);
        let draws: Vec<u64> = (0..64).map(|_| a.next_u64()).collect();
        assert_eq!(draws, (0..64).map(|_| b.next_u64()).collect::<Vec<_>>());
        assert_ne!(Rng::new(1).next_u64(), Rng::new(2).next_u64());
        assert_ne!(
            Rng::derive(7, 1, 0).next_u64(),
            Rng::derive(7, 1, 1).next_u64()
        );
        let mut rng = Rng::new(42);
        let mut seen = [false; 7];
        for _ in 0..2000 {
            let value = rng.gen_range_u32(3..=9);
            assert!((3..=9).contains(&value));
            seen[usize::try_from(value - 3).unwrap()] = true;
            let signed = rng.gen_range_i32(-5..=5);
            assert!((-5..=5).contains(&signed));
        }
        assert!(seen.iter().all(|&hit| hit), "{seen:?}");
        assert_eq!(rng.gen_range_u32(5..=5), 5);
        assert!(!rng.gen_bool_pct(0));
        assert!(rng.gen_bool_pct(100));
        assert_eq!(rng.choose::<u8>(&[]), None);
        assert_eq!(rng.choose(&[4]), Some(&4));
        let full = rng.gen_range_u64(0..=u64::MAX);
        let _ = full;
    }

    #[test]
    fn splitmix_reference_values() {
        // First outputs of SplitMix64 seeded with 0 (reference implementation).
        let mut state = 0;
        assert_eq!(splitmix64(&mut state), 0xe220_a839_7b1d_cdaf);
        assert_eq!(splitmix64(&mut state), 0x6e78_9e6a_a1b9_65f4);
    }
}
