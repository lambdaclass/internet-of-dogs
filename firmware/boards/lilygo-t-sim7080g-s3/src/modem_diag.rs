//! `bench-modem-test`: a live diagnostic of the real AXP2101 and SIM7080G
//! on a bench board. Compiled only with that feature; never in a
//! production image.
//!
//! [`run`] is called once per boot, after the boot phases (stores mounted,
//! provisioning resolved, PMU brought up, OTA gate) and whatever the
//! provisioning. The board then drops into bench mode (heartbeat and USB
//! console, no deep sleep), so it stays awake and easy to reflash.
//!
//! 1. **PMU readback:** the registers `init_t_sim7080g_s3` configures, raw
//!    (hex) and decoded, checked against the bring-up baseline.
//! 2. **Modem power-on:** `BLDO2` kept off, `DC3` on, a warm `AT` probe,
//!    then the driver's PWRKEY pulse (`sim7080g::timing`)
//!    and `AT` probes until `OK` (at most [`BOOT_SYNC_WINDOW`]).
//! 3. **Cellular and SIM:** identity of the modem (model and firmware, never
//!    IMEI, ICCID or IMSI), `AT+CPIN?`, LTE-M + NB-IoT (`AT+CNMP=38`,
//!    `AT+CMNB=3`), the bands, registration polled for up to
//!    [`REGISTRATION_WINDOW`] (`AT+CEREG?`, `AT+CSQ`, `AT+CPSI?`), the
//!    operator and network APN, and, once registered, a PDP activation
//!    with the provisioned APN (network-assigned without provisioning),
//!    deactivated again.
//! 4. **RF handover:** every PDP context closed and `AT+CFUN=0`, confirmed
//!    by `AT+CFUN?`. GNSS is skipped unless cellular RF is confirmed off:
//!    the SIM7080G has one RF front end (see `sim7080g`'s RF exclusivity).
//! 5. **GNSS:** the engine's status (clock, constellations, XTRA), read
//!    only; the driver's constellation preference, applied as `start_gnss`
//!    does; `BLDO2` on and `AT+CGNSPWR=1`; `AT+CGNSINF` every [`GNSS_POLL`]
//!    for up to [`GNSS_WINDOW`], plus [`GNSS_CONFIRM_SAMPLES`] samples after
//!    the first fix; then `AT+CGNSPWR=0`, `BLDO2` off, and the XTRA status
//!    again.
//! 6. **Power-off:** `AT+CPOWD=1`, a bounded wait for `NORMAL POWER DOWN`,
//!    then `BLDO2`, PWRKEY and `DC3` off, and a final PMU readback.
//!
//! With `bench-ceng-survey`, step 3 also surveys the neighbor cells
//! (`AT+CENG?`, for about a minute) between the registration and the PDP
//! activation: see `ceng_survey`.
//!
//! XTRA is only read: a download, a load (`AT+CGNSCPY`) or
//! `AT+CGNSXTRA=1` can leave the engine with no satellites in view
//! (`docs/hardware-modem-quirks.md`), and a diagnostic run must not do that.
//! A board already in that state gets the driver's own recovery:
//! `AT+CGNSCOLD` right after `AT+CGNSPWR=1`, only if `AT+CGNSXTRA` answered
//! the lone `-2`.
//!
//! The commands go through the driver's own AT engine
//! ([`sim7080g::AtEngine`]), so the diagnostic reads the modem exactly as
//! the collar does. Every exchange is logged: `AT> <command>`, one
//! `AT< <line>` per response line (the engine's line tap), then
//! `AT> <command> (<ms> ms): <result>`. Lines that arrive between commands
//! are logged as `URC< <line>`.
//!
//! # Rules
//!
//! - **Watchdogs:** both layers ([`AttendedWatchdogs`]) are fed before every
//!   wait, and no single wait is longer than [`PDP_WINDOW`] (15 s), so
//!   neither the phase watchdog nor the 300 s wake ceiling cuts the
//!   diagnostic short.
//! - **No identifiers:** `AT+GSN`, `AT+CCID` and `AT+CIMI` are never sent,
//!   the bearer token is never touched, and any line that still looks like
//!   an IMEI, ICCID or IMSI is redacted before it is logged.
//! - **No allocation, no panics:** fixed buffers, `get` instead of
//!   indexing, every wait bounded.

use core::fmt::{self, Write as _};

use arrayvec::ArrayString;
use axp2101::{BringupReadback, ControllableRail};
use collar_app::provisioning::{Provisioning, ProvisioningSource};
use embassy_time::{Duration, Instant, Timer};
use log::{error, info, warn};
use sim7080g::cellular::{MAX_APN_LEN, parse_csq};
use sim7080g::gnss::{
    CGNSINF_PREFIX, CGNSMOD_PREFIX, CGNSXTRA_PREFIX, GnssConstellations, XtraStatus,
    is_cgnsxtra_stalled, parse_cgnsmod, parse_cgnsxtra,
};
use sim7080g::{
    AsyncTimeout, AtEngine, FinalResult, Info, LineOrigin, ModemControl, ModemError,
    RegistrationStatus, Urc, check_quoted_arg, parse_cgnsinf, timing,
};

use crate::board;
use crate::modem_hw::{BoardModemControl, ModemPins, ModemUart};
use crate::pmu::{PMU_TIMEOUT, SharedPmu, pmu_call};
use crate::watchdog::{AttendedWatchdogs, Watchdogs};

/// Pause after a UART receive error (keeps a noisy line from spinning).
const RX_ERROR_BACKOFF: Duration = Duration::from_millis(10);

/// Quiet time that ends the drain of late output before each command.
const DRAIN_QUIET: Duration = Duration::from_millis(20);

/// Upper bound for the eight-register PMU readback.
const READBACK_TIMEOUT: Duration = Duration::from_millis(250);

// The production driver's timings (`timing::*`): the diagnostic powers the
// modem the same way the collar does.

/// Deadline of an ordinary AT command.
const COMMAND_TIMEOUT: Duration = millis(timing::COMMAND_TIMEOUT_MS);

/// Deadline of one `AT` probe while the modem boots.
const PROBE_TIMEOUT: Duration = millis(timing::PROBE_TIMEOUT_MS);

/// Pause between two failed `AT` probes.
const PROBE_RETRY: Duration = millis(timing::PROBE_RETRY_DELAY_MS);

/// Settle time after switching `DC3` on.
const SUPPLY_SETTLE: Duration = millis(timing::SUPPLY_SETTLE_MS);

/// `AT` probes before the PWRKEY pulse: a modem that already runs would be
/// switched *off* by a pulse.
const WARM_PROBES: u8 = 2;

/// Upper bound for the warm probes (they normally take about 1.2 s).
const WARM_PROBE_WINDOW: Duration = Duration::from_secs(5);

/// PWRKEY released before the pulse.
const PWRKEY_RELEASE: Duration = millis(timing::PWRKEY_RELEASE_MS);

/// PWRKEY asserted (the SIM7080G needs at least 1 s).
const PWRKEY_PULSE: Duration = millis(timing::PWRKEY_PULSE_MS);

/// How long the modem may take to answer `AT` after the PWRKEY pulse.
const BOOT_SYNC_WINDOW: Duration = Duration::from_secs(15);

/// `AT+CPIN?` attempts, [`SIM_RETRY`] apart.
const SIM_READY_ATTEMPTS: u8 = 5;

/// Pause between two `AT+CPIN?` attempts.
const SIM_RETRY: Duration = Duration::from_secs(1);

/// How long registration is polled.
const REGISTRATION_WINDOW: Duration = Duration::from_secs(60);

/// Interval between two registration polls.
const REGISTRATION_POLL: Duration = Duration::from_secs(3);

/// How long the PDP activation (`+APP PDP: 0,ACTIVE`) is awaited.
const PDP_WINDOW: Duration = Duration::from_secs(15);

/// How long the PDP deactivation (`+APP PDP: 0,DEACTIVE`) is awaited.
const PDP_DEACTIVATION_WINDOW: Duration = Duration::from_secs(5);

/// Deadline of `AT+CFUN=<n>` (the SIM7080 manual allows up to 10 s).
const CFUN_TIMEOUT: Duration = Duration::from_secs(10);

