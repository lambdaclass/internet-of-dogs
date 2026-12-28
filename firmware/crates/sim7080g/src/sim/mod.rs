//! Deterministic in-memory SIM7080G (feature `sim`).
//!
//! [`SimModem`] answers the AT command set used by this driver, models
//! `DC3`, `BLDO2` and PWRKEY timing on a virtual clock, and injects faults:
//! hung firmware, per-command `ERROR` / `+CME ERROR` / silence / overlong
//! lines, byte-at-a-time reads, boot garbage, interleaved URCs, slow network
//! registration, a signal strength not known yet right after registration
//! (`+CSQ: 99,99`), a missing SIM and a PDP drop mid-request. It keeps the GNSS
//! engine's constellation setting (`AT+CGNSMOD`, refusing more extra
//! constellations than configured) and its XTRA state (`AT+CGNSXTRA`, and
//! the stalled `+CGNSXTRA: -2` of firmware `1951B17SIM7080`, which outlives
//! `AT+CGNSCOLD` and power cycles). It reports a serving cell and neighbors
//! (`AT+CENG`, `AT+CPSI?`) when configured, and `NO SERVICE` otherwise.
//! `GET` requests
//! serve a configurable status and body ([`SimBody`]: fixed bytes, or a
//! generated binary ESP app image of any length that never sits in RAM),
//! with a PDP drop part-way through the download or a corrupted byte on
//! demand.
//!
//! Cellular RF (`AT+CFUN`) is modelled like a real SIM7080G
//! (`1951B17SIM7080`): the modem boots at `+CFUN: 1`; `AT+CFUN=0` powers
//! the SIM down (`+CPIN: NOT READY` before `OK`) and drops registration and
//! any PDP context; `AT+CFUN=1` powers it up again, after an optional
//! re-initialisation delay ([`SimConfig::sim_reinit_ms`]). LTE and GNSS
//! share one RF front end, so while cellular RF is on, a running GNSS engine
//! never gets a fix ([`SimStats::starved_gnss_polls`]).
//!
//! The modem behind the UART is split by AT command family: `core` (lines,
//! power, faults, the basic commands), `gnss`, `cellular` and `http` (with
//! the certificate store).
//!
//! It powers the driver's host tests, `tools/host-sim`, and the on-target
//! self-test (which proves that the whole driver links and runs on the
//! Xtensa target without touching the real modem). It is `no_std`,
//! allocation-free and panic-free like the rest of the crate.
//!
//! Timing: [`SimControl`] implements [`AsyncTimeout`] by polling the future
//! once. The simulated modem answers synchronously when a command is
//! written, so a future that is still pending is waiting for bytes that will
//! never come: it times out immediately and the virtual clock advances by
//! the deadline. Delays advance the virtual clock without sleeping.

mod cellular;
mod core;
mod gnss;
mod http;

// `::core`: `core` alone would also name the module above.
use ::core::cell::RefCell;
use ::core::fmt;
use ::core::future::{Future, poll_fn};
use ::core::pin::pin;
use ::core::task::Poll;

use embedded_io_async::{ErrorKind, ErrorType, Read, Write};

use self::core::SimCore;
#[cfg(test)]
pub(crate) use self::gnss::ENGINE_OFF_CGNSINF;
pub use self::gnss::{NO_FIX_CGNSINF, SAMPLE_CGNSINF, SimXtraFile};
pub use self::http::{SIM_IMAGE_MAGIC, SimBody, sim_image_byte};
use crate::gnss::GnssConstellations;
use crate::platform::{AsyncTimeout, ModemControl, TimedOut};

