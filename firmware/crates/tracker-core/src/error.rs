//! Top-level firmware error taxonomy.

use core::fmt;

use crate::telemetry::FixError;

/// Error categories surfaced by the firmware core.
///
/// Driver crates keep their own detailed error types; the board maps them into
/// these categories so scheduling and reporting logic stays hardware-agnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirmwareError {
    /// A GNSS fix failed validation.
    InvalidFix(FixError),
    /// No GNSS fix within the allotted time.
    FixTimeout,
    /// The power-management IC did not respond or reported a fault.
    Power,
    /// The cellular/GNSS modem did not respond or reported a fault.
    Modem,
    /// Persistent storage failed.
    Storage,
    /// The telemetry upload was rejected or did not complete.
    Uplink,
}

impl From<FixError> for FirmwareError {
    fn from(error: FixError) -> Self {
        Self::InvalidFix(error)
    }
}

impl fmt::Display for FirmwareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFix(_) => f.write_str("invalid GNSS fix"),
            Self::FixTimeout => f.write_str("timed out waiting for a GNSS fix"),
            Self::Power => f.write_str("power management failure"),
            Self::Modem => f.write_str("modem failure"),
            Self::Storage => f.write_str("storage failure"),
            Self::Uplink => f.write_str("telemetry upload failure"),
        }
    }
}

impl core::error::Error for FirmwareError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::InvalidFix(error) => Some(error),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use core::error::Error as _;

    use super::*;

    #[test]
    fn fix_errors_convert_and_chain() {
        let error = FirmwareError::from(FixError::LatitudeOutOfRange);
        assert_eq!(
            error,
            FirmwareError::InvalidFix(FixError::LatitudeOutOfRange)
        );
        assert!(error.source().is_some());
        assert!(FirmwareError::Modem.source().is_none());
    }
}