/// How long GNSS is polled for a fix.
const GNSS_WINDOW: Duration = Duration::from_secs(120);

/// Interval between two `AT+CGNSINF` polls.
const GNSS_POLL: Duration = Duration::from_secs(2);

/// Samples taken after the first fix, to see whether it holds and how far
/// HPA converges. They span 10 s at [`GNSS_POLL`], longer than the
/// driver's settle window (`GnssCriteria::DEFAULT`: 5 polls, 1 s apart).
const GNSS_CONFIRM_SAMPLES: u8 = 5;

/// Wait for `NORMAL POWER DOWN` after `AT+CPOWD=1`.
const POWER_DOWN_TIMEOUT: Duration = millis(timing::POWER_DOWN_TIMEOUT_MS);

/// Grace period between `NORMAL POWER DOWN` and cutting `DC3`.
const POWER_DOWN_SETTLE: Duration = millis(timing::POWER_DOWN_SETTLE_MS);

/// Longest AT command formatted here (`AT+CNCFG` with a 63-byte APN).
const COMMAND_LEN: usize = 96;

/// Shortest digit run redacted as a possible IMEI (15), IMSI (15) or ICCID
/// (19-20).
const IDENTIFIER_MIN_DIGITS: usize = 14;

const fn millis(ms: u32) -> Duration {
    Duration::from_millis(ms as u64)
}

/// What the diagnostic runs on.
pub struct Diag<'a, 'w> {
    /// The PMU (`DC3`, `BLDO2` and the register readback).
    pub pmu: &'a SharedPmu,
    /// Whether `init_t_sim7080g_s3` succeeded. Without it the rails are in
    /// an unknown state: only the readback runs.
    pub pmu_ready: bool,
    /// The modem's UART and control pins, lent for the diagnostic.
    pub modem_pins: &'a mut ModemPins,
    /// The phase watchdog the modem control end feeds.
    pub watchdogs: &'a Watchdogs,
    /// Both watchdog layers, fed during every wait.
    pub attended: &'a mut AttendedWatchdogs<'w>,
    /// The APN of the PDP test.
    pub apn: DiagApn<'a>,
}

/// The APN the PDP test uses, and where it came from.
pub struct DiagApn<'a> {
    apn: &'a str,
    source: &'static str,
}

impl<'a> DiagApn<'a> {
    /// The provisioned APN (flash first, then build time), or the
    /// network-assigned one (empty) without usable provisioning.
    pub fn from_provisioning(provisioning: &'a Provisioning) -> Self {
        match provisioning.credentials() {
            Some(credentials) => Self {
                apn: credentials.apn(),
                source: match credentials.source() {
                    ProvisioningSource::Flash => "flash provisioning",
                    ProvisioningSource::BuildTimeFallback => "build-time provisioning",
                },
            },
            None => Self {
                apn: "",
                source: "no usable provisioning",
            },
        }
    }
}

impl fmt::Display for DiagApn<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.apn.is_empty() {
            write!(f, "\"\" (network-assigned; {})", self.source)
        } else {
            write!(f, "\"{}\" (from {})", self.apn, self.source)
        }
    }
}

/// Runs the whole diagnostic (see the module docs). Always ends with the
/// modem rails off and the UART and control lines released.
pub async fn run(diag: Diag<'_, '_>) {
    let Diag {
        pmu,
        pmu_ready,
        modem_pins,
        watchdogs,
        attended,
        apn,
    } = diag;
    let started = Instant::now();
    info!(
        "bench-modem-test: live AXP2101 + SIM7080G diagnostic; PDP APN {apn}; cellular first, \
         then GNSS (RF exclusive)"
    );
    attended.feed();
    section("AXP2101 register readback");
    log_pmu_readback(pmu, "after bring-up", true).await;
    attended.feed();
    if !pmu_ready {
        error!("bench-modem-test: the AXP2101 bring-up failed: the modem stays off");
        return;
    }
    let (uart, control) = match modem_pins.attach(pmu, watchdogs) {
        Ok(pair) => pair,
        Err(error) => {
            error!(
                "bench-modem-test: modem UART configuration failed ({error:?}): the modem stays off"
            );
            return;
        }
    };
    let mut link = Link::new(uart, control, attended);

    if power_on(&mut link, pmu).await {
        cellular(&mut link, &apn).await;
        if rf_handover(&mut link).await {
            gnss(&mut link, pmu).await;
        }
        power_off(&mut link).await;
    } else {
        section("modem power-off (no AT answer)");
        cut_rails(&mut link).await;
    }
    log_pmu_readback(pmu, "after power-off", true).await;
    if link.rx_errors > 0 {
        warn!(
            "bench-modem-test: {} UART receive error(s) in total",
            link.rx_errors
        );
    }
    info!(
        "bench-modem-test: diagnostic finished in {} s",
        ms_since(started) / 1000
    );
}

// ---------------------------------------------------------------------------
// Phases
// ---------------------------------------------------------------------------

/// `DC3` on, a warm probe, the PWRKEY pulse, `AT` until `OK`. Returns
/// whether the modem answers.
async fn power_on(link: &mut Link<'_, '_, '_>, pmu: &SharedPmu) -> bool {
    section("modem power-on");
    // The GNSS antenna stays off until the RF handover.
    if link.control.set_gnss_antenna_power(false).await.is_err() {
        error!("bench-modem-test: BLDO2 off failed: the modem stays off");
        return false;
    }
    if link.control.set_modem_power(true).await.is_err() {
        error!("bench-modem-test: DC3 on failed: the modem stays off");
        return false;
    }
    let supply_on = Instant::now();
    info!(
        "bench-modem-test: DC3 (modem supply) on, preset {} mV",
        board::power::MODEM_VOLTAGE.millivolts()
    );
    log_rail(pmu, board::power::MODEM_RAIL).await;
    link.pause(SUPPLY_SETTLE).await;

    if link.probe(WARM_PROBES, WARM_PROBE_WINDOW).await {
        info!(
            "bench-modem-test: modem already running ({} ms after DC3 on): no PWRKEY pulse",
            ms_since(supply_on)
        );
        return true;
    }
    if !pulse_pwrkey(link).await {
        return false;
    }
    let released = Instant::now();
    if link.probe(u8::MAX, BOOT_SYNC_WINDOW).await {
        info!(
            "bench-modem-test: modem boot: AT answered {} ms after the PWRKEY release ({} ms after \
             DC3 on)",
            ms_since(released),
            ms_since(supply_on)
        );
        true
    } else {
        error!(
            "bench-modem-test: modem boot: no answer to AT within {} s of the PWRKEY pulse",
            BOOT_SYNC_WINDOW.as_secs()
        );
        false
    }
}

/// PWRKEY released, asserted for the driver's pulse, released (GPIO41
/// drives the key through an inverting transistor).
async fn pulse_pwrkey(link: &mut Link<'_, '_, '_>) -> bool {
    let pulse = async {
        link.control.set_pwrkey(false).await?;
        link.pause(PWRKEY_RELEASE).await;
        link.control.set_pwrkey(true).await?;
        link.pause(PWRKEY_PULSE).await;
        link.control.set_pwrkey(false).await
    };
    match pulse.await {
        Ok(()) => {
            info!(
                "bench-modem-test: PWRKEY pulsed ({} ms released, {} ms asserted)",
                PWRKEY_RELEASE.as_millis(),
                PWRKEY_PULSE.as_millis()
            );
            true
        }
        Err(error) => {
            let _ = link.control.set_pwrkey(false).await;
            error!("bench-modem-test: PWRKEY pulse failed: {error}");
            false
        }
    }
}