/// Bytes the simulated modem can have queued for the host.
pub const SIM_RX_CAPACITY: usize = 1536;
/// Largest HTTP body the simulated modem captures.
pub const SIM_BODY_CAPACITY: usize = 1024;
/// Bytes of command transcript kept (later commands are not recorded).
pub const SIM_TRANSCRIPT_CAPACITY: usize = 2048;
/// Largest response body [`SimModem::set_http_response`] accepts.
pub const SIM_RESPONSE_CAPACITY: usize = 8192;
/// Longest `+CGNSINF` body [`SimModem::set_gnss_report`] accepts.
pub const SIM_GNSS_REPORT_CAPACITY: usize = 160;

/// How a faulted command answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SimReply<'a> {
    /// `ERROR`.
    Error,
    /// `+CME ERROR: <code>`.
    Cme(u16),
    /// Nothing at all (the command times out).
    Silent,
    /// A 600-byte line, then `OK`.
    LongLine,
    /// This information line, then `OK` (e.g. `+CGNSXTRA: -2`).
    Answer(&'a str),
    /// `NORMAL POWER DOWN` instead of an answer: the modem switches off.
    PowerDown,
}

/// Hung-firmware fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hang {
    /// Healthy.
    None,
    /// Ignores the UART until a PWRKEY pulse reboots it.
    UntilPwrkey,
    /// Ignores the UART and PWRKEY until `DC3` is cycled.
    UntilPowerCycle,
    /// Never answers, even after a power cycle.
    Forever,
}

