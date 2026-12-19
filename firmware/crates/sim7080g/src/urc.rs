//! Unsolicited result codes (URCs) and the state they leave behind.
//!
//! The SIM7080G interleaves URCs with command responses at any time. The AT
//! engine ([`crate::at`]) classifies every line it reads; recognised URCs are
//! folded into a [`UrcState`] instead of being mistaken for (or corrupting)
//! the response of the command in flight. Drivers then read the state: for
//! example, an unexpected `+APP PDP: 0,DEACTIVE` sets
//! [`UrcState::pdp_deactivated`], which the HTTP client checks before and
//! after every request.

use crate::parse;

/// EPS network registration status (`<stat>` of `+CEREG`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RegistrationStatus {
    /// `0`: not registered, not searching.
    NotSearching,
    /// `1`: registered on the home network.
    Home,
    /// `2`: not registered, searching.
    Searching,
    /// `3`: registration denied.
    Denied,
    /// `4`: unknown (e.g. out of coverage).
    Unknown,
    /// `5`: registered, roaming.
    Roaming,
    /// Any other code (SMS-only and emergency variants).
    Other(u8),
}

impl RegistrationStatus {
    /// Decodes a `<stat>` code.
    #[must_use]
    pub const fn from_code(code: u8) -> Self {
        match code {
            0 => Self::NotSearching,
            1 => Self::Home,
            2 => Self::Searching,
            3 => Self::Denied,
            4 => Self::Unknown,
            5 => Self::Roaming,
            other => Self::Other(other),
        }
    }

    /// Registered on the home network or roaming: data can flow.
    #[must_use]
    pub const fn is_registered(self) -> bool {
        matches!(self, Self::Home | Self::Roaming)
    }
}

/// The result of an HTTP request: `+SHREQ: "<method>",<status>,<data_len>`,
/// or `+HTTPTOFS: <status>,<data_len>` for a download to the modem's file
/// system.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HttpResult {
    /// HTTP status code. `+HTTPTOFS` also reports the modem's own failures
    /// as `6xx` (`601` network error, `603` DNS error, ...) or `65535`.
    pub status: u16,
    /// Response body length held by the modem (or written to its file
    /// system), in bytes.
    pub data_len: u32,
}

/// A recognised unsolicited result code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Urc {
    /// `RDY`: the modem finished booting.
    Ready,
    /// `NORMAL POWER DOWN`: the modem is shutting down (`AT+CPOWD=1` or a
    /// PWRKEY power-off).
    NormalPowerDown,
    /// `UNDER-VOLTAGE POWER DOWN`: supply collapsed, the modem switched off.
    UnderVoltagePowerDown,
    /// `UNDER-VOLTAGE WARNNING` (sic): supply close to the cut-off.
    UnderVoltageWarning,
    /// `OVER-VOLTAGE POWER DOWN`.
    OverVoltagePowerDown,
    /// `+CPIN: READY` reported spontaneously after boot.
    SimReady,
    /// `SMS Ready`.
    SmsReady,
    /// `+CFUN: <fun>`.
    Functionality(u8),
    /// `+APP PDP: <ctx>,ACTIVE`.
    PdpActive {
        /// PDP context index.
        context: u8,
    },
    /// `+APP PDP: <ctx>,DEACTIVE`.
    PdpDeactive {
        /// PDP context index.
        context: u8,
    },
    /// `+CEREG: <stat>[,...]`.
    Registration(RegistrationStatus),
    /// `+SHREQ: "<method>",<status>,<data_len>`.
    HttpResponse(HttpResult),
    /// `+HTTPTOFS: <status>,<data_len>`: an `AT+HTTPTOFS` download to the
    /// modem's file system ended.
    FileDownload(HttpResult),
}

impl Urc {
    /// Recognises a URC line (already stripped of `\r\n`). Returns `None`
    /// for anything else, including command responses.
    #[must_use]
    pub fn parse(line: &str) -> Option<Self> {
        let line = line.trim();
        match line {
            "RDY" => return Some(Self::Ready),
            "NORMAL POWER DOWN" => return Some(Self::NormalPowerDown),
            "UNDER-VOLTAGE POWER DOWN" => return Some(Self::UnderVoltagePowerDown),
            "UNDER-VOLTAGE WARNNING" | "UNDER-VOLTAGE WARNING" => {
                return Some(Self::UnderVoltageWarning);
            }
            "OVER-VOLTAGE POWER DOWN" => return Some(Self::OverVoltagePowerDown),
            "+CPIN: READY" => return Some(Self::SimReady),
            "SMS Ready" => return Some(Self::SmsReady),
            _ => {}
        }
        if let Some(rest) = line.strip_prefix("+APP PDP:") {
            let mut fields = rest.split(',').map(str::trim);
            let context = parse::u8_dec(fields.next()?)?;
            return match (fields.next()?, fields.next()) {
                ("ACTIVE", None) => Some(Self::PdpActive { context }),
                ("DEACTIVE", None) => Some(Self::PdpDeactive { context }),
                _ => None,
            };
        }
        if let Some(rest) = line.strip_prefix("+CEREG:") {
            return parse_cereg_urc(rest).map(Self::Registration);
        }
        if let Some(rest) = line.strip_prefix("+SHREQ:") {
            return parse_shreq(rest).map(Self::HttpResponse);
        }
        if let Some(rest) = line.strip_prefix("+HTTPTOFS:") {
            return parse_httptofs(rest).map(Self::FileDownload);
        }
        if let Some(rest) = line.strip_prefix("+CFUN:") {
            return parse::u8_dec(rest.trim()).map(Self::Functionality);
        }
        None
    }
}