/// Modem identity, SIM, network configuration, registration and, once
/// registered, a PDP activation round trip.
async fn cellular(link: &mut Link<'_, '_, '_>, apn: &DiagApn<'_>) {
    section("cellular / SIM");
    let _ = link.exec("ATE0", COMMAND_TIMEOUT).await;
    // Verbose `+CME ERROR` text (e.g. `SIM not inserted`).
    let _ = link.exec("AT+CMEE=2", COMMAND_TIMEOUT).await;
    let _ = link.exec("AT+CGMM", COMMAND_TIMEOUT).await;
    let _ = link.exec("AT+CGMR", COMMAND_TIMEOUT).await;
    let cfun = link
        .query("AT+CFUN?", "+CFUN:", |line| first_field(line, "+CFUN:"))
        .await;
    if cfun == Some(0) {
        warn!("bench-modem-test: cellular RF is off at boot (CFUN=0): switching it on");
        let _ = link.exec("AT+CFUN=1", CFUN_TIMEOUT).await;
    }

    let sim_ready = wait_sim_ready(link).await;
    let _ = link.exec("AT+CNMP=38", COMMAND_TIMEOUT).await;
    let _ = link.exec("AT+CMNB=3", COMMAND_TIMEOUT).await;
    let _ = link.exec("AT+CEREG=2", COMMAND_TIMEOUT).await;
    let _ = link.exec("AT+CBANDCFG?", COMMAND_TIMEOUT).await;
    if !sim_ready {
        error!("bench-modem-test: SIM not ready: registration and PDP test skipped");
        return;
    }

    let registered = wait_registered(link).await;
    #[cfg(feature = "bench-ceng-survey")]
    if registered {
        ceng_survey::run(link).await;
    }
    let _ = link.exec("AT+COPS?", COMMAND_TIMEOUT).await;
    let _ = link.exec("AT+CGNAPN", COMMAND_TIMEOUT).await;
    if registered {
        pdp_round_trip(link, apn).await;
    } else {
        warn!("bench-modem-test: not registered: PDP test skipped");
    }
}

/// Polls `AT+CPIN?` until `READY`, logging whatever it answers.
async fn wait_sim_ready(link: &mut Link<'_, '_, '_>) -> bool {
    for attempt in 1..=SIM_READY_ATTEMPTS {
        let ready = link
            .query("AT+CPIN?", "+CPIN:", |line| Some(line == "+CPIN: READY"))
            .await
            .unwrap_or(false);
        if ready {
            info!("bench-modem-test: SIM ready (attempt {attempt}/{SIM_READY_ATTEMPTS})");
            return true;
        }
        if attempt < SIM_READY_ATTEMPTS {
            link.pause(SIM_RETRY).await;
        }
    }
    error!("bench-modem-test: SIM not ready after {SIM_READY_ATTEMPTS} attempts");
    false
}

/// Polls `AT+CEREG?`, `AT+CSQ` and `AT+CPSI?` every [`REGISTRATION_POLL`]
/// until the modem registers (home or roaming) or [`REGISTRATION_WINDOW`]
/// passes. A `+CEREG` URC reporting registration ends the wait early.
async fn wait_registered(link: &mut Link<'_, '_, '_>) -> bool {
    section("registration");
    let started = Instant::now();
    let deadline = started + REGISTRATION_WINDOW;
    let mut next_poll = started;
    let mut stat: Option<RegistrationStatus> = None;
    let mut poll: u32 = 0;
    loop {
        poll = poll.saturating_add(1);
        stat = link
            .query("AT+CEREG?", "+CEREG:", |line| {
                Urc::parse(line).as_ref().and_then(registration)
            })
            .await
            .or(stat);
        let rssi = link
            .query("AT+CSQ", "+CSQ:", |line| {
                parse_csq(line.strip_prefix("+CSQ:")?.trim()).flatten()
            })
            .await;
        let _ = link.exec("AT+CPSI?", COMMAND_TIMEOUT).await;
        info!(
            "bench-modem-test: registration poll #{poll} t={}s: CEREG stat={stat:?} rssi={}",
            ms_since(started) / 1000,
            Dbm(rssi)
        );
        if stat.is_some_and(RegistrationStatus::is_registered) {
            info!(
                "bench-modem-test: REGISTERED ({stat:?}) after {} ms",
                ms_since(started)
            );
            return true;
        }
        next_poll += REGISTRATION_POLL;
        if next_poll >= deadline {
            break;
        }
        link.listen_until(next_poll, &mut |urc| {
            let reported = registration(urc);
            stat = reported.or(stat);
            reported.is_some_and(RegistrationStatus::is_registered)
        })
        .await;
    }
    warn!(
        "bench-modem-test: not registered within {} s (last CEREG stat={stat:?})",
        REGISTRATION_WINDOW.as_secs()
    );
    false
}

/// `AT+CNCFG` with the APN, `AT+CNACT=0,1`, the activation URC or
/// `AT+CNACT?`, then `AT+CNACT=0,0`.
async fn pdp_round_trip(link: &mut Link<'_, '_, '_>, apn: &DiagApn<'_>) {
    section("PDP context");
    info!("bench-modem-test: APN {apn}");
    if check_quoted_arg("apn", apn.apn, MAX_APN_LEN).is_err() {
        error!("bench-modem-test: the APN cannot be quoted in an AT command: PDP test skipped");
        return;
    }
    let mut command = ArrayString::<COMMAND_LEN>::new();
    if write!(command, "AT+CNCFG=0,1,\"{}\"", apn.apn).is_err() {
        error!("bench-modem-test: AT+CNCFG does not fit its buffer: PDP test skipped");
        return;
    }
    if link.exec(command.as_str(), COMMAND_TIMEOUT).await.is_err() {
        warn!("bench-modem-test: AT+CNCFG refused: PDP test skipped");
        return;
    }
    let requested = Instant::now();
    if link.exec("AT+CNACT=0,1", COMMAND_TIMEOUT).await.is_ok() {
        let mut outcome = None;
        link.listen_until(requested + PDP_WINDOW, &mut |urc| {
            outcome = pdp_state(urc);
            outcome.is_some()
        })
        .await;
        match outcome {
            Some(true) => info!(
                "bench-modem-test: PDP context 0 ACTIVE after {} ms",
                ms_since(requested)
            ),
            Some(false) => warn!(
                "bench-modem-test: PDP context 0 rejected (DEACTIVE) after {} ms",
                ms_since(requested)
            ),
            None => warn!(
                "bench-modem-test: no PDP URC within {} s",
                PDP_WINDOW.as_secs()
            ),
        }
    }
    let active = pdp_active(link).await;
    info!(
        "bench-modem-test: AT+CNACT? reports context 0 {}",
        if active {
            "active: DATA PATH UP"
        } else {
            "inactive"
        }
    );
    close_pdp(link).await;
}

/// `AT+CCLK?` and `AT+CLTS?`, read and logged before the XTRA status: a
/// negative XTRA age (the manual's `-1`) can mean the modem's clock is not
/// set. Read-only: network time sync is reported but never switched on
/// (`AT+CLTS=1` would change a modem setting).
async fn modem_clock(link: &mut Link<'_, '_, '_>) {
    let year = link.query("AT+CCLK?", "+CCLK:", cclk_year).await;
    let clts = link
        .query("AT+CLTS?", "+CLTS:", |line| first_field(line, "+CLTS:"))
        .await;
    // Two-digit years: `80` and later are the 1980s and 1990s (the GPS
    // epoch is a common power-on default).
    let year = year.map(|yy| u16::from(yy) + if yy >= 80 { 1900 } else { 2000 });
    info!(
        "bench-modem-test: modem clock: year {} ({}), network time sync CLTS={}",
        OptDisplay(year),
        match year {
            Some(year) if year >= 2024 => "plausibly set",
            Some(_) => "not set: before 2024",
            None => "unreadable",
        },
        OptDisplay(clts)
    );
    if clts == Some(0) {
        warn!(
            "bench-modem-test: network time sync is off (CLTS=0): the modem clock does not \
             follow the network; left as is (read-only diagnostic)"
        );
    }
}