/// Behaviour and canned data of the simulated modem.
#[derive(Clone, Copy, Debug)]
pub struct SimConfig<'a> {
    /// Most bytes returned per `read()` (1: byte at a time).
    pub max_read_chunk: usize,
    /// Emit `\0`, non-ASCII garbage and `RDY` at boot.
    pub boot_garbage: bool,
    /// The modem is already running (MCU reset with `DC3` on).
    pub start_running: bool,
    /// Hung-firmware fault (see [`SimModem::set_hang`]).
    pub hang: Hang,
    /// Commands (by prefix) that fail, and how.
    pub faults: &'a [(&'a str, SimReply<'a>)],
    /// A URC line emitted before every final result code.
    pub interleave_urc: Option<&'a str>,
    /// `AT+CPIN?` answers `READY` (otherwise `+CME ERROR: 10`).
    pub sim_ready: bool,
    /// After `AT+CFUN=1` switches cellular RF back on from `+CFUN: 0`, the
    /// SIM re-initialises for this many virtual milliseconds. Meanwhile
    /// `AT+CPIN?` answers, in turn, `+CME ERROR: 14` (SIM busy),
    /// `+CPIN: NOT READY` and `+CME ERROR: 10`. `0`: ready at once.
    pub sim_reinit_ms: u32,
    /// `AT+CEREG?` polls answering "searching" before registration.
    pub registration_polls: u32,
    /// Final `+CEREG` stat (1 home, 5 roaming, 3 denied).
    pub registration_stat: u8,
    /// `+CSQ` rssi code.
    pub csq: u8,
    /// `AT+CSQ` queries answering `+CSQ: 99,99` (signal not known yet)
    /// before [`Self::csq`], counted from each boot and each
    /// `AT+CFUN=0`. Models a fast warm attach on `1951B17SIM7080`, which
    /// answered `99,99` right after registering. `0`: known at once.
    pub csq_unknown_polls: u32,
    /// The lines of `AT+CENG?` (after `+CENG: `), header included, in
    /// engineering mode with cellular RF on. `None`:
    /// `+CENG: 1,1,0,NO SERVICE`.
    pub cell_ceng: Option<&'a [&'a str]>,
    /// Lines that replace [`Self::cell_ceng`] once engineering mode has been
    /// on for that many virtual milliseconds, in rising order: neighbors
    /// that show up one at a time. Empty: they never change.
    pub cell_ceng_later: &'a [(u32, &'a [&'a str])],
    /// The line of `AT+CPSI?` (after `+CPSI: `) with cellular RF on. `None`:
    /// `+CPSI: NO SERVICE,Online`.
    pub cell_cpsi: Option<&'a str>,
    /// How many `AT+CENG?` queries, and how many `AT+CPSI?` ones, answer
    /// `NO SERVICE` before the lines above, counted from each boot and each
    /// `AT+CFUN=0`. `0`: known at once.
    pub cell_unknown_polls: u32,
    /// `+CGNSINF` bodies returned in turn once GNSS runs with the antenna
    /// powered and cellular RF off (`AT+CFUN=0`); the last one repeats.
    pub gnss_reports: &'a [&'a str],
    /// Status of every HTTP request (unless [`SimModem::set_http_response`]
    /// overrides it).
    pub http_status: u16,
    /// Body of every HTTP response (unless overridden likewise).
    pub http_body: &'a [u8],
    /// `AT+SHREQ` drops the PDP context instead of answering.
    pub drop_pdp_on_request: bool,
    /// Status of every `GET` request.
    pub http_get_status: u16,
    /// Body of every `GET` response.
    pub http_get_body: SimBody<'a>,
    /// The first `AT+SHREAD` of a `GET` body whose range covers this
    /// offset drops the PDP context (`+APP PDP: 0,DEACTIVE`, then `ERROR`)
    /// instead of answering. One-shot: cleared when it fires.
    pub get_drop_pdp_at: Option<u32>,
    /// The `GET` body byte at this offset is served with its low bit
    /// flipped (a download corrupted in transit), every time.
    pub get_corrupt_at: Option<u32>,
    /// `AT+SHREAD` sends its data block before `OK`.
    pub shread_before_ok: bool,
    /// Switching the GNSS antenna rail fails (PMU I2C error).
    pub antenna_control_fails: bool,
    /// The constellations `AT+CGNSMOD?` reports at first. The setting then
    /// survives reboots and power cycles, like the modem's NVRAM.
    pub gnss_constellations: GnssConstellations,
    /// The most of GLONASS, BeiDou, Galileo and QZSS that `AT+CGNSMOD=`
    /// accepts at once; a write with more answers `+CME ERROR: 3`
    /// (operation not allowed). The SIM7080 manual V1.02 allows 1, and so
    /// does firmware `1951B17SIM7080`.
    pub gnss_max_extra_constellations: u8,
    /// The XTRA file the GNSS engine holds at first; without one,
    /// `AT+CGNSXTRA` answers `ERROR`.
    pub xtra_file: Option<SimXtraFile>,
    /// The GNSS engine starts in the state firmware `1951B17SIM7080`
    /// reached after `AT+CGNSCPY`: `AT+CGNSXTRA` answers a lone
    /// `+CGNSXTRA: -2` instead of a validity line or `ERROR`. The state
    /// never ends: on hardware it survived `AT+CGNSCOLD` and an `AT+CPOWD=1`
    /// power cycle (`docs/hardware-modem-upload-log.md`).
    pub xtra_stalled: bool,
}

impl SimConfig<'_> {
    /// A healthy modem with a registered SIM, a good GNSS fix and a backend
    /// answering `201 Created`.
    pub const DEFAULT: Self = Self {
        max_read_chunk: 64,
        boot_garbage: false,
        start_running: false,
        hang: Hang::None,
        faults: &[],
        interleave_urc: None,
        sim_ready: true,
        sim_reinit_ms: 0,
        registration_polls: 1,
        registration_stat: 1,
        csq: 20,
        csq_unknown_polls: 0,
        cell_ceng: None,
        cell_ceng_later: &[],
        cell_cpsi: None,
        cell_unknown_polls: 0,
        gnss_reports: &[SAMPLE_CGNSINF],
        http_status: 201,
        http_body: b"{\"status\":\"stored\"}",
        drop_pdp_on_request: false,
        http_get_status: 200,
        http_get_body: SimBody::Image {
            len: 1_500,
            seed: 1,
        },
        get_drop_pdp_at: None,
        get_corrupt_at: None,
        shread_before_ok: false,
        antenna_control_fails: false,
        gnss_constellations: GnssConstellations::GPS_GLONASS,
        gnss_max_extra_constellations: 1,
        xtra_file: None,
        xtra_stalled: false,
    };
}

