//! LTE-M / NB-IoT attach and detach.
//!
//! Attach sequence ([`Modem::attach_cellular`]):
//!
//! 1. `AT+CFUN=1` (deadline at least 10 s): cellular RF on.
//!    [`Modem::start_gnss`] sends `AT+CFUN=0`, because LTE and GNSS share
//!    one RF front end. A modem already at `+CFUN: 1` (fresh from boot)
//!    just answers `OK`;
//! 2. `AT+CPIN?` until `+CPIN: READY`, up to
//!    [`CellularConfig::sim_ready_attempts`] times, 1 s apart. The SIM needs
//!    a moment after boot, and `AT+CFUN=0` powered it down: while it
//!    re-initialises, `AT+CPIN?` answers `+CPIN: NOT READY` or a
//!    `+CME ERROR` (`10` SIM not inserted, `14` SIM busy), all retried;
//! 3. `AT+CNMP=38` (LTE only) and `AT+CMNB=<1|2|3>` (Cat-M, NB-IoT, both);
//! 4. `AT+CEREG?` until registered at home (`1`) or roaming (`5`);
//! 5. PDP activation: `AT+CNACT?` first, and a context that is already
//!    active is reused; otherwise `AT+CNCFG=0,1,"<apn>"` and
//!    `AT+CNACT=0,1`, confirmed by `+APP PDP: 0,ACTIVE` (or `AT+CNACT?`);
//! 6. `AT+CSQ` for the signal strength the session stamps on the fixes it
//!    uploads ([`AttachInfo::rssi_dbm`]). It comes last because right after
//!    registration a fast warm attach is not done settling: on the bench
//!    (firmware `1951B17SIM7080`, LTE Cat-M1 registered in about 1.7 s,
//!    `docs/hardware-modem-diagnostic.md`, Run 2) `AT+CSQ` asked straight
//!    after `AT+CEREG?` answered `+CSQ: 99,99` (not known), and on the
//!    first field walk all 9 fixes were stored without a signal strength.
//!    Asked after the PDP context came up, following an 8.0 s registration,
//!    the same firmware answered `+CSQ: 23,99`, -67 dBm
//!    (`docs/hardware-modem-upload-log.md`). A 1.7 s attach can still be too
//!    fast. An unknown answer is asked once more [`ATTACH_CSQ_RETRY_MS`]
//!    later; a known one costs no extra command. If both are unknown, the
//!    uplink asks again once `AT+SHCONN` is done (see [`crate::session`]).
//!    The reading is diagnostic: it never fails the attach.
//!
//! The session then asks which cell this is ([`Modem::read_cell_info`], see
//! [`crate::cell`]); that is not part of the attach.

use crate::at::{CMD_BUF_LEN, Info, check_quoted_arg};
use crate::error::ModemError;
use crate::modem::{Modem, TransitionError};
use crate::parse;
use crate::platform::{ModemControl, Transport};
use crate::state::{Booted, CellularActive, Idle};
use crate::timing;
use crate::urc::{RegistrationStatus, Urc, parse_cereg_query};

/// Longest APN accepted.
pub const MAX_APN_LEN: usize = 63;

/// Wait before the attach asks `AT+CSQ` a second time after a
/// `+CSQ: 99,99` (signal not known yet), milliseconds.
pub const ATTACH_CSQ_RETRY_MS: u32 = 250;

// The longest command that carries an APN fits the command buffer.
const _: () = assert!("AT+CNCFG=0,1,\"\"".len() + MAX_APN_LEN <= CMD_BUF_LEN);

/// Radio access technology preference (`AT+CMNB`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NetworkMode {
    /// LTE Cat-M1 only.
    CatM,
    /// NB-IoT only.
    NbIot,
    /// Cat-M1 and NB-IoT.
    CatMAndNbIot,
}

impl NetworkMode {
    /// The `AT+CMNB=<mode>` argument.
    #[must_use]
    pub const fn cmnb_code(self) -> u8 {
        match self {
            Self::CatM => 1,
            Self::NbIot => 2,
            Self::CatMAndNbIot => 3,
        }
    }
}

/// Network attach parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CellularConfig<'a> {
    /// Access point name (printable ASCII without quotes, backslashes or
    /// spaces; may be empty for network-assigned APNs).
    pub apn: &'a str,
    /// Radio access technology preference.
    pub mode: NetworkMode,
    /// Total budget for network registration, milliseconds.
    pub attach_timeout_ms: u32,
    /// Pause between `AT+CEREG?` polls, milliseconds.
    pub registration_poll_ms: u32,
    /// `AT+CPIN?` attempts, one second apart. A ready SIM answers the
    /// first one; the rest cover a SIM still re-initialising after
    /// `AT+CFUN=0` -> `AT+CFUN=1`.
    pub sim_ready_attempts: u8,
    /// Wait for `+APP PDP: 0,ACTIVE`, milliseconds.
    pub pdp_timeout_ms: u32,
}