/// `AT+CGNSXTRA` (read-only): the XTRA file's age and validity, logged.
/// `ERROR` (or `+CME ERROR`) is the manual's "XTRA file is not exist".
/// Returns whether the answer was the stalled `+CGNSXTRA: -2`
/// (`is_cgnsxtra_stalled`), the state `start_gnss` answers with
/// `AT+CGNSCOLD`.
async fn xtra_status(link: &mut Link<'_, '_, '_>, when: &str) -> bool {
    let mut parsed = None;
    // The first field of a `+CGNSXTRA:` line `parse_cgnsxtra` refuses
    // (`1951B17SIM7080` answered `+CGNSXTRA: -2` after `AT+CGNSCPY`).
    let mut lone = None;
    let mut stalled = false;
    let info = Info::Prefixed(CGNSXTRA_PREFIX);
    let result = link
        .exec_with("AT+CGNSXTRA", COMMAND_TIMEOUT, info, &mut |line| {
            if parsed.is_none() && lone.is_none() {
                parsed = parse_cgnsxtra(line);
                if parsed.is_none() {
                    lone = signed_first_field(line, CGNSXTRA_PREFIX);
                    stalled = is_cgnsxtra_stalled(line);
                }
            }
        })
        .await;
    let stalled = stalled && result.is_ok();
    let xtra = match result {
        Ok(()) => parsed,
        Err(error) if error.is_refusal() => Some(XtraStatus::Missing),
        Err(_) => None,
    };
    match (xtra, lone) {
        (Some(XtraStatus::AgeUnknown { validity_hours }), _) => warn!(
            "bench-modem-test: XTRA file {when}: age unknown (negative), valid for \
             {validity_hours} h: is the modem clock set? (AT+CCLK? / AT+CLTS? above)"
        ),
        (Some(xtra), _) => info!(
            "bench-modem-test: XTRA file {when}: {xtra:?} (remaining {} h)",
            OptDisplay(xtra.remaining_hours())
        ),
        (None, Some(_)) if stalled => warn!(
            "bench-modem-test: XTRA file {when}: STALLED: +CGNSXTRA: -2 without a validity (not \
             the manual's <validDiffHours>,<validDurationHours>,<time>). On 1951B17SIM7080 a \
             lone -2 followed AT+CGNSCPY even with the clock synced, and the engine then saw 0 \
             satellites outdoors; a later run with AT+CGNSCOLD fixed in 24 s"
        ),
        (None, Some(value)) => warn!(
            "bench-modem-test: XTRA file {when}: unrecognised answer +CGNSXTRA: {value} \
             ({})",
            Outcome(result)
        ),
        (None, None) => warn!(
            "bench-modem-test: XTRA file {when}: unreadable ({})",
            Outcome(result)
        ),
    }
    stalled
}

/// The automatic recovery from the stalled `+CGNSXTRA: -2`, as
/// `Modem::start_gnss` makes it on the first GNSS start of a modem
/// power-on: `AT+CGNSCOLD` right after `AT+CGNSPWR=1`, which purges the
/// engine's assistance data. Best effort: its result is logged and
/// returned, and tracking goes ahead either way.
async fn xtra_recovery(link: &mut Link<'_, '_, '_>) -> Result<(), ModemError> {
    warn!(
        "bench-modem-test: automatic recovery triggered: AT+CGNSXTRA answered the stalled -2 \
         before GNSS, so AT+CGNSCOLD now (as start_gnss does) to purge the engine's assistance \
         data; the TTFF below includes the cold start"
    );
    let result = link.exec("AT+CGNSCOLD", COMMAND_TIMEOUT).await;
    if let Err(error) = result {
        warn!("bench-modem-test: AT+CGNSCOLD: {error}: tracking goes ahead without the cold start");
    }
    result
}

/// `AT+CGNSMOD?`, logged and parsed.
async fn constellations(link: &mut Link<'_, '_, '_>) -> Option<GnssConstellations> {
    link.query("AT+CGNSMOD?", CGNSMOD_PREFIX, parse_cgnsmod)
        .await
}

/// Before `AT+CGNSPWR=1`: the modem clock, what the engine supports and is
/// set to, and the XTRA state, all read-only. Then the driver's
/// constellation preference, as `Modem::configure_constellations` applies
/// it (no write when the modem already tracks as many). XTRA is never
/// changed here: no `AT+CGNSXTRA=1`, no `AT+CGNSCPY` (see the module docs).
/// Nothing here stops GNSS from starting. Returns whether the XTRA status
/// was the stalled `+CGNSXTRA: -2`.
async fn gnss_engine_setup(link: &mut Link<'_, '_, '_>) -> bool {
    section("GNSS engine status (read-only) and constellations");
    modem_clock(link).await;
    let _ = link.exec("AT+CGNSMOD=?", COMMAND_TIMEOUT).await;
    let before = constellations(link).await;
    let _ = link.exec("AT+CGNSXTRA?", COMMAND_TIMEOUT).await;
    let xtra_stalled = xtra_status(link, "before GNSS").await;
    let wanted = GnssConstellations::PREFERRED;
    let mut accepted = None;
    if let Some(current) = before.filter(|current| current.count() >= wanted.count()) {
        info!(
            "bench-modem-test: AT+CGNSMOD {current} already tracks {} constellation(s): no write",
            current.count()
        );
    } else {
        let mut command = ArrayString::<COMMAND_LEN>::new();
        if write!(command, "AT+CGNSMOD={wanted}").is_ok()
            && link.exec(command.as_str(), COMMAND_TIMEOUT).await.is_ok()
        {
            accepted = Some(wanted);
        }
    }
    let after = constellations(link).await;
    info!(
        "bench-modem-test: AT+CGNSMOD before={} written={} now={} ({} constellation(s)); the \
         SIM7080 manual saves it in NVRAM and applies it after a reboot, so this run may still \
         track the previous set",
        OptDisplay(before),
        OptDisplay(accepted),
        OptDisplay(after),
        OptDisplay(after.map(GnssConstellations::count))
    );
    xtra_stalled
}

/// Cellular RF off before GNSS: open PDP contexts closed, `AT+CFUN=0`,
/// confirmed by `AT+CFUN?`. Returns whether GNSS may start.
async fn rf_handover(link: &mut Link<'_, '_, '_>) -> bool {
    section("RF handover: cellular off before GNSS");
    if pdp_active(link).await {
        close_pdp(link).await;
    }
    let off = link.exec("AT+CFUN=0", CFUN_TIMEOUT).await.is_ok();
    let cfun = link
        .query("AT+CFUN?", "+CFUN:", |line| first_field(line, "+CFUN:"))
        .await;
    if off && cfun == Some(0) {
        info!("bench-modem-test: cellular RF off (CFUN=0): the RF front end is free for GNSS");
        true
    } else {
        error!(
            "bench-modem-test: cellular RF not confirmed off (AT+CFUN=0 {}, CFUN={}): GNSS \
             skipped (RF exclusivity)",
            if off { "OK" } else { "failed" },
            OptDisplay(cfun)
        );
        false
    }
}

/// The engine status and constellations, `BLDO2` on, `AT+CGNSPWR=1`,
/// `AT+CGNSCOLD` if the XTRA status was stalled, the `AT+CGNSINF` polls,
/// `AT+CGNSPWR=0`, `BLDO2` off, and the XTRA status again.
async fn gnss(link: &mut Link<'_, '_, '_>, pmu: &SharedPmu) {
    let xtra_stalled = gnss_engine_setup(link).await;
    section("GNSS");
    if link.control.set_gnss_antenna_power(true).await.is_err() {
        error!("bench-modem-test: BLDO2 (GNSS antenna) on failed: GNSS skipped");
        return;
    }
    info!(
        "bench-modem-test: BLDO2 (GNSS antenna) enabled, preset {} mV",
        board::power::GNSS_ANTENNA_VOLTAGE.millivolts()
    );
    log_rail(pmu, board::power::GNSS_ANTENNA_RAIL).await;
    // The result of the automatic `AT+CGNSCOLD`, when one was sent.
    let mut recovery = None;
    if link.exec("AT+CGNSPWR=1", COMMAND_TIMEOUT).await.is_ok() {
        // TTFF counts from `AT+CGNSPWR=1`, the cold start included.
        let engine_on = Instant::now();
        if xtra_stalled {
            recovery = Some(xtra_recovery(link).await);
        }
        track(link, engine_on).await;
    } else {
        error!("bench-modem-test: the GNSS engine did not start");
    }
    let _ = link.exec("AT+CGNSPWR=0", COMMAND_TIMEOUT).await;
    if link.control.set_gnss_antenna_power(false).await.is_ok() {
        info!("bench-modem-test: BLDO2 (GNSS antenna) disabled");
    }
    log_rail(pmu, board::power::GNSS_ANTENNA_RAIL).await;
    let still_stalled = xtra_status(link, "after GNSS").await;
    match recovery {
        Some(Ok(())) if still_stalled => warn!(
            "bench-modem-test: automatic recovery: +CGNSXTRA: -2 survived AT+CGNSCOLD, so \
             start_gnss will cold-start once per modem power-on while it lasts"
        ),
        Some(Ok(())) => {
            info!("bench-modem-test: automatic recovery: +CGNSXTRA: -2 is gone after AT+CGNSCOLD")
        }
        Some(Err(error)) => warn!(
            "bench-modem-test: automatic recovery: AT+CGNSCOLD: {error}; XTRA still stalled: \
             {still_stalled}"
        ),
        None => {}
    }
}