impl Default for SimConfig<'_> {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Counters for assertions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SimStats {
    /// Completed boots.
    pub boots: u32,
    /// PWRKEY pulses (assert + release).
    pub pwrkey_pulses: u32,
    /// `DC3` off -> on transitions.
    pub dc3_on_events: u32,
    /// `DC3` on -> off transitions.
    pub dc3_off_events: u32,
    /// `BLDO2` off -> on transitions.
    pub antenna_on_events: u32,
    /// `BLDO2` off -> on transitions while cellular RF was on
    /// (`+CFUN: 1`), i.e. before `AT+CFUN=0`.
    pub antenna_on_with_cellular_rf: u32,
    /// `AT+CGNSINF` polls of a running engine with a powered antenna that
    /// answered "no fix" only because cellular RF was on: the shared RF
    /// front end starved the GNSS receiver.
    pub starved_gnss_polls: u32,
    /// Command lines received.
    pub commands: u32,
    /// HTTP requests issued (`AT+SHREQ`).
    pub http_requests: u32,
    /// Certificate bytes written through `AT+CFSWFILE`.
    pub cert_bytes: usize,
    /// `AT+SHREAD` commands answered with data.
    pub http_reads: u32,
    /// `GET` requests answered (also counted in `http_requests`).
    pub http_get_requests: u32,
    /// `GET` body bytes sent through `AT+SHREAD`.
    pub http_get_bytes: usize,
    /// `AT+CGNSMOD=` writes accepted (each one an NVRAM write on a real
    /// modem).
    pub gnss_mode_writes: u32,
    /// `AT+CGNSCOLD` cold starts accepted.
    pub gnss_cold_starts: u32,
    /// The modem-to-host queue overflowed (a test bug).
    pub rx_overflow: bool,
}

/// Externally visible line and engine states.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SimSnapshot {
    /// `DC3` (modem supply) on.
    pub dc3: bool,
    /// `BLDO2` (GNSS antenna) on.
    pub antenna: bool,
    /// PWRKEY asserted.
    pub pwrkey: bool,
    /// Firmware running.
    pub running: bool,
    /// Firmware hung.
    pub hung: bool,
    /// GNSS engine on.
    pub gnss_on: bool,
    /// Cellular functionality (`+CFUN: <fun>`): `1` cellular RF on (the
    /// state after boot), `0` off.
    pub cfun: u8,
    /// PDP context 0 active.
    pub pdp_active: bool,
    /// HTTP session open.
    pub http_connected: bool,
    /// Engineering mode on (`AT+CENG=1,1`).
    pub engineering_mode: bool,
    /// The GNSS engine's constellation setting (`AT+CGNSMOD`).
    pub gnss_constellations: GnssConstellations,
    /// The XTRA file in the GNSS engine.
    pub xtra_file: Option<SimXtraFile>,
    /// `AT+CGNSXTRA` answers the stalled `+CGNSXTRA: -2`
    /// ([`SimConfig::xtra_stalled`]).
    pub xtra_stalled: bool,
    /// Virtual time, milliseconds.
    pub now_ms: u64,
}

/// A control line failed (simulated PMU I2C error, or re-entrant access).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SimControlError;

/// The simulated modem. Hand [`SimModem::uart`] and [`SimModem::control`]
/// to [`crate::Modem::new`]; inspect it afterwards through `&self`.
///
/// `'a` is the lifetime of the data its [`SimConfig`] borrows, and of the
/// borrows that [`Self::uart`] and [`Self::control`] take. A function that
/// builds one must therefore return a `SimModem<'a>` with `'a` free, not a
/// `SimModem<'static>`, which no local variable can lend for long enough.
pub struct SimModem<'a> {
    core: RefCell<SimCore<'a>>,
}

