//! The [`Modem`] typestate handle: power sequencing, the AT plumbing shared by
//! every state, and escalating recovery.

use core::fmt;
use core::marker::PhantomData;

use crate::at::{AtEngine, CmdBuf, Info, Prompt};
use crate::error::ModemError;
use crate::platform::{ModemControl, TimedOut, Transport};
use crate::state::{Idle, ModemState, PoweredOff, StateKind};
use crate::urc::{Urc, UrcState};

/// AT probes sent before pulsing PWRKEY at power-on: the modem may already
/// be running (the ESP32-S3 reset while `DC3` stayed on), and a PWRKEY pulse
/// would then risk switching it off.
const WARM_PROBES: u8 = 2;

/// AT probes of recovery level 1.
const SOFT_PROBES: u8 = 3;

/// Upper bound on late lines drained after a cancelled command.
const MAX_DRAIN_LINES: u8 = 32;

/// Smallest deadline given to `AT+CFUN=<fun>`: the SIM7080 manual allows up
/// to 10 s, which covers an LTE detach over a weak signal. A real SIM7080G
/// (`1951B17SIM7080`) answered `AT+CFUN=0` in 425 ms and 529 ms
/// (`docs/hardware-modem-diagnostic.md`).
pub(crate) const CFUN_TIMEOUT_MS: u32 = 10_000;

/// Timing and behaviour of the modem driver. All durations in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModemConfig {
    /// Deadline of an ordinary AT command.
    pub command_timeout_ms: u32,
    /// Deadline of one `AT` probe while synchronising.
    pub probe_timeout_ms: u32,
    /// Pause between failed `AT` probes.
    pub probe_retry_delay_ms: u32,
    /// `AT` probes after a PWRKEY pulse before the boot counts as failed.
    pub boot_sync_attempts: u8,
    /// Settle time after switching `DC3` on.
    pub supply_settle_ms: u32,
    /// PWRKEY released before the pulse.
    pub pwrkey_release_ms: u32,
    /// PWRKEY asserted (SIM7080G power-on needs >= 1 s).
    pub pwrkey_pulse_ms: u32,
    /// `DC3` off time of a hard power cycle.
    pub power_cycle_off_ms: u32,
    /// Wait for `NORMAL POWER DOWN` after `AT+CPOWD=1`.
    pub power_down_timeout_ms: u32,
    /// Grace period between `NORMAL POWER DOWN` and cutting `DC3`.
    pub power_down_settle_ms: u32,
    /// Quiet time that ends a drain of late output.
    pub drain_quiet_ms: u32,
    /// Send `AT+CNETLIGHT=0` at boot (the network LED costs current).
    pub disable_netlight: bool,
    /// Deadline of `AT+SHCONN` (TCP + TLS handshake over LTE-M).
    pub http_connect_timeout_ms: u32,
    /// Wait for the `+SHREQ` result after `AT+SHREQ`.
    pub http_request_timeout_ms: u32,
}

impl ModemConfig {
    /// Defaults for the T-SIM7080G-S3 at 115200 baud.
    pub const DEFAULT: Self = Self {
        command_timeout_ms: 5_000,
        probe_timeout_ms: 500,
        probe_retry_delay_ms: 200,
        boot_sync_attempts: 20,
        supply_settle_ms: 100,
        pwrkey_release_ms: 100,
        pwrkey_pulse_ms: 1_000,
        power_cycle_off_ms: 2_000,
        power_down_timeout_ms: 5_000,
        power_down_settle_ms: 1_500,
        drain_quiet_ms: 50,
        disable_netlight: true,
        http_connect_timeout_ms: 60_000,
        http_request_timeout_ms: 60_000,
    };
}

impl Default for ModemConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// A SIM7080G in state `S`, talking over transport `T` (the UART) with
/// control lines `C` (PWRKEY, `DC3`, `BLDO2`, delays and deadlines).
///
/// Each transition consumes the handle and returns it in the new state, so a
/// stale handle in the old state cannot be used afterwards. A failed
/// transition returns a [`TransitionError`] that still owns the transport and
/// the control lines, in the state the modem was safely left in. The state
/// is a zero-sized marker.
pub struct Modem<T, C, S: ModemState> {
    pub(crate) transport: T,
    pub(crate) control: C,
    pub(crate) at: AtEngine,
    pub(crate) config: ModemConfig,
    state: PhantomData<S>,
}