/// Polls `AT+CGNSINF` every [`GNSS_POLL`] until a fix (plus
/// [`GNSS_CONFIRM_SAMPLES`]) or [`GNSS_WINDOW`], both counted from
/// `started` (when `AT+CGNSPWR=1` was accepted).
async fn track(link: &mut Link<'_, '_, '_>, started: Instant) {
    let deadline = started + GNSS_WINDOW;
    let mut next_poll = started;
    let mut first_fix_ms: Option<u64> = None;
    let mut confirmations: u8 = 0;
    let mut max_in_view: u8 = 0;
    // Lowest HPA among the samples with a fix.
    let mut best_hpa: Option<f32> = None;
    info!(
        "bench-modem-test: polling AT+CGNSINF every {} s for up to {} s",
        GNSS_POLL.as_secs(),
        GNSS_WINDOW.as_secs()
    );
    loop {
        let t = ms_since(started) / 1000;
        let mut fix = false;
        let info = Info::Prefixed(CGNSINF_PREFIX);
        let result = link
            .poll("AT+CGNSINF", COMMAND_TIMEOUT, info, &mut |line| {
                let summary = GnssSummary::of(line);
                fix = summary.fix;
                max_in_view = max_in_view.max(summary.in_view.unwrap_or(0));
                if let Some(hpa) = summary.hpa.filter(|_| summary.fix) {
                    best_hpa = Some(best_hpa.map_or(hpa, |best| best.min(hpa)));
                }
                info!("gnss t={t}s: {} [{summary}]", Shown(line));
            })
            .await;
        if let Err(error) = result {
            warn!("gnss t={t}s: AT+CGNSINF: {error}");
        }
        match first_fix_ms {
            None if fix => {
                let ttff = ms_since(started);
                first_fix_ms = Some(ttff);
                info!(
                    "gnss: FIX ACQUIRED in {}.{} s! (TTFF from AT+CGNSPWR=1); {GNSS_CONFIRM_SAMPLES} \
                     more sample(s)",
                    ttff / 1000,
                    (ttff % 1000) / 100
                );
            }
            None => {}
            Some(_) => {
                confirmations = confirmations.saturating_add(1);
                if !fix {
                    warn!("gnss t={t}s: fix lost in confirmation sample {confirmations}");
                }
                if confirmations >= GNSS_CONFIRM_SAMPLES {
                    break;
                }
            }
        }
        next_poll += GNSS_POLL;
        if next_poll >= deadline {
            break;
        }
        link.listen_until(next_poll, &mut |_| false).await;
    }
    match first_fix_ms {
        Some(ttff) => info!(
            "bench-modem-test: GNSS PASS: first fix after {ttff} ms, up to {max_in_view} \
             satellite(s) in view, best HPA {} m",
            OptDisplay(best_hpa)
        ),
        None => warn!(
            "bench-modem-test: GNSS: no fix within {} s (up to {max_in_view} satellite(s) in \
             view)",
            GNSS_WINDOW.as_secs()
        ),
    }
}

/// `AT+CPOWD=1`, a bounded wait for `NORMAL POWER DOWN`, then every rail
/// off.
async fn power_off(link: &mut Link<'_, '_, '_>) {
    section("modem power-off");
    let requested = Instant::now();
    let mut acknowledged = false;
    // `AT+CPOWD=1` answers `NORMAL POWER DOWN` instead of `OK`.
    if link.send("AT+CPOWD=1").await.is_ok() {
        acknowledged = link
            .listen_until(requested + POWER_DOWN_TIMEOUT, &mut |urc| {
                *urc == Urc::NormalPowerDown
            })
            .await;
    }
    if acknowledged {
        info!(
            "bench-modem-test: NORMAL POWER DOWN after {} ms; {} ms grace before DC3 off",
            ms_since(requested),
            POWER_DOWN_SETTLE.as_millis()
        );
        link.pause(POWER_DOWN_SETTLE).await;
    } else {
        warn!(
            "bench-modem-test: no NORMAL POWER DOWN within {} s: cutting the rails anyway",
            POWER_DOWN_TIMEOUT.as_secs()
        );
    }
    cut_rails(link).await;
}

/// `BLDO2` off, PWRKEY released, `DC3` off; every step attempted (a PMU
/// failure is logged by the control end).
async fn cut_rails(link: &mut Link<'_, '_, '_>) {
    let antenna = link.control.set_gnss_antenna_power(false).await.is_ok();
    let key = link.control.set_pwrkey(false).await.is_ok();
    let supply = link.control.set_modem_power(false).await.is_ok();
    if antenna && key && supply {
        info!("bench-modem-test: BLDO2 off, PWRKEY released, DC3 off");
    } else {
        error!(
            "bench-modem-test: rails not all confirmed off (BLDO2 {}, PWRKEY {}, DC3 {})",
            ok_or_failed(antenna),
            ok_or_failed(key),
            ok_or_failed(supply)
        );
    }
}

// ---------------------------------------------------------------------------
// PDP helpers
// ---------------------------------------------------------------------------

/// Whether `AT+CNACT?` reports context 0 active.
async fn pdp_active(link: &mut Link<'_, '_, '_>) -> bool {
    link.query("AT+CNACT?", "+CNACT:", |line| {
        let mut fields = line.strip_prefix("+CNACT:")?.split(',').map(str::trim);
        // One line per context: only context 0 matters.
        (fields.next()? == "0").then(|| fields.next() == Some("1"))
    })
    .await
    .unwrap_or(false)
}

/// `AT+CNACT=0,0` and the deactivation URC.
async fn close_pdp(link: &mut Link<'_, '_, '_>) {
    let requested = Instant::now();
    if link.exec("AT+CNACT=0,0", COMMAND_TIMEOUT).await.is_ok() {
        let closed = link
            .listen_until(requested + PDP_DEACTIVATION_WINDOW, &mut |urc| {
                pdp_state(urc) == Some(false)
            })
            .await;
        if closed {
            info!(
                "bench-modem-test: PDP context 0 closed after {} ms",
                ms_since(requested)
            );
        }
    }
}

// ---------------------------------------------------------------------------
// PMU helpers
// ---------------------------------------------------------------------------

/// Reads back the bring-up registers and logs them raw and decoded; with
/// `check`, also against the bring-up baseline.
async fn log_pmu_readback(pmu: &SharedPmu, when: &str, check: bool) {
    let result = {
        let mut pmu = pmu.lock().await;
        pmu_call!(READBACK_TIMEOUT, pmu.read_bringup_registers())
    };
    let readback = match result {
        Ok(readback) => readback,
        Err(error) => {
            error!("bench-modem-test: AXP2101 readback {when} failed: {error}");
            return;
        }
    };
    info!(
        "bench-modem-test: AXP2101 registers {when}: {}",
        RawRegisters(&readback)
    );
    info!(
        "bench-modem-test: AXP2101 decoded {when}: {}",
        DecodedRegisters(&readback)
    );
    if !check {
        return;
    }
    if readback.matches_baseline() {
        info!("bench-modem-test: AXP2101 {when}: bring-up baseline PASS (DC1 never written)");
    } else {
        for (name, _) in readback
            .baseline_checks()
            .into_iter()
            .filter(|&(_, holds)| !holds)
        {
            error!("bench-modem-test: AXP2101 {when}: baseline FAIL: expected {name}");
        }
    }
}

