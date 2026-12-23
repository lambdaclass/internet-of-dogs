//! SHA-256: a thin facade over the `sha2` crate, so the firmware and
//! `host-sim` depend on this module, not on a hashing crate.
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

use sha2::Digest as _;

/// Digest length in bytes.
pub const DIGEST_LEN: usize = 32;

/// Streaming SHA-256 hasher.
#[derive(Clone, Debug, Default)]
pub struct Sha256(sha2::Sha256);

impl Sha256 {
    /// A hasher over the empty message.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends `data` to the message.
    pub fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    /// Pads the message and returns its digest.
    #[must_use]
    pub fn finalize(self) -> [u8; DIGEST_LEN] {
        self.0.finalize().into()
    }
}

/// SHA-256 of `data` in one call.
#[must_use]
pub fn sha256(data: &[u8]) -> [u8; DIGEST_LEN] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize()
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