impl<T, C, S: ModemState> fmt::Debug for Modem<T, C, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Modem")
            .field("state", &S::KIND)
            .field("urcs", self.at.urcs())
            .finish_non_exhaustive()
    }
}

/// A failed transition. `modem` is the handle, back in the state named by
/// `S` with every resource still owned; `error` says what went wrong.
pub struct TransitionError<T, C, S: ModemState> {
    /// The modem, safely parked in state `S`.
    pub modem: Modem<T, C, S>,
    /// Why the transition failed.
    pub error: ModemError,
}

impl<T, C, S: ModemState> fmt::Debug for TransitionError<T, C, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransitionError")
            .field("state", &S::KIND)
            .field("error", &self.error)
            .finish()
    }
}

impl<T, C, S: ModemState> fmt::Display for TransitionError<T, C, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (modem left {:?})", self.error, S::KIND)
    }
}

/// How far [`Modem::recover_to_idle`] had to escalate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RecoveryLevel {
    /// The modem answered `AT` again without intervention.
    SoftAt,
    /// A PWRKEY pulse brought it back.
    PwrKeyToggle,
    /// `DC3` had to be cut and restored. Count it in
    /// `tracker_core::RtcState::modem_hard_resets`.
    HardPowerCycle,
}

/// Outcome of a successful recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RecoveryReport {
    /// The level that succeeded.
    pub level: RecoveryLevel,
}

impl RecoveryReport {
    /// Whether the main supply was power-cycled.
    #[must_use]
    pub const fn is_hard_reset(&self) -> bool {
        matches!(self.level, RecoveryLevel::HardPowerCycle)
    }
}

/// Outcome of a power-off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShutdownReport {
    /// The modem acknowledged `AT+CPOWD=1` with `NORMAL POWER DOWN`.
    pub graceful: bool,
    /// `BLDO2`, PWRKEY and `DC3` were all switched off. `false` means a PMU
    /// write failed and the modem may still draw current: retry or reset.
    pub rails_off: bool,
}

impl<T, C, S: ModemState> Modem<T, C, S> {
    /// The current state, for logging and diagnostics.
    #[must_use]
    pub const fn state(&self) -> StateKind {
        S::KIND
    }

    /// What the URCs received so far say (PDP drops, power-down notices,
    /// registration).
    #[must_use]
    pub const fn urcs(&self) -> &UrcState {
        self.at.urcs()
    }

    /// The driver configuration.
    #[must_use]
    pub const fn config(&self) -> &ModemConfig {
        &self.config
    }

    pub(crate) fn into_state<N: ModemState>(self) -> Modem<T, C, N> {
        Modem {
            transport: self.transport,
            control: self.control,
            at: self.at,
            config: self.config,
            state: PhantomData,
        }
    }

    pub(crate) fn fail<N: ModemState>(self, error: ModemError) -> TransitionError<T, C, N> {
        TransitionError {
            modem: self.into_state(),
            error,
        }
    }
}

impl<T, C> Modem<T, C, PoweredOff> {
    /// Takes ownership of the UART and the control lines with the default
    /// [`ModemConfig`]. No I/O happens until a transition is requested.
    #[must_use]
    pub const fn new(transport: T, control: C) -> Self {
        Self::with_config(transport, control, ModemConfig::DEFAULT)
    }

    /// As [`Self::new`], with explicit timings.
    #[must_use]
    pub const fn with_config(transport: T, control: C, config: ModemConfig) -> Self {
        Self {
            transport,
            control,
            at: AtEngine::new(),
            config,
            state: PhantomData,
        }
    }

    /// Returns the UART and the control lines; only possible while off.
    #[must_use]
    pub fn release(self) -> (T, C) {
        (self.transport, self.control)
    }
}

