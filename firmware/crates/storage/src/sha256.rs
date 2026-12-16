//! SHA-256 (FIPS 180-4), `no_std`, allocation-free and free of `unsafe`.
//!
//! Identifies the CA certificate stored in the `config` partition: the hash
//! is recorded next to the certificate ([`crate::CaCertMeta`]) and verified
//! on every load, and the hash of the certificate last written into the
//! modem ([`crate::CaSyncState`]) tells whether the modem needs a new copy.
//! It is an integrity check against torn writes and bit rot, not a security
//! boundary.
//!
//! ```
//! use storage::sha256::{Sha256, sha256};
//!
//! let mut hasher = Sha256::new();
//! hasher.update(b"ab");
//! hasher.update(b"c");
//! assert_eq!(hasher.finalize(), sha256(b"abc"));
//! ```

/// Digest length in bytes.
pub const DIGEST_LEN: usize = 32;

/// Block length in bytes.
const BLOCK_LEN: usize = 64;

/// Initial hash value (FIPS 180-4, 5.3.3).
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

/// Round constants (FIPS 180-4, 4.2.2).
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

/// Streaming SHA-256 hasher.
#[derive(Clone, Debug)]
pub struct Sha256 {
    state: [u32; 8],
    block: [u8; BLOCK_LEN],
    /// Bytes buffered in `block` (always `< BLOCK_LEN` between calls).
    buffered: usize,
    /// Message length so far, bytes.
    total: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    /// A hasher over the empty message.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: H0,
            block: [0; BLOCK_LEN],
            buffered: 0,
            total: 0,
        }
    }

    /// Appends `data` to the message.
    pub fn update(&mut self, mut data: &[u8]) {
        self.total = self
            .total
            .wrapping_add(u64::try_from(data.len()).unwrap_or(u64::MAX));

        // Top up a partially filled block first.
        if self.buffered > 0 {
            let free = BLOCK_LEN - self.buffered;
            let take = free.min(data.len());
            let (head, rest) = data.split_at_checked(take).unwrap_or((data, &[]));
            if let Some(slot) = self.block.get_mut(self.buffered..self.buffered + take) {
                slot.copy_from_slice(head);
            }
            self.buffered += take;
            data = rest;
            if self.buffered < BLOCK_LEN {
                return;
            }
            compress(&mut self.state, &self.block);
            self.buffered = 0;
        }

        // Whole blocks straight from the input.
        let (blocks, tail) = data.as_chunks::<BLOCK_LEN>();
        for block in blocks {
            compress(&mut self.state, block);
        }

        // Keep the remainder for later.
        if let Some(slot) = self.block.get_mut(..tail.len()) {
            slot.copy_from_slice(tail);
        }
        self.buffered = tail.len();
    }

    /// Pads the message and returns its digest.
    #[must_use]
    pub fn finalize(mut self) -> [u8; DIGEST_LEN] {
        let bit_len = self.total.wrapping_mul(8);

        // 0x80, then zeros up to 56 mod 64, then the 64-bit length.
        let mut padding = [0_u8; BLOCK_LEN + 8];
        if let Some(first) = padding.first_mut() {
            *first = 0x80;
        }
        let pad_len = if self.buffered < BLOCK_LEN - 8 {
            BLOCK_LEN - 8 - self.buffered
        } else {
            2 * BLOCK_LEN - 8 - self.buffered
        };
        // `update` would count the padding into the length: restore it.
        let total = self.total;
        self.update(padding.get(..pad_len).unwrap_or_default());
        self.update(&bit_len.to_be_bytes());
        self.total = total;
        debug_assert_eq!(self.buffered, 0);

        let mut digest = [0_u8; DIGEST_LEN];
        for (out, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(self.state) {
            *out = word.to_be_bytes();
        }
        digest
    }
}

/// SHA-256 of `data` in one call.
#[must_use]
pub fn sha256(data: &[u8]) -> [u8; DIGEST_LEN] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize()
}

/// The compression function on one 64-byte block (FIPS 180-4, 6.2.2).
fn compress(state: &mut [u32; 8], block: &[u8; BLOCK_LEN]) {
    let mut schedule = [0_u32; 64];
    for (word, bytes) in schedule.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_be_bytes(*bytes);
    }
    for t in 16..64 {
        let at = |i: usize| schedule.get(i).copied().unwrap_or(0);
        let w2 = at(t - 2);
        let w15 = at(t - 15);
        let sigma1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
        let sigma0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
        let value = sigma1
            .wrapping_add(at(t - 7))
            .wrapping_add(sigma0)
            .wrapping_add(at(t - 16));
        if let Some(slot) = schedule.get_mut(t) {
            *slot = value;
        }
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for (k, w) in K.iter().zip(schedule) {
        let big_sigma1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let choose = (e & f) ^ (!e & g);
        let t1 = h
            .wrapping_add(big_sigma1)
            .wrapping_add(choose)
            .wrapping_add(*k)
            .wrapping_add(w);
        let big_sigma0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let t2 = big_sigma0.wrapping_add(majority);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    for (word, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *word = word.wrapping_add(add);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(digest: &[u8; DIGEST_LEN]) -> std::string::String {
        use core::fmt::Write;
        let mut text = std::string::String::new();
        for byte in digest {
            write!(text, "{byte:02x}").unwrap();
        }
        text
    }

    /// FIPS 180-4 / NIST CSRC example vectors (also `shasum -a 256`).
    const VECTORS: [(&[u8], &str); 4] = [
        (
            b"",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            b"abc",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        (
            // 448 bits: the padding needs a second block.
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
        (
            // 896 bits.
            b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu",
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
        ),
    ];

    #[test]
    fn nist_vectors() {
        for (message, expected) in VECTORS {
            assert_eq!(hex(&sha256(message)), expected, "{message:?}");
        }
    }

    #[test]
    fn one_million_a() {
        let mut hasher = Sha256::new();
        let chunk = [b'a'; 1000];
        for _ in 0..1000 {
            hasher.update(&chunk);
        }
        assert_eq!(
            hex(&hasher.finalize()),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn streaming_matches_one_shot_for_every_split() {
        let message: std::vec::Vec<u8> = (0..300_u32).map(|i| (i * 7 + 3) as u8).collect();
        for len in [0, 1, 55, 56, 63, 64, 65, 119, 120, 128, 200, 300] {
            let whole = sha256(&message[..len]);
            for split in 0..=len {
                let mut hasher = Sha256::new();
                hasher.update(&message[..split]);
                hasher.update(&message[split..len]);
                assert_eq!(hasher.finalize(), whole, "len {len} split {split}");
            }
            // Byte at a time.
            let mut hasher = Sha256::default();
            for byte in &message[..len] {
                hasher.update(core::slice::from_ref(byte));
            }
            assert_eq!(hasher.finalize(), whole, "len {len} bytewise");
        }
    }
}
