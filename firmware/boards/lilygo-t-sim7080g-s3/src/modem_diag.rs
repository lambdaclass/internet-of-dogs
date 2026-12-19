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
//!    then the driver's PWRKEY pulse (`sim7080g::ModemConfig::DEFAULT`)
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
//! 5. **GNSS:** a read-only engine status first: the modem's clock
//!    (`AT+CCLK?`) and network time sync (`AT+CLTS?`), `AT+CGNSMOD=?`,
//!    `AT+CGNSMOD?`, `AT+CGNSXTRA?` and the XTRA file's status
//!    (`AT+CGNSXTRA`). Then the driver's constellation preference as
//!    `start_gnss` applies it (`AT+CGNSMOD=1,1,0,0,0`, only if the modem
//!    tracks fewer constellations) and the resulting `AT+CGNSMOD?`. Then
//!    `BLDO2` on and `AT+CGNSPWR=1`. If the XTRA status was the stalled
//!    `+CGNSXTRA: -2`, `AT+CGNSCOLD` follows at once, the automatic
//!    recovery `start_gnss` also makes. Then `AT+CGNSINF` every
//!    [`GNSS_POLL`] for up to [`GNSS_WINDOW`], each line logged with its
//!    elapsed time. After the first fix come [`GNSS_CONFIRM_SAMPLES`] more
//!    samples, then `AT+CGNSPWR=0`, `BLDO2` off, and the XTRA file's status
//!    again, which shows whether a cold start cleared the stall.
//! 6. **Power-off:** `AT+CPOWD=1`, a bounded wait for `NORMAL POWER DOWN`,
//!    then `BLDO2`, PWRKEY and `DC3` off, and a final PMU readback.
//!
//! XTRA is otherwise only read. The diagnostic sends no XTRA download or
//! load (`AT+HTTPTOFS`, `AT+CGNSCPY`), no `AT+CGNSXTRA=1`, and no
//! `AT+CLTS=1`. On firmware `1951B17SIM7080`, a download and `AT+CGNSCPY`
//! left the engine at `+CGNSXTRA: -2` with 0 satellites in view outdoors,
//! and `AT+CGNSXTRA=1` was always refused (see
//! `research/hardware-research.md`, section 5). A diagnostic run must not
//! put the engine in that state. A board already in it gets the same
//! automatic recovery as the driver: `AT+CGNSCOLD` right after
//! `AT+CGNSPWR=1`, sent only when `AT+CGNSXTRA` answered the lone `-2`
//! before GNSS. Any other answer (no file, a valid, expired or undated
//! file) sends no `AT+CGNSCOLD`.
//!
//! Every AT exchange is logged: `AT> <command>`, one `AT< <line>` per
//! response line, then `AT> <command> (<ms> ms): <result>`. Lines that
//! arrive between commands are logged as `URC< <line>`.
//!
//! # Rules
//!
//! - **Watchdogs:** both layers ([`AttendedWatchdogs`]) are fed at least
//!   every [`READ_SLICE`] during every wait, so neither the phase watchdog
//!   nor the 300 s wake ceiling cuts the diagnostic short.
//! - **No identifiers:** `AT+GSN`, `AT+CCID` and `AT+CIMI` are never sent,
//!   the bearer token is never touched, and any line that still looks like
//!   an IMEI, ICCID or IMSI is redacted before it is logged.
//! - **No allocation, no panics:** fixed buffers, `get` instead of
//!   indexing, every wait bounded.

use core::fmt::{self, Write as _};

use axp2101::{BringupReadback, ControllableRail};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use log::{error, info, warn};
use sim7080g::at::{FinalResult, check_quoted_arg};
use sim7080g::cellular::{MAX_APN_LEN, parse_csq};
use sim7080g::gnss::{
    GnssConstellations, XtraStatus, is_cgnsxtra_stalled, parse_cgnsmod, parse_cgnsxtra,
};
use sim7080g::{ModemConfig, ModemControl, RegistrationStatus, parse_cgnsinf};

use crate::RailName;
use crate::board;
use crate::modem_hw::{BoardModemControl, ModemPins, ModemUart, PMU_TIMEOUT, SharedPmu};
use crate::provisioning::{Provisioning, ProvisioningSource};
use crate::watchdog::{AttendedWatchdogs, Watchdogs};