// ---------------------------------------------------------------------------
// AT plumbing shared by every state.
// ---------------------------------------------------------------------------

impl<T: Transport, C: ModemControl, S: ModemState> Modem<T, C, S> {
    /// Discards late output of a cancelled command (recording URCs) until the
    /// line has been quiet for `drain_quiet_ms`.
    async fn drain(&mut self) {
        let Self {
            transport,
            control,
            at,
            config,
            ..
        } = self;
        for _ in 0..MAX_DRAIN_LINES {
            match control
                .with_timeout(config.drain_quiet_ms, at.drain_line(transport))
                .await
            {
                Ok(Ok(()) | Err(ModemError::LineTooLong)) => {}
                Ok(Err(_)) | Err(TimedOut) => break,
            }
        }
        at.resync();
    }

    /// Runs one command under `timeout_ms`.
    pub(crate) async fn exec(
        &mut self,
        command: &[u8],
        timeout_ms: u32,
        info: Info<'_>,
        on_info: &mut dyn FnMut(&str),
    ) -> Result<(), ModemError> {
        if self.at.is_stale() {
            self.drain().await;
        }
        let Self {
            transport,
            control,
            at,
            ..
        } = self;
        let result = control
            .with_timeout(timeout_ms, at.command(transport, command, info, on_info))
            .await
            .unwrap_or(Err(ModemError::Timeout));
        self.classify_failure(result)
    }

    /// A failure while the modem announced a power-down is a power-down.
    pub(crate) fn classify_failure<R>(
        &self,
        result: Result<R, ModemError>,
    ) -> Result<R, ModemError> {
        match result {
            Err(_) if self.at.urcs().powered_down => Err(ModemError::PoweredDown),
            other => other,
        }
    }

    /// A command answered by `OK` alone, with the default deadline.
    pub(crate) async fn exec_ok(&mut self, command: &[u8]) -> Result<(), ModemError> {
        let timeout_ms = self.config.command_timeout_ms;
        self.exec(command, timeout_ms, Info::Ignore, &mut |_| {})
            .await
    }

    /// Formats a command line and runs it, expecting `OK` alone.
    pub(crate) async fn exec_fmt(
        &mut self,
        timeout_ms: u32,
        args: fmt::Arguments<'_>,
    ) -> Result<(), ModemError> {
        let command = CmdBuf::format(args)?;
        self.exec(command.as_bytes(), timeout_ms, Info::Ignore, &mut |_| {})
            .await
    }

    /// A command answered by one `prefix` line plus `OK`; returns what
    /// `parse` made of the first well-formed such line.
    pub(crate) async fn query<R>(
        &mut self,
        command: &[u8],
        prefix: &str,
        parse: impl Fn(&str) -> Option<R>,
    ) -> Result<R, ModemError> {
        let timeout_ms = self.config.command_timeout_ms;
        let mut parsed = None;
        self.exec(command, timeout_ms, Info::Prefixed(prefix), &mut |line| {
            // The first well-formed line wins: a URC sharing the prefix
            // (`+CEREG: 5` during `AT+CEREG?`) must not overwrite it.
            if parsed.is_none() {
                parsed = line
                    .strip_prefix(prefix)
                    .and_then(|rest| parse(rest.trim()));
            }
        })
        .await?;
        // A missing or unparseable information line is equally unexpected.
        parsed.ok_or(ModemError::UnexpectedResponse)
    }

    /// Runs a command that prompts for a payload.
    pub(crate) async fn exec_payload(
        &mut self,
        command: &[u8],
        prompt: Prompt,
        payload: &[u8],
        timeout_ms: u32,
    ) -> Result<(), ModemError> {
        if self.at.is_stale() {
            self.drain().await;
        }
        let Self {
            transport,
            control,
            at,
            ..
        } = self;
        let result = control
            .with_timeout(
                timeout_ms,
                at.command_with_payload(transport, command, prompt, payload),
            )
            .await
            .unwrap_or(Err(ModemError::Timeout));
        self.classify_failure(result)
    }

