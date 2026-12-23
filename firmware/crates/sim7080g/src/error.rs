//! Modem error type.

use core::fmt;

use crate::at::CMD_BUF_LEN;
use crate::gnss::FixRejection;

/// Failures reported by the SIM7080G layer.
///
/// `Copy` and allocation-free so it can travel inside
/// [`crate::TransitionError`] and be stored in RTC diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModemError {
    /// An HTTP body (or a JSON document) exceeds the allowed size.
    BodyTooLarge {
        /// Body length in bytes.
        len: usize,
        /// Largest allowed length in bytes.
        max: usize,
    },
    /// A caller-provided output buffer is too small.
    BufferTooSmall,
    /// A caller-provided string would break the AT command it is embedded
    /// in (quotes, CR/LF, non-printable bytes) or is too long. Names the
    /// offending argument; nothing was sent to the modem.
    InvalidArgument(&'static str),
    /// A formatted AT command does not fit [`CMD_BUF_LEN`]; nothing was sent
    /// to the modem. The limits on the arguments are checked against that
    /// size at compile time, so this is a driver bug.
    CommandTooLong,
    /// The modem did not answer within the deadline.
    Timeout,
    /// The UART transport failed (or reported end of stream).
    Transport,
    /// A power or antenna control line (PWRKEY GPIO, AXP2101 rail) failed.
    Control,
    /// A response line exceeded [`crate::at::LINE_BUF_LEN`]; it was drained
    /// up to its newline and discarded.
    LineTooLong,
    /// The modem answered something that does not fit the command.
    UnexpectedResponse,
    /// The modem answered `ERROR`.
    CommandFailed,
    /// The modem answered `+CME ERROR: <code>` (equipment error).
    CmeError(u16),
    /// The modem answered `+CMS ERROR: <code>` (message service error).
    CmsError(u16),
    /// No answer to `AT` after the power-on sequence or every recovery level.
    Unresponsive,
    /// The modem reported `NORMAL POWER DOWN` or an under-voltage power down
    /// while it was expected to be running.
    PoweredDown,
    /// The SIM card is missing, locked or not ready (`AT+CPIN?`).
    SimNotReady,
    /// The network rejected the registration (`+CEREG` stat 3).
    RegistrationDenied,
    /// No home or roaming registration within the attach timeout.
    RegistrationTimeout,
    /// The PDP context did not come up (`AT+CNACT=0,1`).
    PdpActivationFailed,
    /// The PDP context dropped (`+APP PDP: 0,DEACTIVE`) during the session.
    PdpDeactivated,
    /// No GNSS fix met the quality criteria before the deadline.
    NoFix {
        /// Why the most recent sample was rejected, if any was received.
        last_rejection: Option<FixRejection>,
    },
}

impl fmt::Display for ModemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BodyTooLarge { len, max } => {
                write!(f, "body of {len} bytes exceeds the {max}-byte limit")
            }
            Self::BufferTooSmall => f.write_str("output buffer too small"),
            Self::InvalidArgument(name) => {
                write!(f, "argument `{name}` is not safe to embed in an AT command")
            }
            Self::CommandTooLong => {
                write!(f, "AT command longer than the {CMD_BUF_LEN}-byte buffer")
            }
            Self::Timeout => f.write_str("modem response timed out"),
            Self::Transport => f.write_str("modem UART transport failure"),
            Self::Control => f.write_str("modem power/antenna control failure"),
            Self::LineTooLong => f.write_str("modem response line too long"),
            Self::UnexpectedResponse => f.write_str("unexpected modem response"),
            Self::CommandFailed => f.write_str("modem answered ERROR"),
            Self::CmeError(code) => write!(f, "modem answered +CME ERROR: {code}"),
            Self::CmsError(code) => write!(f, "modem answered +CMS ERROR: {code}"),
            Self::Unresponsive => f.write_str("modem does not answer AT"),
            Self::PoweredDown => f.write_str("modem powered down unexpectedly"),
            Self::SimNotReady => f.write_str("SIM card not ready"),
            Self::RegistrationDenied => f.write_str("network registration denied"),
            Self::RegistrationTimeout => f.write_str("network registration timed out"),
            Self::PdpActivationFailed => f.write_str("PDP context activation failed"),
            Self::PdpDeactivated => f.write_str("PDP context deactivated by the network"),
            Self::NoFix { last_rejection } => match last_rejection {
                Some(reason) => write!(f, "no acceptable GNSS fix (last sample: {reason})"),
                None => f.write_str("no acceptable GNSS fix"),
            },
        }
    }
}

impl core::error::Error for ModemError {}
