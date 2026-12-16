//! Deterministic randomness and hashing for the VOPR, in plain std Rust
//! (no external crates).
//!
//! - [`Rng`]: `xoshiro256**` seeded from a `u64` through `SplitMix64`. Every
//!   stream of decisions derives its own generator from `(seed, stream,
//!   index)` ([`Rng::derive`]), so one consumer drawing more numbers never
//!   shifts the numbers another consumer sees.
//! - [`Sha256`]: FIPS 180-4 SHA-256, used for the 64-hex-digit trace hash.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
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

/// SHA-256 round constants (FIPS 180-4, section 4.2.2).
const K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

/// SHA-256 initial hash value (FIPS 180-4, section 5.3.3).
const H0: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

/// Incremental SHA-256 (FIPS 180-4).
#[derive(Clone, Debug)]
pub struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    block_len: usize,
    total_bytes: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    /// An empty hash.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: H0,
            block: [0; 64],
            block_len: 0,
            total_bytes: 0,
        }
    }

    /// Absorbs `data`.
    pub fn update(&mut self, data: &[u8]) {
        self.total_bytes = self
            .total_bytes
            .wrapping_add(u64::try_from(data.len()).unwrap_or(u64::MAX));
        for &byte in data {
            if let Some(slot) = self.block.get_mut(self.block_len) {
                *slot = byte;
            }
            self.block_len += 1;
            if self.block_len == 64 {
                compress(&mut self.state, &self.block);
                self.block_len = 0;
            }
        }
    }

    /// The 32-byte digest.
    #[must_use]
    pub fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.update_padding(&[0x80]);
        while self.block_len != 56 {
            self.update_padding(&[0]);
        }
        self.update_padding(&bit_len.to_be_bytes());
        let mut digest = [0_u8; 32];
        for (out, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(self.state) {
            *out = word.to_be_bytes();
        }
        digest
    }

    /// Absorbs padding bytes without counting them in the message length.
    fn update_padding(&mut self, data: &[u8]) {
        let total = self.total_bytes;
        self.update(data);
        self.total_bytes = total;
    }

    /// Lower-case hex of the digest of `data`.
    #[must_use]
    pub fn hex_digest(data: &[u8]) -> String {
        let mut hasher = Self::new();
        hasher.update(data);
        to_hex(&hasher.finalize())
    }
}

/// Lower-case hex of `bytes`.
#[must_use]
pub fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
    // Sliding 16-word message schedule: `w[0]` is the word of the current
    // round; the word 16 rounds ahead is appended after it is consumed.
    let mut w = [0_u32; 16];
    for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_be_bytes(*bytes);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for k in K {
        let word = w[0];
        let s0 = w[1].rotate_right(7) ^ w[1].rotate_right(18) ^ (w[1] >> 3);
        let s1 = w[14].rotate_right(17) ^ w[14].rotate_right(19) ^ (w[14] >> 10);
        let next = s1.wrapping_add(w[9]).wrapping_add(s0).wrapping_add(w[0]);
        w.rotate_left(1);
        w[15] = next;

        let big_s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let t1 = h
            .wrapping_add(big_s1)
            .wrapping_add(ch)
            .wrapping_add(k)
            .wrapping_add(word);
        let big_s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = big_s0.wrapping_add(maj);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *slot = slot.wrapping_add(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_the_nist_vectors() {
        assert_eq!(
            Sha256::hex_digest(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            Sha256::hex_digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            Sha256::hex_digest(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // One million 'a's, fed in uneven pieces.
        let mut hasher = Sha256::new();
        let chunk = [b'a'; 997];
        let mut left = 1_000_000_usize;
        while left > 0 {
            let take = left.min(chunk.len());
            hasher.update(&chunk[..take]);
            left -= take;
        }
        assert_eq!(
            to_hex(&hasher.finalize()),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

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