    /// Waits for a URC satisfying `wanted`.
    pub(crate) async fn wait_urc(
        &mut self,
        timeout_ms: u32,
        wanted: &mut dyn FnMut(&Urc) -> bool,
    ) -> Result<Urc, ModemError> {
        let Self {
            transport,
            control,
            at,
            ..
        } = self;
        control
            .with_timeout(timeout_ms, at.wait_urc(transport, wanted))
            .await
            .unwrap_or(Err(ModemError::Timeout))
    }

    /// Writes a command line without waiting for its result (`AT+CPOWD=1`
    /// answers with a URC, not `OK`).
    async fn send_only(&mut self, command: &[u8]) -> Result<(), ModemError> {
        if self.at.is_stale() {
            self.drain().await;
        }
        let Self {
            transport,
            control,
            at,
            config,
            ..
        } = self;
        control
            .with_timeout(
                config.command_timeout_ms,
                at.send_command(transport, command),
            )
            .await
            .unwrap_or(Err(ModemError::Timeout))
    }

    // -----------------------------------------------------------------------
    // Power sequencing.
    // -----------------------------------------------------------------------

    async fn pwrkey_sequence(&mut self) -> Result<(), C::Error> {
        let config = self.config;
        self.control.set_pwrkey(false).await?;
        self.control.delay_ms(config.pwrkey_release_ms).await;
        self.control.set_pwrkey(true).await?;
        self.control.delay_ms(config.pwrkey_pulse_ms).await;
        self.control.set_pwrkey(false).await
    }

    /// PWRKEY: released 100 ms, asserted 1 s, released. On failure the key
    /// is released again (best effort).
    async fn pulse_pwrkey(&mut self) -> Result<(), ModemError> {
        let result = self.pwrkey_sequence().await;
        if result.is_err() {
            let _ = self.control.set_pwrkey(false).await;
        }
        result.map_err(|_| ModemError::Control)
    }

    /// Probes `AT` up to `attempts` times.
    async fn sync_at(&mut self, attempts: u8) -> bool {
        let config = self.config;
        for attempt in 0..attempts {
            if attempt > 0 {
                self.control.delay_ms(config.probe_retry_delay_ms).await;
            }
            if self
                .exec(b"AT", config.probe_timeout_ms, Info::Ignore, &mut |_| {})
                .await
                .is_ok()
            {
                return true;
            }
        }
        false
    }

    /// Echo off, numeric error codes, network LED off.
    async fn configure(&mut self) -> Result<(), ModemError> {
        self.exec_ok(b"ATE0").await?;
        self.exec_ok(b"AT+CMEE=1").await?;
        if self.config.disable_netlight {
            // Cosmetic and power-saving only: never fails the boot.
            let _ = self.exec_ok(b"AT+CNETLIGHT=0").await;
        }
        self.at.urcs_mut().powered_down = false;
        Ok(())
    }

    /// Main supply on; PWRKEY pulse unless `warm_probe` finds the modem
    /// already running; AT handshake; configuration.
    async fn boot(&mut self, warm_probe: bool) -> Result<(), ModemError> {
        self.control
            .set_gnss_antenna_power(false)
            .await
            .map_err(|_| ModemError::Control)?;
        self.control
            .set_modem_power(true)
            .await
            .map_err(|_| ModemError::Control)?;
        self.control.delay_ms(self.config.supply_settle_ms).await;
        let running = warm_probe && self.sync_at(WARM_PROBES).await;
        if !running {
            self.pulse_pwrkey().await?;
            if !self.sync_at(self.config.boot_sync_attempts).await {
                return Err(ModemError::Unresponsive);
            }
        }
        self.configure().await
    }

    /// GNSS antenna off, PWRKEY released, main supply off. Every step is
    /// attempted even if an earlier one fails.
    pub(crate) async fn cut_power(&mut self) -> Result<(), ModemError> {
        let antenna = self.control.set_gnss_antenna_power(false).await;
        let key = self.control.set_pwrkey(false).await;
        let supply = self.control.set_modem_power(false).await;
        self.at.reset();
        if antenna.is_ok() && key.is_ok() && supply.is_ok() {
            Ok(())
        } else {
            Err(ModemError::Control)
        }
    }