/// `+CEREG:` in its URC form (`<stat>[,<tac>,...]`) or its query form
/// (`<n>,<stat>[,...]`), told apart by whether the second field is a plain
/// number.
fn parse_cereg_urc(rest: &str) -> Option<RegistrationStatus> {
    let mut fields = rest.split(',').map(str::trim);
    let first = parse::u8_dec(fields.next()?)?;
    let stat = match fields.next() {
        Some(second) => parse::u8_dec(second).unwrap_or(first),
        None => first,
    };
    Some(RegistrationStatus::from_code(stat))
}

/// `<n>,<stat>[,...]`: the answer to `AT+CEREG?`.
pub(crate) fn parse_cereg_query(rest: &str) -> Option<RegistrationStatus> {
    let mut fields = rest.split(',').map(str::trim);
    let _n = parse::u8_dec(fields.next()?)?;
    let stat = parse::u8_dec(fields.next()?)?;
    Some(RegistrationStatus::from_code(stat))
}

/// `"<method>",<status>,<data_len>`.
fn parse_shreq(rest: &str) -> Option<HttpResult> {
    let mut fields = rest.split(',').map(str::trim);
    let method = fields.next()?;
    if !(method.starts_with('"') && method.ends_with('"') && method.len() >= 2) {
        return None;
    }
    let status = parse::u16_dec(fields.next()?)?;
    let data_len = parse::u32_dec(fields.next()?)?;
    if fields.next().is_some() {
        return None;
    }
    Some(HttpResult { status, data_len })
}

/// `<status>,<data_len>`. The `AT+HTTPTOFS?` answer
/// (`<status>,<url>,<file_path>`) and the `AT+HTTPTOFS=?` ranges do not
/// match.
fn parse_httptofs(rest: &str) -> Option<HttpResult> {
    let (status, data_len) = rest.split_once(',')?;
    Some(HttpResult {
        status: parse::u16_dec(status.trim())?,
        data_len: parse::u32_dec(data_len.trim())?,
    })
}

/// What the URCs seen so far say about the modem.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct UrcState {
    /// `RDY` was seen.
    pub ready: bool,
    /// `NORMAL POWER DOWN` or an under/over-voltage power down was seen.
    pub powered_down: bool,
    /// An under-voltage warning was seen.
    pub undervoltage_warning: bool,
    /// Last reported state of PDP context 0 (`Some(true)`: active).
    pub pdp_active: Option<bool>,
    /// Sticky: PDP context 0 was deactivated since the flag was cleared.
    pub pdp_deactivated: bool,
    /// Last reported network registration status.
    pub registration: Option<RegistrationStatus>,
    /// Last `+SHREQ` result, cleared before each HTTP request.
    pub http_response: Option<HttpResult>,
    /// Last `+HTTPTOFS` result, cleared before each file download.
    pub file_download: Option<HttpResult>,
    /// The most recent URC of any kind.
    pub last: Option<Urc>,
    /// URCs recorded since the state was created (saturating).
    pub count: u32,
}

