//// NIST P-256 (secp256r1) primitives for Web Push, backed by OTP's built-in
//// `crypto` application through `pet_tracker_crypto_ffi` (no third-party
//// NIFs).
////
//// Public keys are 65-byte uncompressed points (`0x04 || X || Y`), private
//// keys 32-byte big-endian scalars, and signatures the 64-byte `R || S` form
//// that JWS ES256 uses (RFC 7515, section 3.4).

/// Byte length of an uncompressed public point.
pub const public_key_size = 65

/// Byte length of a private scalar.
pub const private_key_size = 32

/// Byte length of an ES256 signature (`R || S`).
pub const signature_size = 64

/// A fresh random key pair: `#(public_key, private_key)`.
@external(erlang, "pet_tracker_crypto_ffi", "generate_p256_keypair")
pub fn generate_keypair() -> #(BitArray, BitArray)

/// The public point of a private scalar. Fails unless `private_key` is 32
/// bytes encoding a scalar between 1 and the curve order minus 1.
@external(erlang, "pet_tracker_crypto_ffi", "p256_public_from_private")
pub fn public_from_private(private_key: BitArray) -> Result(BitArray, Nil)

/// Whether `public_key` is a 65-byte uncompressed point on the curve.
@external(erlang, "pet_tracker_crypto_ffi", "p256_public_key_valid")
pub fn is_valid_public_key(public_key: BitArray) -> Bool

/// ECDSA P-256 with SHA-256 over `message`, as the 64-byte `R || S`.
@external(erlang, "pet_tracker_crypto_ffi", "ecdsa_sign_p256_raw")
pub fn sign(message: BitArray, private_key: BitArray) -> Result(BitArray, Nil)

/// Verify a 64-byte `R || S` signature. Malformed input is `False`.
@external(erlang, "pet_tracker_crypto_ffi", "ecdsa_verify_p256_raw")
pub fn verify(
  message: BitArray,
  signature: BitArray,
  public_key: BitArray,
) -> Bool

/// ECDH: the 32-byte shared secret (the X coordinate of
/// `private_key * peer_public_key`). Fails for points off the curve.
@external(erlang, "pet_tracker_crypto_ffi", "ecdh_p256")
pub fn shared_secret(
  peer_public_key: BitArray,
  private_key: BitArray,
) -> Result(BitArray, Nil)