    /// Cuts every modem rail without talking to the modem. For emergencies
    /// (critical battery, watchdog, unknown state); prefer the graceful
    /// [`Modem::power_off`] from [`Idle`].
    pub async fn force_power_off(mut self) -> (Modem<T, C, PoweredOff>, ShutdownReport) {
        let rails_off = self.cut_power().await.is_ok();
        (
            self.into_state(),
            ShutdownReport {
                graceful: false,
                rails_off,
            },
        )
    }

    // -----------------------------------------------------------------------
    // Escalating recovery.
    // -----------------------------------------------------------------------

    /// Brings an unresponsive or confused modem back to [`Idle`], from any
    /// state, escalating only as far as needed:
    ///
    /// 1. **Soft:** up to 3 `AT` probes, then `ATE0` / `AT+CMEE=1`.
    /// 2. **PWRKEY toggle:** a PWRKEY pulse, AT handshake, configuration.
    /// 3. **Hard power cycle:** `BLDO2` and `DC3` off for
    ///    [`ModemConfig::power_cycle_off_ms`], `DC3` on, PWRKEY pulse, AT
    ///    handshake, configuration.
    ///
    /// The RF is then normalised to the [`Idle`] invariants: GNSS engine off
    /// (`AT+CGNSPWR=0`) when coming from [`GnssActive`], HTTP and PDP closed
    /// when coming from [`CellularActive`] (both best effort after a soft
    /// recovery; implied by a reboot), and the GNSS antenna rail off. The
    /// cellular RF setting (`AT+CFUN`) is left as it is (a reboot restores
    /// `+CFUN: 1`): the next RF transition sets it anyway.
    ///
    /// # Errors
    ///
    /// When every level fails, `BLDO2` and `DC3` are cut and the modem is
    /// returned in [`PoweredOff`] with [`ModemError::Unresponsive`].
    #[allow(
        clippy::result_large_err,
        reason = "the error hands the modem (and its fixed AT buffers) back by value; Ok is as large, and there is no heap to box it"
    )]
    pub async fn recover_to_idle(
        mut self,
    ) -> Result<(Modem<T, C, Idle>, RecoveryReport), TransitionError<T, C, PoweredOff>> {
        match self.escalate().await {
            Ok(level) => {
                self.normalize_rf(level).await;
                Ok((self.into_state(), RecoveryReport { level }))
            }
            Err(error) => {
                let _ = self.cut_power().await;
                Err(self.fail(error))
            }
        }
    }

    async fn escalate(&mut self) -> Result<RecoveryLevel, ModemError> {
        // The supply should already be on unless the modem was PoweredOff;
        // switching it on is idempotent. A failure surfaces in the probes.
        let _ = self.control.set_modem_power(true).await;

        if self.sync_at(SOFT_PROBES).await && self.configure().await.is_ok() {
            return Ok(RecoveryLevel::SoftAt);
        }

        self.at.reset();
        if self.pulse_pwrkey().await.is_ok()
            && self.sync_at(self.config.boot_sync_attempts).await
            && self.configure().await.is_ok()
        {
            return Ok(RecoveryLevel::PwrKeyToggle);
        }

        let _ = self.cut_power().await;
        self.control.delay_ms(self.config.power_cycle_off_ms).await;
        self.boot(false).await?;
        Ok(RecoveryLevel::HardPowerCycle)
    }

    async fn normalize_rf(&mut self, level: RecoveryLevel) {
        if level == RecoveryLevel::SoftAt {
            match S::KIND {
                StateKind::GnssActive => {
                    let _ = self.exec_ok(b"AT+CGNSPWR=0").await;
                }
                StateKind::CellularActive => {
                    let _ = self.exec_ok(b"AT+SHDISC").await;
                    let _ = self.exec_ok(b"AT+CNACT=0,0").await;
                }
                StateKind::PoweredOff | StateKind::Idle => {}
            }
        }
        let _ = self.control.set_gnss_antenna_power(false).await;
        let urcs = self.at.urcs_mut();
        urcs.pdp_active = Some(false);
        urcs.pdp_deactivated = false;
        urcs.http_response = None;
        urcs.file_download = None;
    }
}

