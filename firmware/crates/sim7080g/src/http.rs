//! Limits and codes of the SIM7080G built-in HTTP(S) client (`AT+SH*`).

use crate::error::ModemError;

/// Largest request body the modem accepts: the ceiling of
/// `AT+SHCONF="BODYLEN",<len>` and of `AT+SHBOD`.
pub const MAX_HTTP_BODY_BYTES: usize = 1024;

/// Body budget for one telemetry batch.
///
/// Batches are assembled up to this size, leaving 64 bytes below
/// [`MAX_HTTP_BODY_BYTES`] for the framing added around the encoded fixes
/// (JSON array/object delimiters, separators, a trailing envelope), so a
/// maximal batch can never trip the modem limit.
pub const SAFE_BATCH_BODY_BYTES: usize = 960;

const _: () = assert!(SAFE_BATCH_BODY_BYTES < MAX_HTTP_BODY_BYTES);

/// Request method codes of `AT+SHREQ=<url>,<type>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum HttpMethod {
    /// `GET`
    Get = 1,
    /// `PUT`
    Put = 2,
    /// `POST`, used for telemetry uploads.
    Post = 3,
}

impl HttpMethod {
    /// The numeric `<type>` argument of `AT+SHREQ`.
    #[must_use]
    pub const fn shreq_code(self) -> u8 {
        self as u8
    }
}

/// Checks that a telemetry batch body fits [`SAFE_BATCH_BODY_BYTES`].
///
/// # Errors
///
/// [`ModemError::BodyTooLarge`] if `len` exceeds the batch budget.
pub const fn check_batch_body_len(len: usize) -> Result<(), ModemError> {
    if len > SAFE_BATCH_BODY_BYTES {
        Err(ModemError::BodyTooLarge {
            len,
            max: SAFE_BATCH_BODY_BYTES,
        })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shreq_codes_match_the_at_manual() {
        assert_eq!(HttpMethod::Get.shreq_code(), 1);
        assert_eq!(HttpMethod::Put.shreq_code(), 2);
        assert_eq!(HttpMethod::Post.shreq_code(), 3);
    }

    #[test]
    fn batch_budget_is_enforced_at_the_boundary() {
        assert_eq!(check_batch_body_len(0), Ok(()));
        assert_eq!(check_batch_body_len(SAFE_BATCH_BODY_BYTES), Ok(()));
        assert_eq!(
            check_batch_body_len(SAFE_BATCH_BODY_BYTES + 1),
            Err(ModemError::BodyTooLarge {
                len: SAFE_BATCH_BODY_BYTES + 1,
                max: SAFE_BATCH_BODY_BYTES,
            })
        );
        assert!(check_batch_body_len(MAX_HTTP_BODY_BYTES).is_err());
    }
}