impl UrcState {
    /// Folds one URC into the state.
    pub fn record(&mut self, urc: Urc) {
        self.count = self.count.saturating_add(1);
        self.last = Some(urc);
        match urc {
            Urc::Ready => self.ready = true,
            Urc::NormalPowerDown | Urc::UnderVoltagePowerDown | Urc::OverVoltagePowerDown => {
                self.powered_down = true;
                self.pdp_active = Some(false);
            }
            Urc::UnderVoltageWarning => self.undervoltage_warning = true,
            Urc::PdpActive { context: 0 } => self.pdp_active = Some(true),
            Urc::PdpDeactive { context: 0 } => {
                self.pdp_active = Some(false);
                self.pdp_deactivated = true;
            }
            Urc::Registration(status) => self.registration = Some(status),
            Urc::HttpResponse(result) => self.http_response = Some(result),
            Urc::FileDownload(result) => self.file_download = Some(result),
            Urc::SimReady
            | Urc::SmsReady
            | Urc::Functionality(_)
            | Urc::PdpActive { .. }
            | Urc::PdpDeactive { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn recognises_every_urc() {
        let cases = [
            ("RDY", Urc::Ready),
            ("NORMAL POWER DOWN", Urc::NormalPowerDown),
            ("UNDER-VOLTAGE POWER DOWN", Urc::UnderVoltagePowerDown),
            ("UNDER-VOLTAGE WARNNING", Urc::UnderVoltageWarning),
            ("OVER-VOLTAGE POWER DOWN", Urc::OverVoltagePowerDown),
            ("+CPIN: READY", Urc::SimReady),
            ("SMS Ready", Urc::SmsReady),
            ("+CFUN: 1", Urc::Functionality(1)),
            ("+APP PDP: 0,ACTIVE", Urc::PdpActive { context: 0 }),
            ("+APP PDP: 0,DEACTIVE", Urc::PdpDeactive { context: 0 }),
            ("+APP PDP: 1,ACTIVE", Urc::PdpActive { context: 1 }),
            ("+CEREG: 5", Urc::Registration(RegistrationStatus::Roaming)),
            (
                "+CEREG: 1,\"1A2B\",\"01A2B3C4\",9",
                Urc::Registration(RegistrationStatus::Home),
            ),
            ("+CEREG: 2,3", Urc::Registration(RegistrationStatus::Denied)),
            (
                "+SHREQ: \"POST\",201,15",
                Urc::HttpResponse(HttpResult {
                    status: 201,
                    data_len: 15,
                }),
            ),
            (
                "+HTTPTOFS: 200,34335",
                Urc::FileDownload(HttpResult {
                    status: 200,
                    data_len: 34_335,
                }),
            ),
            (
                "+HTTPTOFS: 603,0",
                Urc::FileDownload(HttpResult {
                    status: 603,
                    data_len: 0,
                }),
            ),
        ];
        for (line, urc) in cases {
            assert_eq!(Urc::parse(line), Some(urc), "{line}");
            assert_eq!(Urc::parse(&format!("  {line} ")), Some(urc), "{line}");
        }
    }

    #[test]
    fn rejects_responses_and_malformed_urcs() {
        for line in [
            "OK",
            "ERROR",
            "+CSQ: 20,99",
            "+APP PDP: x,ACTIVE",
            "+APP PDP: 0,ACTIVE,extra",
            "+APP PDP: 0,SLEEPING",
            "+SHREQ: POST,200,1",
            "+SHREQ: \"POST\",200",
            "+SHREQ: \"POST\",99999,1",
            "+HTTPTOFS: 0,\"http://example.test/x.bin\",\"/customer/x.bin\"",
            "+HTTPTOFS: (1-255),(1-127)",
            "+HTTPTOFS: 200",
            "+HTTPTOFS: 200,1,2",
            "+CEREG:",
            "+CEREG: banana",
            "RDYX",
            "",
        ] {
            assert_eq!(Urc::parse(line), None, "{line}");
        }
    }

    #[test]
    fn state_tracks_pdp_drops_and_power_downs() {
        let mut state = UrcState::default();
        state.record(Urc::PdpActive { context: 0 });
        assert_eq!(state.pdp_active, Some(true));
        assert!(!state.pdp_deactivated);
        state.record(Urc::PdpDeactive { context: 1 });
        assert!(!state.pdp_deactivated, "other contexts do not matter");
        state.record(Urc::PdpDeactive { context: 0 });
        assert!(state.pdp_deactivated);
        assert_eq!(state.pdp_active, Some(false));
        state.record(Urc::NormalPowerDown);
        assert!(state.powered_down);
        assert_eq!(state.count, 4);
        assert_eq!(state.last, Some(Urc::NormalPowerDown));
    }

    #[test]
    fn registration_status_codes() {
        assert!(RegistrationStatus::from_code(1).is_registered());
        assert!(RegistrationStatus::from_code(5).is_registered());
        for code in [0, 2, 3, 4, 6, 255] {
            assert!(!RegistrationStatus::from_code(code).is_registered());
        }
        assert_eq!(parse_cereg_query(" 0,5"), Some(RegistrationStatus::Roaming));
        assert_eq!(parse_cereg_query(" 0"), None);
    }

    proptest! {
        #[test]
        fn parse_never_panics(line in ".{0,80}") {
            let _ = Urc::parse(&line);
        }

        #[test]
        fn shreq_round_trips(status in 100_u16..=599, len in any::<u32>()) {
            let line = format!("+SHREQ: \"POST\",{status},{len}");
            prop_assert_eq!(
                Urc::parse(&line),
                Some(Urc::HttpResponse(HttpResult { status, data_len: len }))
            );
        }
    }
}