/// The production driver's timings: the diagnostic powers the modem the
/// same way the collar does.
const DRIVER: ModemConfig = ModemConfig::DEFAULT;

/// Longest response line kept; longer lines are logged truncated.
const LINE_LEN: usize = 256;

/// Bytes taken from the UART per read.
const RX_CHUNK: usize = 64;

/// Longest single wait on the UART: the watchdogs are fed between slices.
const READ_SLICE: Duration = Duration::from_millis(500);

/// Pause after a UART receive error (keeps a noisy line from spinning).
const RX_ERROR_BACKOFF: Duration = Duration::from_millis(10);

/// Quiet time that ends the drain of late output before each command.
const DRAIN_QUIET: Duration = Duration::from_millis(20);

/// Upper bound for the eight-register PMU readback.
const READBACK_TIMEOUT: Duration = Duration::from_millis(250);

/// Deadline of an ordinary AT command.
const COMMAND_TIMEOUT: Duration = millis(DRIVER.command_timeout_ms);

/// Deadline of one `AT` probe while the modem boots.
const PROBE_TIMEOUT: Duration = millis(DRIVER.probe_timeout_ms);

/// Pause between two failed `AT` probes.
const PROBE_RETRY: Duration = millis(DRIVER.probe_retry_delay_ms);

/// Settle time after switching `DC3` on.
const SUPPLY_SETTLE: Duration = millis(DRIVER.supply_settle_ms);

/// `AT` probes before the PWRKEY pulse: a modem that already runs would be
/// switched *off* by a pulse.
const WARM_PROBES: u8 = 2;

/// Upper bound for the warm probes (they normally take about 1.2 s).
const WARM_PROBE_WINDOW: Duration = Duration::from_secs(5);

/// PWRKEY released before the pulse.
const PWRKEY_RELEASE: Duration = millis(DRIVER.pwrkey_release_ms);

/// PWRKEY asserted (the SIM7080G needs at least 1 s).
const PWRKEY_PULSE: Duration = millis(DRIVER.pwrkey_pulse_ms);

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
const POWER_DOWN_TIMEOUT: Duration = millis(DRIVER.power_down_timeout_ms);

