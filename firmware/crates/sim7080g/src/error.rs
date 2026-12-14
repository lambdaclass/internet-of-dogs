//! Modem error type.

use core::fmt;

/// Failures reported by the SIM7080G layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModemError {
    /// An HTTP body exceeds the allowed size.
    BodyTooLarge {
        /// Body length in bytes.
        len: usize,
        /// Largest allowed length in bytes.
        max: usize,
    },
    /// The modem did not answer within the deadline.
    Timeout,
    /// The modem answered `ERROR` or something unparseable.
    UnexpectedResponse,
    /// The UART transport failed.
    Transport,
}

impl fmt::Display for ModemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BodyTooLarge { len, max } => {
                write!(f, "HTTP body of {len} bytes exceeds the {max}-byte limit")
            }
            Self::Timeout => f.write_str("modem response timed out"),
            Self::UnexpectedResponse => f.write_str("unexpected modem response"),
            Self::Transport => f.write_str("modem UART transport failure"),
        }
    }
}

impl core::error::Error for ModemError {}