impl<'a> CellularConfig<'a> {
    /// Defaults for `apn`: Cat-M and NB-IoT, 3 minutes to register (cold
    /// LTE-M scans are slow), polled every 2 s, 10 SIM checks (a 9 s window
    /// for the SIM to re-initialise after the GNSS window's `AT+CFUN=0`),
    /// 30 s for PDP.
    #[must_use]
    pub const fn new(apn: &'a str) -> Self {
        Self {
            apn,
            mode: NetworkMode::CatMAndNbIot,
            attach_timeout_ms: 180_000,
            registration_poll_ms: 2_000,
            sim_ready_attempts: 10,
            pdp_timeout_ms: 30_000,
        }
    }
}

/// Result of a successful attach.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AttachInfo {
    /// Signal strength at attach time, dBm (`None`: not detectable).
    pub rssi_dbm: Option<i16>,
    /// Home or roaming.
    pub registration: RegistrationStatus,
}

/// Converts the `<rssi>` of `+CSQ` to dBm: `0..=31` map to `-113 + 2 * rssi`
/// (`0` meaning "-113 dBm or less", `31` "-51 dBm or more"); `99` (not
/// known) and out-of-range codes give `None`.
#[must_use]
pub const fn csq_to_dbm(rssi: u8) -> Option<i16> {
    if rssi <= 31 {
        Some(-113 + 2 * rssi as i16)
    } else {
        None
    }
}

/// Parses the body of `+CSQ: <rssi>,<ber>` into dBm (outer `None`:
/// malformed).
#[must_use]
pub fn parse_csq(rest: &str) -> Option<Option<i16>> {
    let (rssi, ber) = rest.split_once(',')?;
    parse::u8_dec(ber.trim())?;
    parse::u8_dec(rssi.trim()).map(csq_to_dbm)
}

/// Parses `+CNACT: <ctx>,<status>,"<ip>"`; returns `(ctx, active)`.
fn parse_cnact(rest: &str) -> Option<(u8, bool)> {
    let mut fields = rest.split(',').map(str::trim);
    let context = parse::u8_dec(fields.next()?)?;
    let status = parse::u8_dec(fields.next()?)?;
    Some((context, status == 1))
}

/// Checks an APN-like argument: printable ASCII without `"`, `\` or spaces.
fn check_token(name: &'static str, value: &str, max_len: usize) -> Result<(), ModemError> {
    check_quoted_arg(name, value, max_len)?;
    if value.contains(' ') {
        return Err(ModemError::InvalidArgument(name));
    }
    Ok(())
}

impl<T: Transport, C: ModemControl, S: Booted> Modem<T, C, S> {
    /// Signal strength via `AT+CSQ`, dBm (`None`: not known).
    ///
    /// # Errors
    ///
    /// The AT error, or [`ModemError::UnexpectedResponse`].
    pub async fn signal_quality(&mut self) -> Result<Option<i16>, ModemError> {
        self.query(b"AT+CSQ", "+CSQ:", parse_csq).await
    }

    /// Whether PDP context 0 is active, per `AT+CNACT?`.
    async fn pdp_context_active(&mut self) -> Result<bool, ModemError> {
        let mut active = false;
        self.exec(
            b"AT+CNACT?",
            timing::COMMAND_TIMEOUT_MS,
            Info::Prefixed("+CNACT:"),
            &mut |line| {
                if let Some((0, true)) = line.strip_prefix("+CNACT:").and_then(parse_cnact) {
                    active = true;
                }
            },
        )
        .await?;
        Ok(active)
    }
}