/// Grace period between `NORMAL POWER DOWN` and cutting `DC3`.
const POWER_DOWN_SETTLE: Duration = millis(DRIVER.power_down_settle_ms);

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
    let (uart, mut control) = match modem_pins.attach(pmu, watchdogs) {
        Ok(pair) => pair,
        Err(error) => {
            error!(
                "bench-modem-test: modem UART configuration failed ({error:?}): the modem stays off"
            );
            return;
        }
    };
    let mut link = Link::new(uart, attended);

    if power_on(&mut link, &mut control, pmu).await {
        cellular(&mut link, &apn).await;
        if rf_handover(&mut link).await {
            gnss(&mut link, &mut control, pmu).await;
        }
        power_off(&mut link, &mut control).await;
    } else {
        section("modem power-off (no AT answer)");
        cut_rails(&mut control).await;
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
async fn power_on(
    link: &mut Link<'_, '_, '_>,
    control: &mut BoardModemControl<'_>,
    pmu: &SharedPmu,
) -> bool {
    section("modem power-on");
    // The GNSS antenna stays off until the RF handover.
    if control.set_gnss_antenna_power(false).await.is_err() {
        error!("bench-modem-test: BLDO2 off failed: the modem stays off");
        return false;
    }
    if control.set_modem_power(true).await.is_err() {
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
    if !pulse_pwrkey(link, control).await {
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
async fn pulse_pwrkey(link: &mut Link<'_, '_, '_>, control: &mut BoardModemControl<'_>) -> bool {
    let pulse = async {
        control.set_pwrkey(false).await?;
        link.pause(PWRKEY_RELEASE).await;
        control.set_pwrkey(true).await?;
        link.pause(PWRKEY_PULSE).await;
        control.set_pwrkey(false).await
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
            let _ = control.set_pwrkey(false).await;
            error!("bench-modem-test: PWRKEY pulse failed: {error}");
            false
        }
    }
}

/// Modem identity, SIM, network configuration, registration and, once
/// registered, a PDP activation round trip.
async fn cellular(link: &mut Link<'_, '_, '_>, apn: &DiagApn<'_>) {
    section("cellular / SIM");
    link.exec("ATE0", COMMAND_TIMEOUT).await;
    // Verbose `+CME ERROR` text (e.g. `SIM not inserted`).
    link.exec("AT+CMEE=2", COMMAND_TIMEOUT).await;
    link.exec("AT+CGMM", COMMAND_TIMEOUT).await;
    link.exec("AT+CGMR", COMMAND_TIMEOUT).await;
    let mut cfun = None;
    link.exec_with("AT+CFUN?", COMMAND_TIMEOUT, &mut |line| {
        if let Some(value) = first_field(line, "+CFUN:") {
            cfun = Some(value);
        }
    })
    .await;
    if cfun == Some(0) {
        warn!("bench-modem-test: cellular RF is off at boot (CFUN=0): switching it on");
        link.exec("AT+CFUN=1", CFUN_TIMEOUT).await;
    }

    let sim_ready = wait_sim_ready(link).await;
    link.exec("AT+CNMP=38", COMMAND_TIMEOUT).await;
    link.exec("AT+CMNB=3", COMMAND_TIMEOUT).await;
    link.exec("AT+CEREG=2", COMMAND_TIMEOUT).await;
    link.exec("AT+CBANDCFG?", COMMAND_TIMEOUT).await;
    if !sim_ready {
        error!("bench-modem-test: SIM not ready: registration and PDP test skipped");
        return;
    }

    let registered = wait_registered(link).await;
    link.exec("AT+COPS?", COMMAND_TIMEOUT).await;
    link.exec("AT+CGNAPN", COMMAND_TIMEOUT).await;
    if registered {
        pdp_round_trip(link, apn).await;
    } else {
        warn!("bench-modem-test: not registered: PDP test skipped");
    }
}

/// Polls `AT+CPIN?` until `READY`, logging whatever it answers.
async fn wait_sim_ready(link: &mut Link<'_, '_, '_>) -> bool {
    for attempt in 1..=SIM_READY_ATTEMPTS {
        let mut ready = false;
        link.exec_with("AT+CPIN?", COMMAND_TIMEOUT, &mut |line| {
            if let Some(state) = line.trim().strip_prefix("+CPIN:") {
                ready = state.trim() == "READY";
            }
        })
        .await;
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
    let mut stat: Option<u8> = None;
    let mut poll: u32 = 0;
    loop {
        poll = poll.saturating_add(1);
        link.exec_with("AT+CEREG?", COMMAND_TIMEOUT, &mut |line| {
            if let Some(code) = cereg_stat(line) {
                stat = Some(code);
            }
        })
        .await;
        let mut rssi = None;
        link.exec_with("AT+CSQ", COMMAND_TIMEOUT, &mut |line| {
            if let Some(rest) = line.trim().strip_prefix("+CSQ:") {
                rssi = parse_csq(rest.trim()).flatten();
            }
        })
        .await;
        link.exec("AT+CPSI?", COMMAND_TIMEOUT).await;
        info!(
            "bench-modem-test: registration poll #{poll} t={}s: CEREG stat={} rssi={}",
            ms_since(started) / 1000,
            StatDisplay(stat),
            Dbm(rssi)
        );
        if stat.is_some_and(is_registered) {
            info!(
                "bench-modem-test: REGISTERED ({}) after {} ms",
                StatDisplay(stat),
                ms_since(started)
            );
            return true;
        }
        next_poll += REGISTRATION_POLL;
        if next_poll >= deadline {
            break;
        }
        link.listen_until(next_poll, &mut |line| {
            let code = cereg_stat(line);
            if code.is_some() {
                stat = code;
            }
            code.is_some_and(is_registered)
        })
        .await;
    }
    warn!(
        "bench-modem-test: not registered within {} s (last CEREG stat={})",
        REGISTRATION_WINDOW.as_secs(),
        StatDisplay(stat)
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
    let mut command = CommandBuf::new();
    if write!(command, "AT+CNCFG=0,1,\"{}\"", apn.apn).is_err() {
        error!("bench-modem-test: AT+CNCFG does not fit its buffer: PDP test skipped");
        return;
    }
    if link.exec(command.as_str(), COMMAND_TIMEOUT).await != Status::Ok {
        warn!("bench-modem-test: AT+CNCFG refused: PDP test skipped");
        return;
    }
    let requested = Instant::now();
    if link.exec("AT+CNACT=0,1", COMMAND_TIMEOUT).await == Status::Ok {
        let mut outcome = None;
        link.listen_until(requested + PDP_WINDOW, &mut |line| {
            outcome = pdp_urc(line).or(outcome);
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
    let mut year = None;
    link.exec_with("AT+CCLK?", COMMAND_TIMEOUT, &mut |line| {
        year = year.or_else(|| cclk_year(line));
    })
    .await;
    let mut clts = None;
    link.exec_with("AT+CLTS?", COMMAND_TIMEOUT, &mut |line| {
        clts = clts.or_else(|| first_field(line, "+CLTS:"));
    })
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
    let status = link
        .exec_with("AT+CGNSXTRA", COMMAND_TIMEOUT, &mut |line| {
            if parsed.is_none() && lone.is_none() {
                parsed = parse_cgnsxtra(line);
                if parsed.is_none() {
                    lone = signed_first_field(line, "+CGNSXTRA:");
                    stalled = is_cgnsxtra_stalled(line);
                }
            }
        })
        .await;
    let stalled = stalled && status == Status::Ok;
    let xtra = match status {
        Status::Ok => parsed,
        Status::Error | Status::CmeError => Some(XtraStatus::Missing),
        Status::CmsError | Status::Timeout | Status::Transport => None,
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
             ({status})"
        ),
        (None, None) => warn!("bench-modem-test: XTRA file {when}: unreadable ({status})"),
    }
    stalled
}

/// The automatic recovery from the stalled `+CGNSXTRA: -2`, as
/// `Modem::start_gnss` makes it: `AT+CGNSCOLD` right after `AT+CGNSPWR=1`,
/// which purges the engine's assistance data. Best effort: its result is
/// logged and returned, and tracking goes ahead either way.
async fn xtra_recovery(link: &mut Link<'_, '_, '_>) -> Status {
    warn!(
        "bench-modem-test: automatic recovery triggered: AT+CGNSXTRA answered the stalled -2 \
         before GNSS, so AT+CGNSCOLD now (as start_gnss does) to purge the engine's assistance \
         data; the TTFF below includes the cold start"
    );
    let status = link.exec("AT+CGNSCOLD", COMMAND_TIMEOUT).await;
    if status != Status::Ok {
        warn!("bench-modem-test: AT+CGNSCOLD {status}: tracking goes ahead without the cold start");
    }
    status
}

/// `AT+CGNSMOD?`, logged and parsed.
async fn constellations(link: &mut Link<'_, '_, '_>) -> Option<GnssConstellations> {
    let mut mode = None;
    link.exec_with("AT+CGNSMOD?", COMMAND_TIMEOUT, &mut |line| {
        if mode.is_none() {
            mode = parse_cgnsmod(line);
        }
    })
    .await;
    mode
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
    link.exec("AT+CGNSMOD=?", COMMAND_TIMEOUT).await;
    let before = constellations(link).await;
    link.exec("AT+CGNSXTRA?", COMMAND_TIMEOUT).await;
    let xtra_stalled = xtra_status(link, "before GNSS").await;
    let mut accepted = None;
    for wanted in GnssConstellations::PREFERENCE {
        if let Some(current) = before.filter(|current| current.count() >= wanted.count()) {
            info!(
                "bench-modem-test: AT+CGNSMOD {current} already tracks {} constellation(s): no \
                 write",
                current.count()
            );
            break;
        }
        let mut command = CommandBuf::new();
        if write!(command, "AT+CGNSMOD={wanted}").is_ok()
            && link.exec(command.as_str(), COMMAND_TIMEOUT).await == Status::Ok
        {
            accepted = Some(wanted);
            break;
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
    let off = link.exec("AT+CFUN=0", CFUN_TIMEOUT).await == Status::Ok;
    let mut cfun = None;
    link.exec_with("AT+CFUN?", COMMAND_TIMEOUT, &mut |line| {
        if let Some(value) = first_field(line, "+CFUN:") {
            cfun = Some(value);
        }
    })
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
async fn gnss(link: &mut Link<'_, '_, '_>, control: &mut BoardModemControl<'_>, pmu: &SharedPmu) {
    let xtra_stalled = gnss_engine_setup(link).await;
    section("GNSS");
    if control.set_gnss_antenna_power(true).await.is_err() {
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
    if link.exec("AT+CGNSPWR=1", COMMAND_TIMEOUT).await == Status::Ok {
        // TTFF counts from `AT+CGNSPWR=1`, the cold start included.
        let engine_on = Instant::now();
        if xtra_stalled {
            recovery = Some(xtra_recovery(link).await);
        }
        track(link, engine_on).await;
    } else {
        error!("bench-modem-test: the GNSS engine did not start");
    }
    link.exec("AT+CGNSPWR=0", COMMAND_TIMEOUT).await;
    if control.set_gnss_antenna_power(false).await.is_ok() {
        info!("bench-modem-test: BLDO2 (GNSS antenna) disabled");
    }
    log_rail(pmu, board::power::GNSS_ANTENNA_RAIL).await;
    let still_stalled = xtra_status(link, "after GNSS").await;
    match recovery {
        Some(Status::Ok) if still_stalled => warn!(
            "bench-modem-test: automatic recovery: +CGNSXTRA: -2 survived AT+CGNSCOLD, so \
             start_gnss will cold-start on every wake while it lasts"
        ),
        Some(Status::Ok) => {
            info!("bench-modem-test: automatic recovery: +CGNSXTRA: -2 is gone after AT+CGNSCOLD")
        }
        Some(status) => warn!(
            "bench-modem-test: automatic recovery: AT+CGNSCOLD {status}; XTRA still stalled: \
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
        let status = link
            .exec_quiet("AT+CGNSINF", COMMAND_TIMEOUT, &mut |line| {
                if line.trim_start().starts_with("+CGNSINF:") {
                    let summary = GnssSummary::of(line);
                    fix = summary.fix;
                    max_in_view = max_in_view.max(summary.in_view.unwrap_or(0));
                    if let Some(hpa) = summary.hpa.filter(|_| summary.fix) {
                        best_hpa = Some(best_hpa.map_or(hpa, |best| best.min(hpa)));
                    }
                    info!("gnss t={t}s: {} [{summary}]", Shown::new(line, false));
                } else {
                    info!("AT< {}", Shown::new(line, false));
                }
            })
            .await;
        if status != Status::Ok {
            warn!("gnss t={t}s: AT+CGNSINF {status}");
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
async fn power_off(link: &mut Link<'_, '_, '_>, control: &mut BoardModemControl<'_>) {
    section("modem power-off");
    let requested = Instant::now();
    let mut acknowledged = false;
    // `AT+CPOWD=1` answers `NORMAL POWER DOWN` instead of `OK`.
    if link.send_logged("AT+CPOWD=1").await {
        acknowledged = link
            .listen_until(requested + POWER_DOWN_TIMEOUT, &mut |line| {
                line.contains("NORMAL POWER DOWN")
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
    cut_rails(control).await;
}

/// `BLDO2` off, PWRKEY released, `DC3` off; every step attempted (a PMU
/// failure is logged by the control end).
async fn cut_rails(control: &mut BoardModemControl<'_>) {
    let antenna = control.set_gnss_antenna_power(false).await.is_ok();
    let key = control.set_pwrkey(false).await.is_ok();
    let supply = control.set_modem_power(false).await.is_ok();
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
    let mut active = false;
    link.exec_with("AT+CNACT?", COMMAND_TIMEOUT, &mut |line| {
        if let Some(rest) = line.trim().strip_prefix("+CNACT:") {
            let mut fields = rest.split(',').map(str::trim);
            if fields.next() == Some("0") && fields.next() == Some("1") {
                active = true;
            }
        }
    })
    .await;
    active
}

/// `AT+CNACT=0,0` and the deactivation URC.
async fn close_pdp(link: &mut Link<'_, '_, '_>) {
    let requested = Instant::now();
    if link.exec("AT+CNACT=0,0", COMMAND_TIMEOUT).await == Status::Ok {
        let closed = link
            .listen_until(requested + PDP_DEACTIVATION_WINDOW, &mut |line| {
                pdp_urc(line) == Some(false)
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
        with_timeout(READBACK_TIMEOUT, pmu.read_bringup_registers()).await
    };
    let readback = match result {
        Ok(Ok(readback)) => readback,
        Ok(Err(error)) => {
            error!("bench-modem-test: AXP2101 readback {when} failed: {error}");
            return;
        }
        Err(_) => {
            error!("bench-modem-test: AXP2101 readback {when} timed out");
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
        with_timeout(PMU_TIMEOUT, pmu.rail_enabled(rail)).await
    };
    match result {
        Ok(Ok(enabled)) => info!(
            "bench-modem-test: {} readback: {}",
            RailName(rail),
            if enabled { "enabled" } else { "disabled" }
        ),
        Ok(Err(error)) => warn!(
            "bench-modem-test: {} readback failed: {error}",
            RailName(rail)
        ),
        Err(_) => warn!("bench-modem-test: {} readback timed out", RailName(rail)),
    }
}

// ---------------------------------------------------------------------------
// The raw AT link
// ---------------------------------------------------------------------------

/// How an AT command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    /// `OK`.
    Ok,
    /// `ERROR`.
    Error,
    /// `+CME ERROR: ...` (the text is in the logged line).
    CmeError,
    /// `+CMS ERROR: ...`.
    CmsError,
    /// No final result before the deadline.
    Timeout,
    /// The UART refused to send.
    Transport,
}

impl From<FinalResult> for Status {
    fn from(result: FinalResult) -> Self {
        match result {
            FinalResult::Ok => Self::Ok,
            FinalResult::Error => Self::Error,
            FinalResult::CmeError(_) => Self::CmeError,
            FinalResult::CmsError(_) => Self::CmsError,
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ok => "OK",
            Self::Error => "ERROR",
            Self::CmeError => "+CME ERROR",
            Self::CmsError => "+CMS ERROR",
            Self::Timeout => "timeout",
            Self::Transport => "UART error",
        })
    }
}

/// The modem UART as a line-oriented AT link with fixed buffers. Every wait
/// is cut into [`READ_SLICE`]s, and both watchdog layers are fed between
/// them.
struct Link<'u, 'w, 'a> {
    uart: ModemUart<'u>,
    watchdogs: &'w mut AttendedWatchdogs<'a>,
    rx: [u8; RX_CHUNK],
    rx_len: usize,
    rx_pos: usize,
    line: [u8; LINE_LEN],
    line_len: usize,
    truncated: bool,
    rx_errors: u32,
}

impl<'u, 'w, 'a> Link<'u, 'w, 'a> {
    fn new(uart: ModemUart<'u>, watchdogs: &'w mut AttendedWatchdogs<'a>) -> Self {
        Self {
            uart,
            watchdogs,
            rx: [0; RX_CHUNK],
            rx_len: 0,
            rx_pos: 0,
            line: [0; LINE_LEN],
            line_len: 0,
            truncated: false,
            rx_errors: 0,
        }
    }

    /// Sends `command` and logs every response line until its final result
    /// code or `timeout`.
    async fn exec(&mut self, command: &str, timeout: Duration) -> Status {
        self.transact(command, timeout, true, &mut |_| {}).await
    }

    /// [`Self::exec`], also handing every information line to `on_line`.
    async fn exec_with(
        &mut self,
        command: &str,
        timeout: Duration,
        on_line: &mut dyn FnMut(&str),
    ) -> Status {
        self.transact(command, timeout, true, on_line).await
    }

    /// Sends `command` and hands every information line to `on_line`,
    /// logging nothing itself (for polls the caller summarises).
    async fn exec_quiet(
        &mut self,
        command: &str,
        timeout: Duration,
        on_line: &mut dyn FnMut(&str),
    ) -> Status {
        self.transact(command, timeout, false, on_line).await
    }

    async fn transact(
        &mut self,
        command: &str,
        timeout: Duration,
        verbose: bool,
        on_line: &mut dyn FnMut(&str),
    ) -> Status {
        // Late output of an earlier command or a URC must not be taken for
        // this command's answer.
        self.listen_until(Instant::now() + DRAIN_QUIET, &mut |_| false)
            .await;
        if verbose {
            info!("AT> {command}");
        }
        let started = Instant::now();
        let deadline = started + timeout;
        let status = match self.send(command, deadline).await {
            Err(status) => status,
            Ok(()) => loop {
                if !self.next_line(deadline).await {
                    break Status::Timeout;
                }
                let line = self.line();
                // Command echo (before `ATE0`).
                if line == command {
                    self.clear_line();
                    continue;
                }
                let status = FinalResult::parse(line).map(Status::from);
                if verbose {
                    info!("AT< {}", Shown::new(line, self.truncated));
                }
                if status.is_none() {
                    on_line(line);
                }
                self.clear_line();
                if let Some(status) = status {
                    break status;
                }
            },
        };
        if verbose {
            info!("AT> {command} ({} ms): {status}", ms_since(started));
        }
        status
    }

    /// Sends `command` without waiting for a result, logging it.
    async fn send_logged(&mut self, command: &str) -> bool {
        self.listen_until(Instant::now() + DRAIN_QUIET, &mut |_| false)
            .await;
        info!("AT> {command}");
        match self.send(command, Instant::now() + COMMAND_TIMEOUT).await {
            Ok(()) => true,
            Err(status) => {
                warn!("AT> {command}: {status}");
                false
            }
        }
    }

    /// Writes `command` and the terminating `\r` before `deadline`.
    async fn send(&mut self, command: &str, deadline: Instant) -> Result<(), Status> {
        // A partial line (no terminator yet) is boot noise or a URC
        // fragment: it must not prefix the answer.
        self.clear_line();
        self.watchdogs.feed();
        for part in [command.as_bytes(), b"\r"] {
            let mut rest = part;
            while !rest.is_empty() {
                let now = Instant::now();
                if now >= deadline {
                    return Err(Status::Timeout);
                }
                let remaining = deadline.saturating_duration_since(now);
                match with_timeout(remaining, self.uart.write_async(rest)).await {
                    Ok(Ok(0)) => Timer::after(Duration::from_millis(1)).await,
                    Ok(Ok(written)) => rest = rest.get(written..).unwrap_or(&[]),
                    Ok(Err(error)) => {
                        warn!("bench-modem-test: UART transmit error: {error:?}");
                        return Err(Status::Transport);
                    }
                    Err(_) => return Err(Status::Timeout),
                }
            }
        }
        Ok(())
    }

    /// `AT` until `OK`: at most `attempts` probes, none started after
    /// `window`. Lines that arrive meanwhile (boot URCs such as `RDY`) are
    /// logged.
    async fn probe(&mut self, attempts: u8, window: Duration) -> bool {
        let deadline = Instant::now() + window;
        let mut attempt: u8 = 0;
        loop {
            attempt = attempt.saturating_add(1);
            let status = self
                .exec_quiet("AT", PROBE_TIMEOUT, &mut |line| {
                    info!("AT< {}", Shown::new(line, false));
                })
                .await;
            if status == Status::Ok {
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

    /// Logs whatever the modem sends until `deadline` (`URC< `), handing
    /// each line to `stop`; returns `true` as soon as `stop` does.
    async fn listen_until(
        &mut self,
        deadline: Instant,
        stop: &mut dyn FnMut(&str) -> bool,
    ) -> bool {
        while self.next_line(deadline).await {
            let line = self.line();
            info!("URC< {}", Shown::new(line, self.truncated));
            let done = stop(line);
            self.clear_line();
            if done {
                return true;
            }
        }
        false
    }

    /// Waits for the next non-empty line until `deadline`; `true` once one
    /// is in [`Self::line`].
    async fn next_line(&mut self, deadline: Instant) -> bool {
        loop {
            if self.take_buffered_line() {
                return true;
            }
            self.watchdogs.feed();
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let slice = deadline.saturating_duration_since(now).min(READ_SLICE);
            match with_timeout(slice, self.uart.read_async(&mut self.rx)).await {
                // Not expected (the read waits for a byte); never spin on it.
                Ok(Ok(0)) => Timer::after(Duration::from_millis(1)).await,
                Ok(Ok(len)) => {
                    self.rx_len = len.min(RX_CHUNK);
                    self.rx_pos = 0;
                }
                Ok(Err(error)) => {
                    self.rx_errors = self.rx_errors.saturating_add(1);
                    // Logged at 1, 2, 4, 8, ... so a noisy line stays readable.
                    if self.rx_errors.is_power_of_two() {
                        warn!(
                            "bench-modem-test: UART receive error #{}: {error:?}",
                            self.rx_errors
                        );
                    }
                    self.clear_line();
                    Timer::after(RX_ERROR_BACKOFF).await;
                }
                Err(_) => {}
            }
        }
    }

    /// Moves buffered bytes into the line until a terminator ends a
    /// non-empty line (`true`). Keeps printable ASCII only: boot garbage
    /// and NUL bytes are dropped, so the line is always valid UTF-8.
    fn take_buffered_line(&mut self) -> bool {
        while self.rx_pos < self.rx_len {
            let Some(&byte) = self.rx.get(self.rx_pos) else {
                break;
            };
            self.rx_pos += 1;
            match byte {
                // A terminator ends a non-empty line; blank lines are skipped.
                b'\r' | b'\n' if self.line_len > 0 => return true,
                0x20..=0x7E => match self.line.get_mut(self.line_len) {
                    Some(slot) => {
                        *slot = byte;
                        self.line_len += 1;
                    }
                    None => self.truncated = true,
                },
                _ => {}
            }
        }
        self.rx_pos = 0;
        self.rx_len = 0;
        false
    }

    fn line(&self) -> &str {
        self.line
            .get(..self.line_len)
            .and_then(|bytes| core::str::from_utf8(bytes).ok())
            .unwrap_or("")
    }

    fn clear_line(&mut self) {
        self.line_len = 0;
        self.truncated = false;
    }
}

/// A fixed-size AT command line.
struct CommandBuf {
    bytes: [u8; COMMAND_LEN],
    len: usize,
}

impl CommandBuf {
    const fn new() -> Self {
        Self {
            bytes: [0; COMMAND_LEN],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        self.bytes
            .get(..self.len)
            .and_then(|bytes| core::str::from_utf8(bytes).ok())
            .unwrap_or("")
    }
}

impl fmt::Write for CommandBuf {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len.checked_add(s.len()).ok_or(fmt::Error)?;
        let slot = self.bytes.get_mut(self.len..end).ok_or(fmt::Error)?;
        slot.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// The registration `<stat>` of a `+CEREG` line: the second field of the
/// `AT+CEREG?` answer (`<n>,<stat>[,...]`), or the first field of a URC
/// (`<stat>[,"<tac>",...]`).
fn cereg_stat(line: &str) -> Option<u8> {
    let rest = line.trim().strip_prefix("+CEREG:")?;
    let mut fields = rest.split(',').map(str::trim);
    let first = fields.next()?;
    match fields.next() {
        Some(second) if !second.is_empty() && second.bytes().all(|b| b.is_ascii_digit()) => {
            second.parse().ok()
        }
        _ => first.parse().ok(),
    }
}

/// Home (`1`) or roaming (`5`).
fn is_registered(stat: u8) -> bool {
    RegistrationStatus::from_code(stat).is_registered()
}

/// `+APP PDP: 0,ACTIVE` (`true`) or `+APP PDP: 0,DEACTIVE` (`false`).
fn pdp_urc(line: &str) -> Option<bool> {
    let rest = line.trim().strip_prefix("+APP PDP:")?;
    let (context, state) = rest.split_once(',')?;
    if context.trim() != "0" {
        return None;
    }
    match state.trim() {
        "ACTIVE" => Some(true),
        "DEACTIVE" => Some(false),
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

const fn ok_or_failed(ok: bool) -> &'static str {
    if ok { "ok" } else { "FAILED" }
}

/// A modem line for the log, redacted if it looks like a permanent
/// identifier (a run of 14+ digits, bare or after `+CCID:`, `+ICCID:`,
/// `+CIMI:`, `+GSN:` or `+CGSN:`), never expected from the commands sent
/// here.
struct Shown<'a> {
    line: &'a str,
    truncated: bool,
}

impl<'a> Shown<'a> {
    const fn new(line: &'a str, truncated: bool) -> Self {
        Self { line, truncated }
    }
}

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let line = self.line.trim();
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
        f.write_str(self.line)?;
        if self.truncated {
            f.write_str(" [truncated]")?;
        }
        Ok(())
    }
}

/// The bring-up registers, raw.
struct RawRegisters<'a>(&'a BringupReadback);

impl fmt::Display for RawRegisters<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, (register, value)) in self.0.values().into_iter().enumerate() {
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
            r.ts_pin_ctrl,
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

/// A `+CEREG` stat with its meaning.
struct StatDisplay(Option<u8>);

impl fmt::Display for StatDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(code) => write!(f, "{code} ({:?})", RegistrationStatus::from_code(code)),
            None => f.write_str("-"),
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