impl fmt::Debug for SimModem<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SimModem")
            .field("snapshot", &self.snapshot())
            .finish_non_exhaustive()
    }
}

impl<'a> SimModem<'a> {
    /// A simulated modem, powered off unless `config.start_running`.
    #[must_use]
    pub const fn new(config: SimConfig<'a>) -> Self {
        Self {
            core: RefCell::new(SimCore::new(config)),
        }
    }

    /// The UART end.
    #[must_use]
    pub const fn uart(&'a self) -> SimUart<'a> {
        SimUart(self)
    }

    /// The PWRKEY / `DC3` / `BLDO2` / clock end.
    #[must_use]
    pub const fn control(&'a self) -> SimControl<'a> {
        SimControl(self)
    }

    fn with<R>(&self, f: impl FnOnce(&mut SimCore<'a>) -> R) -> Result<R, SimControlError> {
        let mut core = self.core.try_borrow_mut().map_err(|_| SimControlError)?;
        Ok(f(&mut core))
    }

    /// Line and engine states.
    #[must_use]
    pub fn snapshot(&self) -> SimSnapshot {
        self.core.try_borrow().map_or(
            SimSnapshot {
                dc3: false,
                antenna: false,
                pwrkey: false,
                running: false,
                hung: false,
                gnss_on: false,
                cfun: 0,
                pdp_active: false,
                http_connected: false,
                engineering_mode: false,
                gnss_constellations: GnssConstellations::GPS_ONLY,
                xtra_file: None,
                xtra_stalled: false,
                now_ms: 0,
            },
            |core| core.snapshot(),
        )
    }

    /// Counters.
    #[must_use]
    pub fn stats(&self) -> SimStats {
        self.core
            .try_borrow()
            .map_or_else(|_| SimStats::default(), |core| core.stats())
    }

    /// Changes the configuration in place (e.g. to fail the next command).
    pub fn configure(&self, update: impl FnOnce(&mut SimConfig<'a>)) {
        let _ = self.with(|core| update(&mut core.config));
    }

    /// Injects a hung-firmware fault now. A running modem stops answering at
    /// once.
    pub fn set_hang(&self, hang: Hang) {
        let _ = self.with(|core| {
            core.config.hang = hang;
            core.hung = core.running && !matches!(hang, Hang::None);
        });
    }

    /// Makes every later HTTP request answer `status` with `body` (instead of
    /// [`SimConfig::http_status`] / [`SimConfig::http_body`]). Returns
    /// `false`, changing nothing, if `body` exceeds [`SIM_RESPONSE_CAPACITY`].
    pub fn set_http_response(&self, status: u16, body: &[u8]) -> bool {
        self.with(|core| {
            let Some(dst) = core.response.get_mut(..body.len()) else {
                return false;
            };
            dst.copy_from_slice(body);
            core.response_len = body.len();
            core.response_status = Some(status);
            true
        })
        .unwrap_or(false)
    }

    /// Returns to the configured HTTP response.
    pub fn clear_http_response(&self) {
        let _ = self.with(|core| core.response_status = None);
    }

    /// Makes `AT+CGNSINF` answer `report` (the text after `+CGNSINF: `)
    /// while the engine runs with the antenna powered and cellular RF off,
    /// instead of [`SimConfig::gnss_reports`]. Returns `false`, changing
    /// nothing, if it exceeds [`SIM_GNSS_REPORT_CAPACITY`] or contains a
    /// line break.
    pub fn set_gnss_report(&self, report: &str) -> bool {
        if report.bytes().any(|byte| byte == b'\r' || byte == b'\n') {
            return false;
        }
        self.with(|core| {
            let Some(dst) = core.gnss_buf.get_mut(..report.len()) else {
                return false;
            };
            dst.copy_from_slice(report.as_bytes());
            core.gnss_report = Some(report.len());
            true
        })
        .unwrap_or(false)
    }

    /// Returns to the configured `+CGNSINF` reports.
    pub fn clear_gnss_report(&self) {
        let _ = self.with(|core| core.gnss_report = None);
    }

    /// Queues raw modem-to-host bytes (e.g. an unsolicited URC).
    pub fn inject(&self, bytes: &[u8]) {
        let _ = self.with(|core| core.rx.push(bytes));
    }

    /// Copies the last HTTP body received into `out`; returns its length.
    pub fn last_body(&self, out: &mut [u8]) -> usize {
        self.with(|core| {
            let body = core.body.get(..core.body_len).unwrap_or(&[]);
            let len = body.len().min(out.len());
            if let (Some(dst), Some(src)) = (out.get_mut(..len), body.get(..len)) {
                dst.copy_from_slice(src);
            }
            len
        })
        .unwrap_or(0)
    }

    /// Copies the command transcript (one command per line) into `out`;
    /// returns its length.
    pub fn transcript(&self, out: &mut [u8]) -> usize {
        self.with(|core| {
            let len = core.transcript_len.min(out.len());
            if let (Some(dst), Some(src)) = (out.get_mut(..len), core.transcript.get(..len)) {
                dst.copy_from_slice(src);
            }
            len
        })
        .unwrap_or(0)
    }

    /// Whether any recorded command line contains `needle`.
    #[must_use]
    pub fn transcript_contains(&self, needle: &str) -> bool {
        self.with(|core| {
            core.transcript
                .get(..core.transcript_len)
                .is_some_and(|haystack| {
                    !needle.is_empty()
                        && haystack
                            .windows(needle.len())
                            .any(|window| window == needle.as_bytes())
                })
        })
        .unwrap_or(false)
    }

    /// Forgets the transcript.
    pub fn clear_transcript(&self) {
        let _ = self.with(|core| core.transcript_len = 0);
    }

    fn advance(&self, ms: u32) {
        let _ = self.with(|core| core.now_ms = core.now_ms.saturating_add(u64::from(ms)));
    }
}

/// UART end of a [`SimModem`].
#[derive(Clone, Copy, Debug)]
pub struct SimUart<'a>(&'a SimModem<'a>);

impl ErrorType for SimUart<'_> {
    type Error = ErrorKind;
}

impl Read for SimUart<'_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
        if buf.is_empty() {
            return Ok(0);
        }
        let read = self
            .0
            .with(|core| {
                let max = core.config.max_read_chunk;
                core.rx.pop(buf, max)
            })
            .map_err(|_| ErrorKind::Other)?;
        if read > 0 {
            return Ok(read);
        }
        // Nothing queued: the simulated modem only speaks when spoken to, so
        // this read can only end by its deadline cancelling it.
        poll_fn(|_| Poll::<()>::Pending).await;
        Ok(0)
    }
}

impl Write for SimUart<'_> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, ErrorKind> {
        self.0
            .with(|core| {
                for byte in buf {
                    core.receive(*byte);
                }
            })
            .map_err(|_| ErrorKind::Other)?;
        Ok(buf.len())
    }

    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