impl<T: Transport, C: ModemControl> Modem<T, C, Idle> {
    /// Hands the RF front end to LTE (`AT+CFUN=1`) and opens a data session
    /// (see the module docs for the sequence).
    ///
    /// # Errors
    ///
    /// Any failed step: a PDP context that may have been requested is
    /// deactivated (best effort) and the modem is returned [`Idle`]. A
    /// failed `AT+CFUN=1` ends the attach before `AT+CPIN?`: with cellular
    /// RF possibly still off, registration could only time out. The APN is
    /// validated before any byte is sent.
    #[allow(
        clippy::result_large_err,
        reason = "the error hands the modem (and its fixed AT buffers) back by value; Ok is as large, and there is no heap to box it"
    )]
    pub async fn attach_cellular(
        mut self,
        config: &CellularConfig<'_>,
    ) -> Result<(Modem<T, C, CellularActive>, AttachInfo), TransitionError<T, C, Idle>> {
        if let Err(error) = check_token("apn", config.apn, MAX_APN_LEN) {
            return Err(self.fail(error));
        }
        let mut pdp_requested = false;
        match self.attach_steps(config, &mut pdp_requested).await {
            Ok(info) => {
                self.at.urcs_mut().pdp_deactivated = false;
                Ok((self.into_state(), info))
            }
            Err(error) => {
                if pdp_requested {
                    let _ = self.exec_ok(b"AT+CNACT=0,0").await;
                }
                Err(self.fail(error))
            }
        }
    }

    async fn attach_steps(
        &mut self,
        config: &CellularConfig<'_>,
        pdp_requested: &mut bool,
    ) -> Result<AttachInfo, ModemError> {
        self.set_cellular_rf(true).await?;
        self.wait_sim_ready(config.sim_ready_attempts).await?;
        self.exec_ok(b"AT+CNMP=38").await?;
        let timeout_ms = timing::COMMAND_TIMEOUT_MS;
        self.exec_fmt(
            timeout_ms,
            format_args!("AT+CMNB={}", config.mode.cmnb_code()),
        )
        .await?;
        let registration = self.wait_registered(config).await?;

        if !self.pdp_context_active().await? {
            self.exec_fmt(timeout_ms, format_args!("AT+CNCFG=0,1,\"{}\"", config.apn))
                .await?;
            let urcs = self.at.urcs_mut();
            urcs.pdp_active = None;
            urcs.pdp_deactivated = false;
            *pdp_requested = true;
            self.exec_ok(b"AT+CNACT=0,1").await?;
            self.await_pdp_active(config.pdp_timeout_ms).await?;
        }
        // Signal quality is diagnostic: a failed read does not fail the attach.
        let rssi_dbm = self.read_attach_rssi().await;
        Ok(AttachInfo {
            rssi_dbm,
            registration,
        })
    }

    /// Step 6 of the attach: `AT+CSQ` once the data session is up. A known
    /// signal returns at once; `+CSQ: 99,99` is asked once more
    /// [`ATTACH_CSQ_RETRY_MS`] later; any error gives `None`.
    async fn read_attach_rssi(&mut self) -> Option<i16> {
        match self.signal_quality().await {
            Ok(Some(dbm)) => Some(dbm),
            Ok(None) => {
                self.control.delay_ms(ATTACH_CSQ_RETRY_MS).await;
                self.signal_quality().await.ok().flatten()
            }
            Err(_) => None,
        }
    }

    /// Polls `AT+CPIN?` until `+CPIN: READY`. Every other answer is retried
    /// 1 s later: `+CPIN: NOT READY` or another state, `ERROR`, any
    /// `+CME ERROR` (`10` while the SIM is powered down by `AT+CFUN=0`,
    /// `14` while it re-initialises), a timeout or a garbled line. Only a
    /// transport failure or a power-down ends the wait early.
    async fn wait_sim_ready(&mut self, attempts: u8) -> Result<(), ModemError> {
        let mut last = ModemError::SimNotReady;
        for attempt in 0..attempts.max(1) {
            if attempt > 0 {
                self.control.delay_ms(1_000).await;
            }
            match self
                .query(b"AT+CPIN?", "+CPIN:", |rest| Some(rest == "READY"))
                .await
            {
                Ok(true) => return Ok(()),
                Ok(false) | Err(ModemError::CmeError(_) | ModemError::CommandFailed) => {
                    last = ModemError::SimNotReady;
                }
                Err(error @ (ModemError::Transport | ModemError::PoweredDown)) => {
                    return Err(error);
                }
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    async fn wait_registered(
        &mut self,
        config: &CellularConfig<'_>,
    ) -> Result<RegistrationStatus, ModemError> {
        let interval = config.registration_poll_ms.max(1);
        let polls = (config.attach_timeout_ms / interval).max(1);
        for poll in 0..polls {
            if poll > 0 {
                self.control.delay_ms(interval).await;
            }
            match self.query(b"AT+CEREG?", "+CEREG:", parse_cereg_query).await {
                Ok(status) if status.is_registered() => return Ok(status),
                Ok(RegistrationStatus::Denied) => return Err(ModemError::RegistrationDenied),
                Ok(_) => {}
                Err(error @ (ModemError::Transport | ModemError::PoweredDown)) => {
                    return Err(error);
                }
                // A slow or garbled poll is retried.
                Err(_) => {}
            }
        }
        Err(ModemError::RegistrationTimeout)
    }

    async fn await_pdp_active(&mut self, timeout_ms: u32) -> Result<(), ModemError> {
        let decided = match self.at.urcs().pdp_active {
            Some(active) => Some(active),
            None => match self
                .wait_urc(timeout_ms, &mut |urc| {
                    matches!(
                        urc,
                        Urc::PdpActive { context: 0 } | Urc::PdpDeactive { context: 0 }
                    )
                })
                .await
            {
                Ok(urc) => Some(urc == Urc::PdpActive { context: 0 }),
                Err(ModemError::Timeout) => None,
                Err(error) => return Err(error),
            },
        };
        match decided {
            Some(true) => Ok(()),
            Some(false) => Err(ModemError::PdpActivationFailed),
            // No URC: ask the modem directly.
            None => match self.pdp_context_active().await {
                Ok(true) => Ok(()),
                Ok(false) | Err(_) => Err(ModemError::PdpActivationFailed),
            },
        }
    }
}

impl<T: Transport, C: ModemControl> Modem<T, C, CellularActive> {
    /// Whether the network dropped the PDP context since the attach
    /// (`+APP PDP: 0,DEACTIVE`).
    #[must_use]
    pub const fn pdp_dropped(&self) -> bool {
        self.at.urcs().pdp_deactivated
    }

    /// Closes any HTTP session (`AT+SHDISC`, best effort), deactivates the
    /// PDP context (`AT+CNACT=0,0`) and frees the RF front end.
    ///
    /// # Errors
    ///
    /// If the PDP context cannot be confirmed inactive, the modem stays in
    /// [`CellularActive`] (GNSS remains unreachable at the type level); retry
    /// or use [`Modem::recover_to_idle`].
    #[allow(
        clippy::result_large_err,
        reason = "the error hands the modem (and its fixed AT buffers) back by value; Ok is as large, and there is no heap to box it"
    )]
    pub async fn detach_cellular(
        mut self,
    ) -> Result<Modem<T, C, Idle>, TransitionError<T, C, CellularActive>> {
        let _ = self.exec_ok(b"AT+SHDISC").await;
        let result = match self.exec_ok(b"AT+CNACT=0,0").await {
            Ok(()) => Ok(()),
            // Already inactive answers ERROR; confirm with the status query.
            Err(error) => match self.pdp_context_active().await {
                Ok(false) => Ok(()),
                Ok(true) => Err(error),
                Err(query_error) => Err(query_error),
            },
        };
        match result {
            Ok(()) => {
                let urcs = self.at.urcs_mut();
                urcs.pdp_active = Some(false);
                urcs.pdp_deactivated = false;
                Ok(self.into_state())
            }
            Err(error) => Err(self.fail(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csq_conversion() {
        assert_eq!(csq_to_dbm(0), Some(-113));
        assert_eq!(csq_to_dbm(1), Some(-111));
        assert_eq!(csq_to_dbm(14), Some(-85));
        assert_eq!(csq_to_dbm(31), Some(-51));
        assert_eq!(csq_to_dbm(32), None);
        assert_eq!(csq_to_dbm(99), None);
        assert_eq!(parse_csq("20,99"), Some(Some(-73)));
        assert_eq!(parse_csq("99,99"), Some(None));
        assert_eq!(parse_csq("20"), None);
        assert_eq!(parse_csq("x,0"), None);
    }

    #[test]
    fn cnact_status() {
        assert_eq!(parse_cnact("0,1,\"10.0.0.7\""), Some((0, true)));
        assert_eq!(parse_cnact("0,0,\"0.0.0.0\""), Some((0, false)));
        assert_eq!(parse_cnact("1,2,\"0.0.0.0\""), Some((1, false)));
        assert_eq!(parse_cnact("zz"), None);
    }

    #[test]
    fn apn_validation() {
        assert_eq!(check_token("apn", "iot.1nce.net", MAX_APN_LEN), Ok(()));
        assert_eq!(check_token("apn", "", MAX_APN_LEN), Ok(()));
        for bad in ["a\"b", "a\rb", "a\nb", "a b", "a\\b", "ñ"] {
            assert_eq!(
                check_token("apn", bad, MAX_APN_LEN),
                Err(ModemError::InvalidArgument("apn")),
                "{bad:?}"
            );
        }
        let long = "a".repeat(MAX_APN_LEN + 1);
        assert!(check_token("apn", &long, MAX_APN_LEN).is_err());
    }

    #[test]
    fn cmnb_codes() {
        assert_eq!(NetworkMode::CatM.cmnb_code(), 1);
        assert_eq!(NetworkMode::NbIot.cmnb_code(), 2);
        assert_eq!(NetworkMode::CatMAndNbIot.cmnb_code(), 3);
    }
}