// ---------------------------------------------------------------------------
// Power transitions.
// ---------------------------------------------------------------------------

impl<T: Transport, C: ModemControl> Modem<T, C, PoweredOff> {
    /// Boots the modem: GNSS antenna off, `DC3` on, a short AT probe (the
    /// modem may still be running from before an MCU reset), otherwise a
    /// PWRKEY pulse (released 100 ms, asserted 1 s, released) and up to
    /// [`ModemConfig::boot_sync_attempts`] AT probes; then `ATE0`,
    /// `AT+CMEE=1` and (optionally) `AT+CNETLIGHT=0`.
    ///
    /// # Errors
    ///
    /// The rails are cut again and the modem is returned [`PoweredOff`].
    #[allow(
        clippy::result_large_err,
        reason = "the error hands the modem (and its fixed AT buffers) back by value; Ok is as large, and there is no heap to box it"
    )]
    pub async fn power_on(
        mut self,
    ) -> Result<Modem<T, C, Idle>, TransitionError<T, C, PoweredOff>> {
        self.at.reset();
        match self.boot(true).await {
            Ok(()) => Ok(self.into_state()),
            Err(error) => {
                let _ = self.cut_power().await;
                Err(self.fail(error))
            }
        }
    }
}

impl<T: Transport, C: ModemControl> Modem<T, C, Idle> {
    /// Switches the cellular RF on (`AT+CFUN=1`) or off (`AT+CFUN=0`), with
    /// a deadline of at least [`CFUN_TIMEOUT_MS`].
    ///
    /// The SIM7080G has one RF front end for LTE and GNSS. It boots with
    /// cellular RF on (`+CFUN: 1`) and starts scanning for LTE at once,
    /// which starves the GNSS receiver. [`Modem::start_gnss`] therefore
    /// turns cellular RF off first, and [`Modem::attach_cellular`] turns it
    /// back on. `Idle` does not fix the setting, so each of the two
    /// transitions sets it explicitly; both commands are idempotent.
    ///
    /// `AT+CFUN=0` powers the SIM down: a real SIM7080G (`1951B17SIM7080`)
    /// prints `+CPIN: NOT READY` before its `OK`. The line is neither the
    /// final result nor a recognised URC, so the AT engine drops it.
    pub(crate) async fn set_cellular_rf(&mut self, on: bool) -> Result<(), ModemError> {
        let command: &[u8] = if on { b"AT+CFUN=1" } else { b"AT+CFUN=0" };
        let timeout_ms = self.config.command_timeout_ms.max(CFUN_TIMEOUT_MS);
        self.exec(command, timeout_ms, Info::Ignore, &mut |_| {})
            .await
    }

    /// Shuts the modem down: `AT+CPOWD=1`, a bounded wait for
    /// `NORMAL POWER DOWN`, then `BLDO2`, PWRKEY and `DC3` off.
    ///
    /// Never fails: the rails are cut even if the modem does not answer, so
    /// the modem is guaranteed unpowered unless the PMU itself fails (see
    /// [`ShutdownReport::rails_off`]).
    pub async fn power_off(mut self) -> (Modem<T, C, PoweredOff>, ShutdownReport) {
        self.at.urcs_mut().powered_down = false;
        let graceful = self.request_power_down().await;
        if graceful {
            self.control
                .delay_ms(self.config.power_down_settle_ms)
                .await;
        }
        let rails_off = self.cut_power().await.is_ok();
        (
            self.into_state(),
            ShutdownReport {
                graceful,
                rails_off,
            },
        )
    }

    async fn request_power_down(&mut self) -> bool {
        if self.send_only(b"AT+CPOWD=1").await.is_err() {
            return false;
        }
        if self.at.urcs().powered_down {
            return true;
        }
        let timeout_ms = self.config.power_down_timeout_ms;
        self.wait_urc(timeout_ms, &mut |urc| *urc == Urc::NormalPowerDown)
            .await
            .is_ok()
    }
}

#[cfg(test)]
mod tests;
