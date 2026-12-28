//! The [`Modem`] typestate handle: power sequencing, the AT plumbing shared by
//! every state, and escalating recovery.

use core::fmt;
use core::marker::PhantomData;

use crate::at::{AtEngine, CmdBuf, Info, Prompt};
use crate::error::ModemError;
use crate::platform::{ModemControl, TimedOut, Transport};
use crate::state::{Idle, ModemState, PoweredOff, StateKind};
use crate::timing;
use crate::urc::Urc;

/// AT probes sent before pulsing PWRKEY at power-on: the modem may already
/// be running (the ESP32-S3 reset while `DC3` stayed on), and a PWRKEY pulse
/// would then risk switching it off.
const WARM_PROBES: u8 = 2;

/// AT probes of recovery level 1.
const SOFT_PROBES: u8 = 3;

/// Upper bound on late lines drained after a cancelled command.
const MAX_DRAIN_LINES: u8 = 32;

/// What [`run!`] does about the late output of a cancelled command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Drain {
    /// Discards it first, so it cannot answer the command about to be sent.
    Stale,
    /// Leaves it to the operation: a URC wait reads what an earlier command
    /// is still producing, and a drain would swallow it.
    Never,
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
    /// The once-per-power-on GNSS set-up is done (see [`crate::gnss`]).
    /// Survives every transition between powered states; cleared wherever
    /// the modem reboots or loses its supply, and its GNSS state with it.
    pub(crate) gnss_prepared: bool,
    /// Not 0: engineering mode was left on after the attach, and the next
    /// [`Modem::read_cell_info`] waits up to this long for neighbor cells
    /// before it switches the mode off (see [`crate::cell`]).
    pub(crate) neighbor_wait_ms: u32,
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

    pub(crate) fn into_state<N: ModemState>(self) -> Modem<T, C, N> {
        Modem {
            transport: self.transport,
            control: self.control,
            at: self.at,
            gnss_prepared: self.gnss_prepared,
            neighbor_wait_ms: self.neighbor_wait_ms,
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
    /// Takes ownership of the UART and the control lines. No I/O happens
    /// until a transition is requested.
    #[must_use]
    pub const fn new(transport: T, control: C) -> Self {
        Self {
            transport,
            control,
            at: AtEngine::new(),
            gnss_prepared: false,
            neighbor_wait_ms: 0,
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

/// `run!(modem, timeout_ms, drain, |at, transport| operation)`: awaits one AT
/// engine operation under `timeout_ms`; a missed deadline is
/// [`ModemError::Timeout`].
///
/// A macro because a function would wrap every command in one more future,
/// which grows the board's image by 12 to 14 KB. [`Modem::exec`] returns the
/// future of [`Modem::exec_within`] for the same reason.
macro_rules! run {
    ($modem:expr, $timeout_ms:expr, $drain:expr, |$at:ident, $transport:ident| $operation:expr) => {{
        if $drain == Drain::Stale && $modem.at.is_stale() {
            $modem.drain().await;
        }
        let Modem {
            transport: $transport,
            control,
            at: $at,
            ..
        } = &mut *$modem;
        control
            .with_timeout($timeout_ms, $operation)
            .await
            .unwrap_or(Err(ModemError::Timeout))
    }};
}
pub(crate) use run;

impl<T: Transport, C: ModemControl, S: ModemState> Modem<T, C, S> {
    /// Discards late output of a cancelled command (recording URCs) until the
    /// line has been quiet for [`timing::DRAIN_QUIET_MS`].
    pub(crate) async fn drain(&mut self) {
        let Self {
            transport,
            control,
            at,
            ..
        } = self;
        for _ in 0..MAX_DRAIN_LINES {
            match control
                .with_timeout(timing::DRAIN_QUIET_MS, at.drain_line(transport))
                .await
            {
                Ok(Ok(()) | Err(ModemError::LineTooLong)) => {}
                Ok(Err(_)) | Err(TimedOut) => break,
            }
        }
        at.resync();
    }

    /// Runs one command with the default deadline.
    pub(crate) fn exec(
        &mut self,
        command: &[u8],
        info: Info<'_>,
        on_info: &mut dyn FnMut(&str),
    ) -> impl Future<Output = Result<(), ModemError>> {
        self.exec_within(timing::COMMAND_TIMEOUT_MS, command, info, on_info)
    }

    /// Runs one command under `timeout_ms`.
    pub(crate) async fn exec_within(
        &mut self,
        timeout_ms: u32,
        command: &[u8],
        info: Info<'_>,
        on_info: &mut dyn FnMut(&str),
    ) -> Result<(), ModemError> {
        let result = run!(self, timeout_ms, Drain::Stale, |at, transport| {
            at.command(transport, command, info, on_info)
        });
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
        self.exec(command, Info::Ignore, &mut |_| {}).await
    }

    /// Formats a command line and runs it like [`Self::exec_ok`].
    pub(crate) async fn exec_fmt(&mut self, args: fmt::Arguments<'_>) -> Result<(), ModemError> {
        let command = CmdBuf::format(args)?;
        self.exec_ok(command.as_bytes()).await
    }

    /// A command answered by one `prefix` line plus `OK`; returns what
    /// `parse` made of the first well-formed such line.
    pub(crate) async fn query<R>(
        &mut self,
        command: &[u8],
        prefix: &str,
        parse: impl Fn(&str) -> Option<R>,
    ) -> Result<R, ModemError> {
        let mut parsed = None;
        self.exec(command, Info::Prefixed(prefix), &mut |line| {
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
        let result = run!(self, timeout_ms, Drain::Stale, |at, transport| {
            at.command_with_payload(transport, command, prompt, payload)
        });
        self.classify_failure(result)
    }

    /// Waits for a URC satisfying `wanted`.
    pub(crate) async fn wait_urc(
        &mut self,
        timeout_ms: u32,
        wanted: &mut dyn FnMut(&Urc) -> bool,
    ) -> Result<Urc, ModemError> {
        run!(self, timeout_ms, Drain::Never, |at, transport| {
            at.wait_urc(transport, wanted)
        })
    }

    /// Writes a command line without waiting for its result (`AT+CPOWD=1`
    /// answers with a URC, not `OK`).
    async fn send_only(&mut self, command: &[u8]) -> Result<(), ModemError> {
        let timeout_ms = timing::COMMAND_TIMEOUT_MS;
        run!(self, timeout_ms, Drain::Stale, |at, transport| {
            at.send_command(transport, command)
        })
    }

    // -----------------------------------------------------------------------
    // Power sequencing.
    // -----------------------------------------------------------------------

    async fn pwrkey_sequence(&mut self) -> Result<(), C::Error> {
        self.control.set_pwrkey(false).await?;
        self.control.delay_ms(timing::PWRKEY_RELEASE_MS).await;
        self.control.set_pwrkey(true).await?;
        self.control.delay_ms(timing::PWRKEY_PULSE_MS).await;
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
        for attempt in 0..attempts {
            if attempt > 0 {
                self.control.delay_ms(timing::PROBE_RETRY_DELAY_MS).await;
            }
            if self
                .exec_within(timing::PROBE_TIMEOUT_MS, b"AT", Info::Ignore, &mut |_| {})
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
        // Cosmetic and power-saving only: never fails the boot.
        let _ = self.exec_ok(b"AT+CNETLIGHT=0").await;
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
        self.control.delay_ms(timing::SUPPLY_SETTLE_MS).await;
        let running = warm_probe && self.sync_at(WARM_PROBES).await;
        if !running {
            self.pulse_pwrkey().await?;
            if !self.sync_at(timing::BOOT_SYNC_ATTEMPTS).await {
                return Err(ModemError::Unresponsive);
            }
        }
        self.configure().await
    }

    /// GNSS antenna off, PWRKEY released, main supply off. Every step is
    /// attempted even if an earlier one fails. Every power-off and hard
    /// reset goes through here, so the next GNSS start prepares the engine
    /// again.
    pub(crate) async fn cut_power(&mut self) -> Result<(), ModemError> {
        self.gnss_prepared = false;
        self.neighbor_wait_ms = 0;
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
    /// 3. **Hard power cycle:** `BLDO2` and `DC3` off for 2 s, `DC3` on,
    ///    PWRKEY pulse, AT handshake, configuration.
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

        // From here on the modem reboots, which loses the GNSS state and
        // engineering mode too.
        self.gnss_prepared = false;
        self.neighbor_wait_ms = 0;
        self.at.reset();
        if self.pulse_pwrkey().await.is_ok()
            && self.sync_at(timing::BOOT_SYNC_ATTEMPTS).await
            && self.configure().await.is_ok()
        {
            return Ok(RecoveryLevel::PwrKeyToggle);
        }

        let _ = self.cut_power().await;
        self.control.delay_ms(timing::POWER_CYCLE_OFF_MS).await;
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
                    self.leave_engineering_mode().await;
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
    }
}

// ---------------------------------------------------------------------------
// Power transitions.
// ---------------------------------------------------------------------------

impl<T: Transport, C: ModemControl> Modem<T, C, PoweredOff> {
    /// Boots the modem: GNSS antenna off, `DC3` on, a short AT probe (the
    /// modem may still be running from before an MCU reset), otherwise a
    /// PWRKEY pulse (released 100 ms, asserted 1 s, released) and up to 20
    /// AT probes; then `ATE0`, `AT+CMEE=1` and `AT+CNETLIGHT=0`.
    ///
    /// # Errors
    ///
    /// The rails are cut again and the modem is returned [`PoweredOff`].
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
    /// a deadline of [`timing::CFUN_TIMEOUT_MS`].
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
        self.exec_within(timing::CFUN_TIMEOUT_MS, command, Info::Ignore, &mut |_| {})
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
            self.control.delay_ms(timing::POWER_DOWN_SETTLE_MS).await;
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
        let timeout_ms = timing::POWER_DOWN_TIMEOUT_MS;
        self.wait_urc(timeout_ms, &mut |urc| *urc == Urc::NormalPowerDown)
            .await
            .is_ok()
    }
}

#[cfg(test)]
mod tests;