/// Control end of a [`SimModem`].
#[derive(Clone, Copy, Debug)]
pub struct SimControl<'a>(&'a SimModem<'a>);

impl AsyncTimeout for SimControl<'_> {
    async fn with_timeout<F: Future>(
        &mut self,
        timeout_ms: u32,
        future: F,
    ) -> Result<F::Output, TimedOut> {
        let modem = self.0;
        let mut future = pin!(future);
        poll_fn(move |cx| match future.as_mut().poll(cx) {
            Poll::Ready(output) => Poll::Ready(Ok(output)),
            Poll::Pending => {
                modem.advance(timeout_ms);
                Poll::Ready(Err(TimedOut))
            }
        })
        .await
    }
}

impl ModemControl for SimControl<'_> {
    type Error = SimControlError;

    async fn set_pwrkey(&mut self, asserted: bool) -> Result<(), SimControlError> {
        self.0.with(|core| core.set_pwrkey(asserted))
    }

    async fn set_modem_power(&mut self, enabled: bool) -> Result<(), SimControlError> {
        self.0.with(|core| core.set_modem_power(enabled))
    }

    async fn set_gnss_antenna_power(&mut self, enabled: bool) -> Result<(), SimControlError> {
        self.0.with(|core| core.set_antenna(enabled))?
    }

    async fn delay_ms(&mut self, ms: u32) {
        self.0.advance(ms);
    }
}