/// Logs whether `rail` reads back enabled.
async fn log_rail(pmu: &SharedPmu, rail: ControllableRail) {
    let result = {
        let mut pmu = pmu.lock().await;
        pmu_call!(PMU_TIMEOUT, pmu.rail_enabled(rail))
    };
    match result {
        Ok(enabled) => info!(
            "bench-modem-test: {rail} readback: {}",
            if enabled { "enabled" } else { "disabled" }
        ),
        Err(error) => warn!("bench-modem-test: {rail} readback failed: {error}"),
    }
}

// ---------------------------------------------------------------------------
// The AT link
// ---------------------------------------------------------------------------

/// The modem behind the driver's own AT engine, one command at a time, with
/// every line it sends logged ([`show_line`]).
///
/// The driver's `Modem` is not used: its typestate would refuse half of what
/// a diagnostic does, and it hides the answers this one is here to show.
struct Link<'u, 'w, 'a> {
    uart: ModemUart<'u>,
    control: BoardModemControl<'u>,
    at: AtEngine,
    watchdogs: &'w mut AttendedWatchdogs<'a>,
    rx_errors: u32,
}

impl<'u, 'w, 'a> Link<'u, 'w, 'a> {
    fn new(
        uart: ModemUart<'u>,
        control: BoardModemControl<'u>,
        watchdogs: &'w mut AttendedWatchdogs<'a>,
    ) -> Self {
        let mut at = AtEngine::new();
        at.set_tap(Some(show_line));
        Self {
            uart,
            control,
            at,
            watchdogs,
            rx_errors: 0,
        }
    }

    /// Runs `command`, logging it, every line it answers and its result.
    async fn exec(&mut self, command: &str, timeout: Duration) -> Result<(), ModemError> {
        self.exec_with(command, timeout, Info::Ignore, &mut |_| {})
            .await
    }

    /// [`Self::exec`], also handing the lines `info` selects to `on_info`.
    async fn exec_with(
        &mut self,
        command: &str,
        timeout: Duration,
        info: Info<'_>,
        on_info: &mut dyn FnMut(&str),
    ) -> Result<(), ModemError> {
        self.drain().await;
        info!("AT> {command}");
        let started = Instant::now();
        let result = self.transact(command, timeout, info, on_info).await;
        info!(
            "AT> {command} ({} ms): {}",
            ms_since(started),
            Outcome(result)
        );
        result
    }

    /// Runs the query `command` and returns the last line starting with
    /// `prefix` that `parse` understands.
    async fn query<T>(
        &mut self,
        command: &str,
        prefix: &str,
        mut parse: impl FnMut(&str) -> Option<T>,
    ) -> Option<T> {
        let mut value = None;
        // The outcome is logged; without an answer there is no value.
        let _ = self
            .exec_with(
                command,
                COMMAND_TIMEOUT,
                Info::Prefixed(prefix),
                &mut |line| {
                    if let Some(parsed) = parse(line) {
                        value = Some(parsed);
                    }
                },
            )
            .await;
        value
    }

    /// Runs a command that is repeated often: the caller logs the lines
    /// `info` selects and the result, and only unexpected lines are logged
    /// here ([`show_unexpected_line`]).
    async fn poll(
        &mut self,
        command: &str,
        timeout: Duration,
        info: Info<'_>,
        on_info: &mut dyn FnMut(&str),
    ) -> Result<(), ModemError> {
        self.drain().await;
        self.at.set_tap(Some(show_unexpected_line));
        let result = self.transact(command, timeout, info, on_info).await;
        self.at.set_tap(Some(show_line));
        result
    }

    /// Late output of an earlier command, or a URC, must not be taken for
    /// the next command's answer.
    async fn drain(&mut self) {
        self.pause(DRAIN_QUIET).await;
        self.at.resync();
    }

    async fn transact(
        &mut self,
        command: &str,
        timeout: Duration,
        info: Info<'_>,
        on_info: &mut dyn FnMut(&str),
    ) -> Result<(), ModemError> {
        self.watchdogs.feed();
        let Self {
            uart,
            control,
            at,
            rx_errors,
            ..
        } = self;
        let exchange = async {
            at.send_command(uart, command.as_bytes()).await?;
            loop {
                match at.await_final(uart, info, on_info).await {
                    Err(error @ (ModemError::Transport | ModemError::LineTooLong)) => {
                        count_rx_error(rx_errors, error).await;
                    }
                    result => return result,
                }
            }
        };
        control
            .with_timeout(whole_ms(timeout), exchange)
            .await
            .unwrap_or(Err(ModemError::Timeout))
    }

    /// Sends `command`, logging it, without waiting for a result.
    async fn send(&mut self, command: &str) -> Result<(), ModemError> {
        self.drain().await;
        info!("AT> {command}");
        let send = self.at.send_command(&mut self.uart, command.as_bytes());
        let result = self
            .control
            .with_timeout(whole_ms(COMMAND_TIMEOUT), send)
            .await
            .unwrap_or(Err(ModemError::Timeout));
        if let Err(error) = result {
            warn!("AT> {command}: {error}");
        }
        result
    }

    /// `AT` until `OK`: at most `attempts` probes, none started after
    /// `window`. Lines that arrive meanwhile (boot URCs such as `RDY`) are
    /// logged.
    async fn probe(&mut self, attempts: u8, window: Duration) -> bool {
        let deadline = Instant::now() + window;
        let mut attempt: u8 = 0;
        loop {
            attempt = attempt.saturating_add(1);
            let answer = self
                .poll("AT", PROBE_TIMEOUT, Info::Ignore, &mut |_| {})
                .await;
            if answer.is_ok() {
                info!("bench-modem-test: AT answered OK (probe {attempt})");
                return true;
            }
            if attempt >= attempts || Instant::now() >= deadline {
                info!("bench-modem-test: AT: no answer after {attempt} probe(s)");
                return false;
            }
            self.pause(PROBE_RETRY).await;
        }
    }

    /// Logs whatever the modem sends for `duration`.
    async fn pause(&mut self, duration: Duration) {
        self.listen_until(Instant::now() + duration, &mut |_| false)
            .await;
    }

    /// Logs whatever the modem sends until `deadline`, handing each URC to
    /// `wanted`; returns `true` as soon as `wanted` does.
    async fn listen_until(
        &mut self,
        deadline: Instant,
        wanted: &mut dyn FnMut(&Urc) -> bool,
    ) -> bool {
        self.watchdogs.feed();
        let Self {
            uart,
            control,
            at,
            rx_errors,
            ..
        } = self;
        let listen = async {
            while let Err(error) = at.wait_urc(uart, wanted).await {
                count_rx_error(rx_errors, error).await;
            }
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        control
            .with_timeout(whole_ms(remaining), listen)
            .await
            .is_ok()
    }
}

/// Counts a receive error and pauses, so a noisy line does not spin. The
/// command goes on: its answer may still come. `bench-at-trace` logs the
/// cause of each.
async fn count_rx_error(count: &mut u32, error: ModemError) {
    *count = count.saturating_add(1);
    // Logged at 1, 2, 4, 8, ... so a noisy line stays readable.
    if count.is_power_of_two() {
        warn!("bench-modem-test: receive error #{count}: {error}");
    }
    Timer::after(RX_ERROR_BACKOFF).await;
}

/// The [`sim7080g::LineTap`] of every logged command: each line, redacted
/// ([`Shown`]).
fn show_line(origin: LineOrigin, line: &str) {
    match origin {
        LineOrigin::Response => info!("AT< {}", Shown(line)),
        LineOrigin::Unsolicited => info!("URC< {}", Shown(line)),
    }
}

/// The [`sim7080g::LineTap`] of a poll the caller reports on: everything but
/// its final result and the GNSS samples.
fn show_unexpected_line(origin: LineOrigin, line: &str) {
    if FinalResult::parse(line).is_none() && !line.starts_with(CGNSINF_PREFIX) {
        show_line(origin, line);
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// The registration status in a `+CEREG:` line, a URC or an answer.
const fn registration(urc: &Urc) -> Option<RegistrationStatus> {
    match urc {
        Urc::Registration(status) => Some(*status),
        _ => None,
    }
}

/// Context 0 came up (`true`) or went down (`false`).
const fn pdp_state(urc: &Urc) -> Option<bool> {
    match urc {
        Urc::PdpActive { context: 0 } => Some(true),
        Urc::PdpDeactive { context: 0 } => Some(false),
        _ => None,
    }
}

/// The first numeric field after `prefix` (e.g. `+CFUN: 1`).
fn first_field(line: &str, prefix: &str) -> Option<u8> {
    let rest = line.trim().strip_prefix(prefix)?;
    rest.split(',').next()?.trim().parse().ok()
}

/// [`first_field`], signed (`+CGNSXTRA: -2`).
fn signed_first_field(line: &str, prefix: &str) -> Option<i32> {
    let rest = line.trim().strip_prefix(prefix)?;
    rest.split(',').next()?.trim().parse().ok()
}

/// The two-digit year of `+CCLK: "yy/MM/dd,hh:mm:ss±zz"`.
fn cclk_year(line: &str) -> Option<u8> {
    let rest = line.trim().strip_prefix("+CCLK:")?.trim();
    let rest = rest.strip_prefix('"').unwrap_or(rest);
    rest.get(..2)?.parse().ok()
}

// ---------------------------------------------------------------------------
// Log formatting
// ---------------------------------------------------------------------------

fn section(name: &str) {
    info!("bench-modem-test: ---- {name} ----");
}

fn ms_since(start: Instant) -> u64 {
    Instant::now().saturating_duration_since(start).as_millis()
}

/// For `BoardModemControl::with_timeout`; no wait here is near the limit.
fn whole_ms(duration: Duration) -> u32 {
    u32::try_from(duration.as_millis()).unwrap_or(u32::MAX)
}

const fn ok_or_failed(ok: bool) -> &'static str {
    if ok { "ok" } else { "FAILED" }
}

/// How a command ended.
struct Outcome(Result<(), ModemError>);

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Ok(()) => f.write_str("OK"),
            Err(error) => error.fmt(f),
        }
    }
}

/// A modem line for the log, redacted if it looks like a permanent
/// identifier (a run of 14+ digits, bare or after `+CCID:`, `+ICCID:`,
/// `+CIMI:`, `+GSN:` or `+CGSN:`), never expected from the commands sent
/// here.
struct Shown<'a>(&'a str);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let line = self.0.trim();
        let value = ["+CCID:", "+ICCID:", "+CIMI:", "+GSN:", "+CGSN:"]
            .into_iter()
            .find_map(|prefix| line.strip_prefix(prefix))
            .unwrap_or(line)
            .trim()
            .trim_matches('"');
        let digits = value.bytes().filter(u8::is_ascii_digit).count();
        if digits >= IDENTIFIER_MIN_DIGITS && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return write!(f, "<redacted: {digits}-digit identifier>");
        }
        f.write_str(self.0)
    }
}

/// The bring-up registers, raw.
struct RawRegisters<'a>(&'a BringupReadback);

impl fmt::Display for RawRegisters<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, (register, value)) in self.0.values().enumerate() {
            if index > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{register:?}[{:#04x}]={value:#04x}", register.addr())?;
        }
        Ok(())
    }
}

/// The bring-up registers, decoded.
struct DecodedRegisters<'a>(&'a BringupReadback);

impl fmt::Display for DecodedRegisters<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let r = self.0;
        let on = |rail| u8::from(r.rail_enabled(rail));
        let mv = |rail| Millivolts(r.rail_millivolts(rail));
        write!(
            f,
            "DC1_en={} DC3_en={} DC3={} BLDO1_en={} BLDO1={} BLDO2_en={} BLDO2={} ALDO3_en={} \
             ALDO3={} TS_adc_en={} VBAT_adc_en={} TS_pin_ctrl={:#04x}",
            u8::from(r.dc1_enabled()),
            on(ControllableRail::Dc3),
            mv(ControllableRail::Dc3),
            on(ControllableRail::Bldo1),
            mv(ControllableRail::Bldo1),
            on(ControllableRail::Bldo2),
            mv(ControllableRail::Bldo2),
            on(ControllableRail::Aldo3),
            mv(ControllableRail::Aldo3),
            u8::from(r.ts_measurement_enabled()),
            u8::from(r.battery_voltage_measurement_enabled()),
            r.ts_pin_ctrl(),
        )
    }
}

/// A decoded voltage, or the reserved code.
struct Millivolts(Option<u16>);

impl fmt::Display for Millivolts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(mv) => write!(f, "{mv}mV"),
            None => f.write_str("reserved"),
        }
    }
}

/// Signal strength from `+CSQ`.
struct Dbm(Option<i16>);

impl fmt::Display for Dbm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(dbm) => write!(f, "{dbm} dBm"),
            None => f.write_str("unknown"),
        }
    }
}

/// An optional number, `-` when absent.
struct OptDisplay<T>(Option<T>);

impl<T: fmt::Display> fmt::Display for OptDisplay<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Some(value) => value.fmt(f),
            None => f.write_str("-"),
        }
    }
}

/// The fields of a `+CGNSINF` line worth watching live. Satellites, HDOP
/// and HPA come from the driver's `parse_cgnsinf`, which handles both
/// layouts (18 fields on a real SIM7080G, 21 in the full layout).
struct GnssSummary {
    run: bool,
    fix: bool,
    in_view: Option<u8>,
    /// Always `-` on a real SIM7080G: its 18-field layout reserves field 15.
    used: Option<u8>,
    hdop: Option<f32>,
    /// Horizontal position accuracy in metres, the value the fix gates use
    /// (field 16 of an 18-field line, field 19 of a full one).
    hpa: Option<f32>,
    /// Field 18, C/N0 max in dB-Hz (not decoded by the driver's parser).
    /// Only lines with at least 19 fields (the full layout) have it:
    /// `nth(18)` is `None` on the 18-field lines of a real SIM7080G, which
    /// therefore always log `cn0_max=-`.
    cn0_max: Option<u8>,
}

impl GnssSummary {
    fn of(line: &str) -> Self {
        let rest = line.trim().strip_prefix("+CGNSINF:").unwrap_or_default();
        let mut fields = rest.split(',').map(str::trim);
        let run = fields.next() == Some("1");
        let fix = fields.next() == Some("1");
        let cn0_max = rest
            .split(',')
            .nth(18)
            .and_then(|field| field.trim().parse().ok());
        let sample = parse_cgnsinf(line).ok();
        Self {
            run,
            fix,
            in_view: sample.and_then(|sample| sample.satellites_in_view),
            used: sample.and_then(|sample| sample.satellites_used),
            hdop: sample.and_then(|sample| sample.hdop),
            hpa: sample.and_then(|sample| sample.hpa_m),
            cn0_max,
        }
    }
}

impl fmt::Display for GnssSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "run={} fix={} in_view={} used={} hdop=",
            u8::from(self.run),
            u8::from(self.fix),
            OptDisplay(self.in_view),
            OptDisplay(self.used),
        )?;
        match self.hdop {
            Some(hdop) => write!(f, "{hdop:.1}")?,
            None => f.write_str("-")?,
        }
        match self.hpa {
            Some(hpa) => write!(f, " hpa={hpa:.1}m")?,
            None => f.write_str(" hpa=-")?,
        }
        write!(f, " cn0_max={} dB-Hz", OptDisplay(self.cn0_max))
    }
}

// ---------------------------------------------------------------------------
// Neighbor cell survey
// ---------------------------------------------------------------------------

/// `bench-ceng-survey`: Experiment A of `research/hybrid-positioning.md`
/// (section 7). Does the modem report neighbor cells on this network?
///
/// The raw `+CENG`, `+CPSI` and `+CEREG` lines name the serving cell, which
/// is a coarse position: redact them before publishing a log.
#[cfg(feature = "bench-ceng-survey")]
mod ceng_survey {
    use core::fmt;

    use arrayvec::{ArrayString, ArrayVec};
    use embassy_time::{Duration, Instant};
    use log::{error, info, warn};
    use sim7080g::cell::{parse_ceng_header, parse_ceng_neighbor, parse_ceng_serving};
    use sim7080g::{CellRat, FinalResult, Info, LineOrigin};