#[cfg(test)]
mod tests {
    //! The simulator's own behaviour where the driver relies on it.

    use embassy_futures::block_on;

    use super::*;
    use crate::error::ModemError;
    use crate::gnss::CGNSXTRA_PREFIX;
    use crate::modem::Modem;

    #[test]
    fn a_stalled_xtra_engine_answers_minus_two_through_cold_starts_and_power_cycles() {
        let sim = SimModem::new(SimConfig {
            xtra_file: Some(SimXtraFile {
                age_hours: 2,
                validity_hours: 168,
            }),
            xtra_stalled: true,
            ..SimConfig::DEFAULT
        });
        let mut modem = block_on(Modem::new(sim.uart(), sim.control()).power_on()).unwrap();
        // The lone `-2`, as `1951B17SIM7080` answered, not the file's
        // validity line.
        assert_eq!(
            block_on(modem.query(b"AT+CGNSXTRA", CGNSXTRA_PREFIX, |rest| {
                (rest == "-2").then_some(())
            })),
            Ok(())
        );
        assert_eq!(block_on(modem.query_xtra_stalled()), Ok(true));

        // A cold start is refused while the engine is off.
        assert_eq!(
            block_on(modem.exec_ok(b"AT+CGNSCOLD")),
            Err(ModemError::CommandFailed)
        );
        assert_eq!(sim.stats().gnss_cold_starts, 0);

        // With the engine on it purges the file in the engine, but not the
        // stalled state, and neither does a power cycle on top of it.
        assert_eq!(block_on(modem.exec_ok(b"AT+CGNSPWR=1")), Ok(()));
        assert_eq!(block_on(modem.exec_ok(b"AT+CGNSCOLD")), Ok(()));
        assert_eq!(sim.stats().gnss_cold_starts, 1);
        let snapshot = sim.snapshot();
        assert!(snapshot.xtra_stalled && snapshot.gnss_on);
        assert_eq!(snapshot.xtra_file, None);
        assert_eq!(block_on(modem.query_xtra_stalled()), Ok(true));
        let (off, _) = block_on(modem.power_off());
        let mut modem = block_on(off.power_on()).unwrap();
        assert_eq!(block_on(modem.query_xtra_stalled()), Ok(true));
    }

    #[test]
    fn a_cold_start_without_the_stall_purges_the_xtra_file() {
        let file = SimXtraFile {
            age_hours: 2,
            validity_hours: 168,
        };
        let sim = SimModem::new(SimConfig {
            xtra_file: Some(file),
            ..SimConfig::DEFAULT
        });
        let mut modem = block_on(Modem::new(sim.uart(), sim.control()).power_on()).unwrap();
        assert_eq!(block_on(modem.query_xtra_stalled()), Ok(false));
        assert_eq!(block_on(modem.exec_ok(b"AT+CGNSPWR=1")), Ok(()));
        assert_eq!(sim.snapshot().xtra_file, Some(file));
        assert_eq!(block_on(modem.exec_ok(b"AT+CGNSCOLD")), Ok(()));
        assert_eq!(sim.snapshot().xtra_file, None, "assistance data purged");
        assert_eq!(sim.stats().gnss_cold_starts, 1);
    }
}