    use super::{
        COMMAND_TIMEOUT, Dbm, Link, OptDisplay, Outcome, Shown, ms_since, section, show_line,
    };

    /// `AT+CENG?` reads per survey.
    const POLLS: usize = 30;

    /// Interval between two reads.
    const POLL_INTERVAL: Duration = Duration::from_secs(2);

    /// The first polls, which also read `AT+CPSI?` and `AT+CEREG?`: `+CPSI`
    /// takes about 3 s to settle. The last poll reads them again.
    const SETTLING_POLLS: usize = 3;

    /// Prefix of every line of the answer.
    const CENG_PREFIX: &str = "+CENG:";

    /// Room for one answer: the header, the serving cell (about 70 bytes)
    /// and six neighbors (about 40 bytes each), with a wide margin.
    const REPORT_LEN: usize = 768;

    /// Engineering mode on, the polls, engineering mode off, the summary.
    /// The modem must be registered. Every wait feeds both watchdog layers
    /// ([`Link::listen_until`], [`Link::transact`]).
    pub(super) async fn run(link: &mut Link<'_, '_, '_>) {
        section("Experiment A: AT+CENG=1,1 survey (30 x 2 s)");
        info!(
            "bench-ceng-survey: the +CENG, +CPSI and +CEREG lines name the serving cell (a coarse \
             position): redact them before publishing this log"
        );
        let mut neighbors = ArrayVec::<u8, POLLS>::new();
        let mut cell_nums = ArrayVec::<u8, POLLS>::new();
        let enabled = link.exec("AT+CENG=1,1", COMMAND_TIMEOUT).await.is_ok();
        if enabled {
            let started = Instant::now();
            let mut next_poll = started;
            for poll in 1..=POLLS {
                link.listen_until(next_poll, &mut |_| false).await;
                if let Some((cell_num, count)) = read_cells(link, poll, started).await {
                    // Never full: one of each per poll.
                    let _ = cell_nums.try_push(cell_num);
                    let _ = neighbors.try_push(count);
                }
                if poll <= SETTLING_POLLS || poll == POLLS {
                    let _ = link.exec("AT+CPSI?", COMMAND_TIMEOUT).await;
                    let _ = link.exec("AT+CEREG?", COMMAND_TIMEOUT).await;
                }
                // A read that timed out delays the next ones; it does not
                // bunch them up.
                next_poll = (next_poll + POLL_INTERVAL).max(Instant::now());
            }
        }
        // Even if switching it on failed: a lost `OK` may have left it on.
        let _ = link.exec("AT+CENG=0", COMMAND_TIMEOUT).await;
        if !enabled {
            error!("bench-ceng-survey: AT+CENG=1,1 failed: no survey");
            return;
        }
        let answered = neighbors.len();
        let neighbors = Spread::of(&mut neighbors);
        let cell_nums = Spread::of(&mut cell_nums);
        info!(
            "bench-ceng-survey: polls={POLLS} min_neighbors={} median_neighbors={} \
             max_neighbors={} min_cell_num={} max_cell_num={} answered={answered}",
            OptDisplay(neighbors.map(|spread| spread.min)),
            OptDisplay(neighbors.map(|spread| spread.median)),
            OptDisplay(neighbors.map(|spread| spread.max)),
            OptDisplay(cell_nums.map(|spread| spread.min)),
            OptDisplay(cell_nums.map(|spread| spread.max)),
        );
    }

    /// One `AT+CENG?`, logged raw and summarised. Returns `<cell num>` and
    /// the neighbors parsed, or `None` if the modem did not answer it.
    async fn read_cells(
        link: &mut Link<'_, '_, '_>,
        poll: usize,
        started: Instant,
    ) -> Option<(u8, u8)> {
        let mut report = Report::default();
        link.drain().await;
        let t = ms_since(started);
        let asked = Instant::now();
        // The answer is logged once it is complete. Logging blocks and the
        // UART FIFO holds 11 ms of input: logging line by line could lose
        // the very neighbors this counts.
        link.at.set_tap(Some(show_other_line));
        let result = link
            .transact(
                "AT+CENG?",
                COMMAND_TIMEOUT,
                Info::Prefixed(CENG_PREFIX),
                &mut |line| report.take(line),
            )
            .await;
        link.at.set_tap(Some(show_line));
        let elapsed = ms_since(asked);

        for line in report.raw.lines() {
            info!("ceng #{poll}/{POLLS}: {}", Shown(line));
        }
        info!(
            "ceng #{poll}/{POLLS} t={t}ms: cell_num={} neighbors={} serving_rsrp={} ({elapsed} \
             ms): {}",
            OptDisplay(report.cell_num),
            report.neighbors,
            Dbm(report.serving_rsrp),
            Outcome(result)
        );
        // `<cell num>` counts the serving cell too.
        let expected = report.cell_num.map(|cells| cells.saturating_sub(1));
        if report.unparsed > 0 || expected.is_some_and(|expected| expected != report.neighbors) {
            warn!(
                "ceng #{poll}/{POLLS}: cell_num={} but {} neighbor(s) parsed, {} line(s) not \
                 understood: check the raw lines",
                OptDisplay(report.cell_num),
                report.neighbors,
                report.unparsed
            );
        }
        result.ok()?;
        Some((report.cell_num?, report.neighbors))
    }

    /// The [`sim7080g::LineTap`] of an `AT+CENG?`: everything but its answer
    /// and its final result, which [`read_cells`] logs.
    fn show_other_line(origin: LineOrigin, line: &str) {
        if FinalResult::parse(line).is_none() && !line.starts_with(CENG_PREFIX) {
            show_line(origin, line);
        }
    }

    /// The lines of one `AT+CENG?` answer.
    #[derive(Default)]
    struct Report {
        /// The lines as received, each ended by `\n`.
        raw: ArrayString<REPORT_LEN>,
        /// `<cell num>`: 0 for `NO SERVICE`.
        cell_num: Option<u8>,
        rat: Option<CellRat>,
        serving_rsrp: Option<i16>,
        /// Neighbor lines the driver's parser accepts.
        neighbors: u8,
        /// Lines that are neither the header nor a cell it accepts.
        unparsed: u8,
    }

    impl Report {
        fn take(&mut self, line: &str) {
            // A line that does not fit is still counted below.
            if self.raw.remaining_capacity() > line.len() {
                self.raw.push_str(line);
                self.raw.push('\n');
            }
            let rest = line.strip_prefix(CENG_PREFIX).unwrap_or(line).trim();
            // Only the cells are quoted.
            if !rest.contains('"') {
                self.cell_num = rest
                    .split(',')
                    .nth(2)
                    .and_then(|cells| cells.trim().parse().ok());
                self.rat = parse_ceng_header(rest).map(|(_, rat)| rat);
            } else if parse_ceng_neighbor(rest).is_some() {
                self.neighbors = self.neighbors.saturating_add(1);
            } else if let Some(cell) = self.rat.and_then(|rat| parse_ceng_serving(rest, rat)) {
                self.serving_rsrp = cell.signal().rsrp();
            } else {
                self.unparsed = self.unparsed.saturating_add(1);
            }
        }
    }

    /// Minimum, median and maximum of one number over the answered polls.
    #[derive(Clone, Copy)]
    struct Spread {
        min: u8,
        median: Median,
        max: u8,
    }

    impl Spread {
        /// Sorts `samples`. `None` without any.
        fn of(samples: &mut [u8]) -> Option<Self> {
            samples.sort_unstable();
            let upper = samples.len() / 2;
            let lower = samples.len().checked_sub(1)? / 2;
            Some(Self {
                min: *samples.first()?,
                median: Median {
                    twice: u16::from(*samples.get(lower)?) + u16::from(*samples.get(upper)?),
                },
                max: *samples.last()?,
            })
        }
    }

    /// A median: the mean of the two middle samples when their number is
    /// even, so it may end in `.5`.
    #[derive(Clone, Copy)]
    struct Median {
        twice: u16,
    }

    impl fmt::Display for Median {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let half = if self.twice % 2 == 1 { ".5" } else { "" };
            write!(f, "{}{half}", self.twice / 2)
        }
    }
}
