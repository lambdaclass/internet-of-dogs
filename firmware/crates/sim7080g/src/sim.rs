//! Deterministic in-memory SIM7080G (feature `sim`).
//!
//! [`SimModem`] answers the AT command set used by this driver, models
//! `DC3`, `BLDO2` and PWRKEY timing on a virtual clock, and injects faults:
//! hung firmware, per-command `ERROR` / `+CME ERROR` / silence / overlong
//! lines, byte-at-a-time reads, boot garbage, interleaved URCs, slow network
//! registration, a signal strength not known yet right after registration
//! (`+CSQ: 99,99`), a missing SIM and a PDP drop mid-request. It keeps the GNSS
//! engine's constellation setting (`AT+CGNSMOD`, refusing more extra
//! constellations than configured), its XTRA state (`AT+CGNSXTRA`,
//! `AT+CGNSCPY`, the stalled `+CGNSXTRA: -2` of firmware `1951B17SIM7080`,
//! and the `AT+CGNSCOLD` that purges it) and `AT+HTTPTOFS` downloads to its
//! file system. `GET` requests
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

use core::cell::RefCell;
use core::fmt::{self, Write as _};
use core::future::{Future, poll_fn};
use core::pin::pin;
use core::task::Poll;

use embedded_io_async::{ErrorKind, ErrorType, Read, Write};

use crate::cellular::XTRA_FILE_PATH;
use crate::gnss::{GnssConstellations, cgnsmod_fields};
use crate::http::HttpMethod;
use crate::platform::{AsyncTimeout, ModemControl, TimedOut};

/// Bytes the simulated modem can have queued for the host.
pub const SIM_RX_CAPACITY: usize = 1536;
/// Longest command line the simulated modem accepts.
const CMD_CAPACITY: usize = 384;
/// Largest HTTP body the simulated modem captures.
pub const SIM_BODY_CAPACITY: usize = 1024;
/// Bytes of command transcript kept (later commands are not recorded).
pub const SIM_TRANSCRIPT_CAPACITY: usize = 2048;
/// Largest response body [`SimModem::set_http_response`] accepts.
pub const SIM_RESPONSE_CAPACITY: usize = 8192;
/// Longest `+CGNSINF` body [`SimModem::set_gnss_report`] accepts.
pub const SIM_GNSS_REPORT_CAPACITY: usize = 160;

/// PWRKEY hold time that boots the modem.
const PWRKEY_ON_MS: u64 = 1_000;
/// PWRKEY hold time that switches a running modem off.
const PWRKEY_OFF_MS: u64 = 1_200;

/// A `+CGNSINF` body (after `+CGNSINF: `) with a good 3D fix in Buenos
/// Aires on 2026-12-14T14:30:00Z: 4.5 km/h, HDOP 1.1, 12 satellites in view,
/// HPA 15.9 m. Like every body the simulator sends by itself, it has the 18
/// fields of a real SIM7080G (see [`crate::gnss`]).
pub const SAMPLE_CGNSINF: &str =
    "1,1,20261214143000.000,-34.603700,-58.381600,25.500,4.500,90.0,0,,1.1,1.6,1.2,,12,,15.9,19.3";

/// A `+CGNSINF` body of a running engine without a fix, as a real SIM7080G
/// sends it after a cold start: a coarse default position and an HPA of
/// about 1,004 km.
pub const NO_FIX_CGNSINF: &str =
    "1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004447.8,6000.0";

/// The `+CGNSINF` body of a switched-off engine.
pub(crate) const ENGINE_OFF_CGNSINF: &str = "0,,,,,,,,,,,,,,,,,";

/// Validity, hours, of the XTRA file `AT+CGNSCPY` loads into the simulated
/// engine (a simulator choice: Qualcomm publishes files of several
/// lifetimes).
pub const SIM_XTRA_VALIDITY_HOURS: u32 = 168;

/// An XTRA file in the simulated GNSS engine, as `AT+CGNSXTRA` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SimXtraFile {
    /// `<validDiffHours>`: hours since the download; `-1` when the time is
    /// unknown.
    pub age_hours: i32,
    /// `<validDurationHours>`.
    pub validity_hours: u32,
}

/// First byte of every generated [`SimBody::Image`] (the ESP app image
/// magic).
pub const SIM_IMAGE_MAGIC: u8 = 0xE9;

/// Bytes planted at offset 1 of every 4 KiB of a [`SimBody::Image`]: AT
/// framing that a driver parsing the body as text instead of by its
/// announced length would trip over.
const SIM_IMAGE_TRAP: &[u8] = b"\r\nOK\r\n\r\nERROR\r\n+SHREAD: 4\r\n+APP PDP: 0,DEACTIVE\r\n";

/// Byte `index` of the generated image [`SimBody::Image`]`{ seed, .. }`:
/// [`SIM_IMAGE_MAGIC`] first, AT framing planted at offset 1 of every
/// 4 KiB, pseudo-random bytes elsewhere. Pure, so tests can hash the
/// expected image without storing it.
#[must_use]
pub fn sim_image_byte(seed: u32, index: usize) -> u8 {
    if index == 0 {
        return SIM_IMAGE_MAGIC;
    }
    if let Some(&byte) = (index % 4096)
        .checked_sub(1)
        .and_then(|trap| SIM_IMAGE_TRAP.get(trap))
    {
        return byte;
    }
    // A 32-bit avalanche mix of (seed, index); `index` wraps above 4 GiB,
    // far beyond any simulated image.
    let mut x = seed ^ (index as u32).wrapping_mul(0x9E37_79B9);
    x ^= x >> 16;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    x = x.wrapping_mul(0xC2B2_AE35);
    x ^= x >> 16;
    x.to_le_bytes()[0]
}

/// The body the simulated modem serves to `GET` requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SimBody {
    /// These bytes.
    Static(&'static [u8]),
    /// `len` bytes of [`sim_image_byte`]`(seed, ..)`, generated on the fly.
    Image {
        /// Image length, bytes.
        len: u32,
        /// Generator seed.
        seed: u32,
    },
}

impl SimBody {
    /// Length, bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Static(bytes) => bytes.len(),
            Self::Image { len, .. } => usize::try_from(*len).unwrap_or(usize::MAX),
        }
    }

    /// `true` for an empty body.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Byte `index`, `None` past the end.
    #[must_use]
    pub fn byte(&self, index: usize) -> Option<u8> {
        match self {
            Self::Static(bytes) => bytes.get(index).copied(),
            Self::Image { seed, .. } => (index < self.len()).then(|| sim_image_byte(*seed, index)),
        }
    }
}

/// How a faulted command answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SimReply {
    /// `ERROR`.
    Error,
    /// `+CME ERROR: <code>`.
    Cme(u16),
    /// Nothing at all (the command times out).
    Silent,
    /// A 600-byte line, then `OK`.
    LongLine,
    /// This information line, then `OK` (e.g. `+CGNSCPY: 1`).
    Answer(&'static str),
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
pub struct SimConfig {
    /// Most bytes returned per `read()` (1: byte at a time).
    pub max_read_chunk: usize,
    /// Emit `\0`, non-ASCII garbage and `RDY` at boot.
    pub boot_garbage: bool,
    /// The modem is already running (MCU reset with `DC3` on).
    pub start_running: bool,
    /// Hung-firmware fault (see [`SimModem::set_hang`]).
    pub hang: Hang,
    /// Commands (by prefix) that fail, and how.
    pub faults: &'static [(&'static str, SimReply)],
    /// A URC line emitted before every final result code.
    pub interleave_urc: Option<&'static str>,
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
    /// `+CGNSINF` bodies returned in turn once GNSS runs with the antenna
    /// powered and cellular RF off (`AT+CFUN=0`); the last one repeats.
    pub gnss_reports: &'static [&'static str],
    /// Status of every HTTP request (unless [`SimModem::set_http_response`]
    /// overrides it).
    pub http_status: u16,
    /// Body of every HTTP response (unless overridden likewise).
    pub http_body: &'static [u8],
    /// `AT+SHREQ` drops the PDP context instead of answering, and
    /// `AT+HTTPTOFS` answers `OK`, then drops it instead of ending the
    /// download.
    pub drop_pdp_on_request: bool,
    /// Status of every `GET` request.
    pub http_get_status: u16,
    /// Body of every `GET` response.
    pub http_get_body: SimBody,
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
    /// persists across reboots and power cycles until `AT+CGNSCOLD` purges
    /// it. Both are simulator choices: the bench has shown neither whether
    /// the state survives a power cycle nor whether a cold start clears it.
    pub xtra_stalled: bool,
    /// The `+HTTPTOFS` status every `AT+HTTPTOFS` download ends with, after
    /// its `OK`; `None`: the download never ends (no result line). Without
    /// an active PDP context the result is `601` (network error) instead.
    pub file_download_status: Option<u16>,
    /// Bytes a download that ends in `200` reports.
    pub file_download_len: u32,
    /// A successful `AT+CGNSCPY` reports `+CGNSCPY: 0` before `OK`, as
    /// SIMCom's GNSS application note shows. `false`: a bare `OK`.
    /// Firmware `1951B17SIM7080` has answered both ways. A failed copy
    /// reports its code either way.
    pub cgnscpy_reports_success: bool,
}

impl SimConfig {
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
        file_download_status: Some(200),
        file_download_len: 34_335,
        cgnscpy_reports_success: true,
    };
}

impl Default for SimConfig {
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
    /// `AT+CGNSXTRA=1` commands accepted.
    pub xtra_enables: u32,
    /// `AT+HTTPTOFS` downloads that ended in `200`.
    pub file_downloads: u32,
    /// `AT+CGNSCPY` copies that loaded an XTRA file (`+CGNSCPY: 0`).
    pub xtra_copies: u32,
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
    /// The GNSS engine's constellation setting (`AT+CGNSMOD`).
    pub gnss_constellations: GnssConstellations,
    /// XTRA enabled (`AT+CGNSXTRA=1`) since the last boot.
    pub xtra_enabled: bool,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Command,
    Body { remaining: usize },
    File { remaining: usize },
}

/// Modem-to-host byte queue.
struct RxQueue {
    buf: [u8; SIM_RX_CAPACITY],
    head: usize,
    len: usize,
    overflow: bool,
}

impl RxQueue {
    const fn new() -> Self {
        Self {
            buf: [0; SIM_RX_CAPACITY],
            head: 0,
            len: 0,
            overflow: false,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        for byte in bytes {
            if self.len >= SIM_RX_CAPACITY {
                self.overflow = true;
                return;
            }
            let index = (self.head + self.len) % SIM_RX_CAPACITY;
            if let Some(slot) = self.buf.get_mut(index) {
                *slot = *byte;
            }
            self.len += 1;
        }
    }

    fn pop(&mut self, out: &mut [u8], max: usize) -> usize {
        let count = out.len().min(self.len).min(max.max(1));
        for slot in out.iter_mut().take(count) {
            *slot = self.buf.get(self.head).copied().unwrap_or(0);
            self.head = (self.head + 1) % SIM_RX_CAPACITY;
            self.len -= 1;
        }
        count
    }

    const fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }
}

impl fmt::Write for RxQueue {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push(text.as_bytes());
        Ok(())
    }
}

/// The simulated modem's state.
struct SimCore {
    config: SimConfig,
    now_ms: u64,
    dc3: bool,
    antenna: bool,
    pwrkey: bool,
    pwrkey_since_ms: u64,
    running: bool,
    hung: bool,
    echo: bool,
    gnss_on: bool,
    /// `+CFUN: <fun>`.
    cfun: u8,
    /// Virtual time from which `AT+CPIN?` answers `READY` again after
    /// `AT+CFUN=1`.
    sim_ready_at_ms: u64,
    /// `AT+CPIN?` polls answered "not ready" since the last `AT+CFUN=1`.
    sim_busy_polls: u32,
    pdp_active: bool,
    http_connected: bool,
    /// `AT+CGNSMOD` setting (persistent).
    gnss_mode: GnssConstellations,
    /// `AT+CGNSXTRA=<enable>` (volatile: `NO_SAVE`).
    xtra_enabled: bool,
    /// The XTRA file in the GNSS engine (persistent).
    xtra_file: Option<SimXtraFile>,
    /// The stalled `+CGNSXTRA: -2` state (persistent until `AT+CGNSCOLD`).
    xtra_stalled: bool,
    /// [`XTRA_FILE_PATH`] was downloaded (persistent).
    xtra_downloaded: bool,
    /// Method of the last answered `AT+SHREQ`.
    http_method: Option<HttpMethod>,
    cereg_polls: u32,
    /// `AT+CSQ` queries since the last boot or `AT+CFUN=0`.
    csq_polls: u32,
    gnss_index: usize,
    input: Input,
    rx: RxQueue,
    cmd: [u8; CMD_CAPACITY],
    cmd_len: usize,
    cmd_overflow: bool,
    body: [u8; SIM_BODY_CAPACITY],
    body_len: usize,
    /// Response set at run time; `None`: use the configured one.
    response_status: Option<u16>,
    response: [u8; SIM_RESPONSE_CAPACITY],
    response_len: usize,
    /// `+CGNSINF` body set at run time; `None`: use the configured reports.
    gnss_report: Option<usize>,
    gnss_buf: [u8; SIM_GNSS_REPORT_CAPACITY],
    transcript: [u8; SIM_TRANSCRIPT_CAPACITY],
    transcript_len: usize,
    stats: SimStats,
}

impl SimCore {
    const fn new(config: SimConfig) -> Self {
        Self {
            config,
            now_ms: 0,
            dc3: config.start_running,
            antenna: false,
            pwrkey: false,
            pwrkey_since_ms: 0,
            running: config.start_running,
            hung: config.start_running && !matches!(config.hang, Hang::None),
            echo: true,
            gnss_on: false,
            cfun: 1,
            sim_ready_at_ms: 0,
            sim_busy_polls: 0,
            pdp_active: false,
            http_connected: false,
            gnss_mode: config.gnss_constellations,
            xtra_enabled: false,
            xtra_file: config.xtra_file,
            xtra_stalled: config.xtra_stalled,
            xtra_downloaded: false,
            http_method: None,
            cereg_polls: 0,
            csq_polls: 0,
            gnss_index: 0,
            input: Input::Command,
            rx: RxQueue::new(),
            cmd: [0; CMD_CAPACITY],
            cmd_len: 0,
            cmd_overflow: false,
            body: [0; SIM_BODY_CAPACITY],
            body_len: 0,
            response_status: None,
            response: [0; SIM_RESPONSE_CAPACITY],
            response_len: 0,
            gnss_report: None,
            gnss_buf: [0; SIM_GNSS_REPORT_CAPACITY],
            transcript: [0; SIM_TRANSCRIPT_CAPACITY],
            transcript_len: 0,
            stats: SimStats {
                boots: 0,
                pwrkey_pulses: 0,
                dc3_on_events: 0,
                dc3_off_events: 0,
                antenna_on_events: 0,
                antenna_on_with_cellular_rf: 0,
                starved_gnss_polls: 0,
                commands: 0,
                http_requests: 0,
                cert_bytes: 0,
                http_reads: 0,
                http_get_requests: 0,
                http_get_bytes: 0,
                gnss_mode_writes: 0,
                xtra_enables: 0,
                file_downloads: 0,
                xtra_copies: 0,
                gnss_cold_starts: 0,
                rx_overflow: false,
            },
        }
    }

    fn snapshot(&self) -> SimSnapshot {
        SimSnapshot {
            dc3: self.dc3,
            antenna: self.antenna,
            pwrkey: self.pwrkey,
            running: self.running,
            hung: self.hung,
            gnss_on: self.gnss_on,
            cfun: self.cfun,
            pdp_active: self.pdp_active,
            http_connected: self.http_connected,
            gnss_constellations: self.gnss_mode,
            xtra_enabled: self.xtra_enabled,
            xtra_file: self.xtra_file,
            xtra_stalled: self.xtra_stalled,
            now_ms: self.now_ms,
        }
    }

    fn stats(&self) -> SimStats {
        SimStats {
            rx_overflow: self.rx.overflow,
            ..self.stats
        }
    }

    const fn reset_volatile(&mut self) {
        self.echo = true;
        self.gnss_on = false;
        self.cfun = 1;
        self.sim_ready_at_ms = 0;
        self.sim_busy_polls = 0;
        self.xtra_enabled = false;
        self.pdp_active = false;
        self.http_connected = false;
        self.cereg_polls = 0;
        self.csq_polls = 0;
        self.input = Input::Command;
        self.cmd_len = 0;
        self.cmd_overflow = false;
    }

    fn boot(&mut self) {
        self.running = true;
        self.hung = matches!(self.config.hang, Hang::Forever);
        self.reset_volatile();
        self.stats.boots += 1;
        if self.config.boot_garbage {
            self.rx.push(b"\0\xFF\xFE\x80boot\0\r\n");
        }
        self.rx.push(b"\r\nRDY\r\n");
    }

    fn set_pwrkey(&mut self, asserted: bool) {
        if asserted && !self.pwrkey {
            self.pwrkey = true;
            self.pwrkey_since_ms = self.now_ms;
        } else if !asserted && self.pwrkey {
            self.pwrkey = false;
            self.stats.pwrkey_pulses += 1;
            let held = self.now_ms.saturating_sub(self.pwrkey_since_ms);
            self.on_pwrkey_pulse(held);
        }
    }

    fn on_pwrkey_pulse(&mut self, held_ms: u64) {
        if !self.dc3 || held_ms < PWRKEY_ON_MS {
            return;
        }
        if self.running && self.hung {
            if matches!(self.config.hang, Hang::UntilPwrkey) {
                self.config.hang = Hang::None;
                self.boot();
            }
        } else if !self.running {
            self.boot();
        } else if held_ms >= PWRKEY_OFF_MS {
            self.power_down();
        }
    }

    fn power_down(&mut self) {
        self.rx.push(b"\r\nNORMAL POWER DOWN\r\n");
        self.running = false;
    }

    fn set_modem_power(&mut self, enabled: bool) {
        if enabled && !self.dc3 {
            self.dc3 = true;
            self.stats.dc3_on_events += 1;
        } else if !enabled && self.dc3 {
            self.dc3 = false;
            self.running = false;
            self.hung = false;
            if matches!(self.config.hang, Hang::UntilPowerCycle) {
                self.config.hang = Hang::None;
            }
            self.reset_volatile();
            self.rx.clear();
            self.stats.dc3_off_events += 1;
        }
    }

    fn set_antenna(&mut self, enabled: bool) -> Result<(), SimControlError> {
        if self.config.antenna_control_fails {
            return Err(SimControlError);
        }
        if enabled && !self.antenna {
            self.stats.antenna_on_events += 1;
            if self.running && self.cfun != 0 {
                self.stats.antenna_on_with_cellular_rf += 1;
            }
        }
        self.antenna = enabled;
        Ok(())
    }

    fn receive(&mut self, byte: u8) {
        if !self.running || self.hung {
            return;
        }
        match self.input {
            Input::Body { remaining } => {
                if let Some(slot) = self.body.get_mut(self.body_len) {
                    *slot = byte;
                    self.body_len += 1;
                }
                self.finish_input(remaining);
            }
            Input::File { remaining } => {
                self.stats.cert_bytes += 1;
                self.finish_input(remaining);
            }
            Input::Command => match byte {
                b'\r' => self.execute(),
                b'\n' => {}
                _ => {
                    if let Some(slot) = self.cmd.get_mut(self.cmd_len) {
                        *slot = byte;
                        self.cmd_len += 1;
                    } else {
                        self.cmd_overflow = true;
                    }
                }
            },
        }
    }

    fn finish_input(&mut self, remaining: usize) {
        let remaining = remaining.saturating_sub(1);
        self.input = match self.input {
            Input::Body { .. } if remaining > 0 => Input::Body { remaining },
            Input::File { .. } if remaining > 0 => Input::File { remaining },
            _ => {
                self.ok();
                Input::Command
            }
        };
    }

    fn record(&mut self, line: &[u8]) {
        let end = self.transcript_len + line.len() + 1;
        if let Some(dst) = self.transcript.get_mut(self.transcript_len..end) {
            if let Some((last, head)) = dst.split_last_mut() {
                head.copy_from_slice(line);
                *last = b'\n';
            }
            self.transcript_len = end;
        }
    }

    fn final_code(&mut self, code: &[u8]) {
        if let Some(urc) = self.config.interleave_urc {
            self.rx.push(b"\r\n");
            self.rx.push(urc.as_bytes());
            self.rx.push(b"\r\n");
        }
        self.rx.push(b"\r\n");
        self.rx.push(code);
        self.rx.push(b"\r\n");
    }

    fn ok(&mut self) {
        self.final_code(b"OK");
    }

    fn error(&mut self) {
        self.final_code(b"ERROR");
    }

    fn info(&mut self, args: fmt::Arguments<'_>) {
        self.rx.push(b"\r\n");
        let _ = self.rx.write_fmt(args);
        self.rx.push(b"\r\n");
    }

    fn execute(&mut self) {
        let mut line = [0_u8; CMD_CAPACITY];
        let len = self.cmd_len;
        if let (Some(dst), Some(src)) = (line.get_mut(..len), self.cmd.get(..len)) {
            dst.copy_from_slice(src);
        }
        let overflow = self.cmd_overflow;
        self.cmd_len = 0;
        self.cmd_overflow = false;
        let bytes = line.get(..len).unwrap_or(&[]);
        if bytes.is_empty() {
            return;
        }
        if self.echo {
            self.rx.push(bytes);
            self.rx.push(b"\r");
        }
        self.stats.commands += 1;
        self.record(bytes);
        match core::str::from_utf8(bytes) {
            Ok(text) if !overflow => self.respond(text),
            _ => self.error(),
        }
    }

    fn respond(&mut self, command: &str) {
        let faults = self.config.faults;
        if let Some((_, reply)) = faults
            .iter()
            .find(|(prefix, _)| command.starts_with(prefix))
        {
            match reply {
                SimReply::Error => self.error(),
                SimReply::Cme(code) => self.info(format_args!("+CME ERROR: {code}")),
                SimReply::Silent => {}
                SimReply::LongLine => {
                    self.rx.push(b"\r\n");
                    for _ in 0..600 {
                        self.rx.push(b"X");
                    }
                    self.rx.push(b"\r\n");
                    self.ok();
                }
                SimReply::Answer(line) => {
                    self.info(format_args!("{line}"));
                    self.ok();
                }
                SimReply::PowerDown => self.power_down(),
            }
            return;
        }

        match command {
            "AT" | "AT+CNETLIGHT=0" | "AT+CNMP=38" | "AT+SHCHEAD" | "AT+CFSINIT" | "AT+CFSTERM" => {
                self.ok()
            }
            "ATE0" => {
                self.echo = false;
                self.ok();
            }
            "ATE1" => {
                self.echo = true;
                self.ok();
            }
            "AT+CPOWD=1" => self.power_down(),
            "AT+CGNSPWR=1" => {
                self.gnss_on = true;
                self.ok();
            }
            "AT+CGNSPWR=0" => {
                self.gnss_on = false;
                self.ok();
            }
            "AT+CGNSINF" => self.cgnsinf(),
            "AT+CGNSMOD?" => {
                let mode = self.gnss_mode;
                self.info(format_args!("+CGNSMOD: {mode}"));
                self.ok();
            }
            "AT+CGNSMOD=?" => {
                // As `1951B17SIM7080` answers.
                self.info(format_args!("+CGNSMOD: 1,(0-1),(0-1),(0-1),(0-1)"));
                self.ok();
            }
            "AT+CGNSXTRA=?" => {
                self.info(format_args!("+CGNSXTRA: (0-1)"));
                self.ok();
            }
            "AT+CGNSXTRA?" => {
                let enabled = u8::from(self.xtra_enabled);
                self.info(format_args!("+CGNSXTRA: {enabled}"));
                self.ok();
            }
            "AT+CGNSXTRA=0" | "AT+CGNSXTRA=1" => {
                self.xtra_enabled = command.ends_with('1');
                if self.xtra_enabled {
                    self.stats.xtra_enables += 1;
                }
                self.ok();
            }
            "AT+CGNSXTRA" if self.xtra_stalled => {
                // As `1951B17SIM7080` answered after `AT+CGNSCPY`.
                self.info(format_args!("+CGNSXTRA: -2"));
                self.ok();
            }
            "AT+CGNSXTRA" => match self.xtra_file {
                Some(SimXtraFile {
                    age_hours,
                    validity_hours,
                }) => {
                    // The manual leaves the download time's format open;
                    // this one has a comma inside on purpose.
                    self.info(format_args!(
                        "+CGNSXTRA: {age_hours},{validity_hours},\"2026/12/18,12:00:00\""
                    ));
                    self.ok();
                }
                None => self.error(),
            },
            "AT+CGNSCOLD" => {
                // Accepted only with the engine on (a simulator choice that
                // pins the order the bench used: right after
                // `AT+CGNSPWR=1`). It purges the engine's assistance data:
                // the XTRA file in the engine and the stalled state. The
                // downloaded file stays in the file system.
                if self.gnss_on {
                    self.xtra_file = None;
                    self.xtra_stalled = false;
                    self.stats.gnss_cold_starts += 1;
                    self.ok();
                } else {
                    self.error();
                }
            }
            "AT+CGNSCPY" => {
                let code = if self.xtra_downloaded {
                    self.xtra_file = Some(SimXtraFile {
                        age_hours: 0,
                        validity_hours: SIM_XTRA_VALIDITY_HOURS,
                    });
                    self.stats.xtra_copies += 1;
                    0
                } else {
                    1
                };
                if code != 0 || self.config.cgnscpy_reports_success {
                    self.info(format_args!("+CGNSCPY: {code}"));
                }
                self.ok();
            }
            "AT+CFUN=0" => self.cellular_rf_off(),
            "AT+CFUN=1" => {
                if self.cfun == 0 {
                    self.cfun = 1;
                    self.sim_ready_at_ms = self
                        .now_ms
                        .saturating_add(u64::from(self.config.sim_reinit_ms));
                    self.sim_busy_polls = 0;
                }
                self.ok();
            }
            "AT+CFUN?" => {
                let cfun = self.cfun;
                self.info(format_args!("+CFUN: {cfun}"));
                self.ok();
            }
            "AT+CPIN?" => self.cpin(),
            "AT+CEREG?" if self.cfun == 0 => {
                // No cellular RF: not registered, not searching.
                self.info(format_args!("+CEREG: 0,0"));
                self.ok();
            }
            "AT+CEREG?" => {
                let stat = if self.cereg_polls < self.config.registration_polls {
                    2
                } else {
                    self.config.registration_stat
                };
                self.cereg_polls = self.cereg_polls.saturating_add(1);
                self.info(format_args!("+CEREG: 0,{stat}"));
                self.ok();
            }
            "AT+CSQ" => {
                let csq = if self.csq_polls < self.config.csq_unknown_polls {
                    99
                } else {
                    self.config.csq
                };
                self.csq_polls = self.csq_polls.saturating_add(1);
                self.info(format_args!("+CSQ: {csq},99"));
                self.ok();
            }
            "AT+CNACT?" => {
                let (status, ip) = if self.pdp_active {
                    (1, "10.64.12.7")
                } else {
                    (0, "0.0.0.0")
                };
                self.info(format_args!("+CNACT: 0,{status},\"{ip}\""));
                self.info(format_args!("+CNACT: 1,0,\"0.0.0.0\""));
                self.ok();
            }
            "AT+CNACT=0,1" => {
                let registered = self.cfun != 0
                    && self.cereg_polls > self.config.registration_polls
                    && matches!(self.config.registration_stat, 1 | 5);
                if self.pdp_active || !registered {
                    self.error();
                } else {
                    self.pdp_active = true;
                    self.ok();
                    self.info(format_args!("+APP PDP: 0,ACTIVE"));
                }
            }
            "AT+CNACT=0,0" => {
                if self.pdp_active {
                    self.pdp_active = false;
                    self.http_connected = false;
                    self.ok();
                    self.info(format_args!("+APP PDP: 0,DEACTIVE"));
                } else {
                    self.error();
                }
            }
            "AT+SHDISC" => {
                if self.http_connected {
                    self.http_connected = false;
                    self.ok();
                } else {
                    self.error();
                }
            }
            "AT+SHCONN" => {
                if self.pdp_active {
                    self.http_connected = true;
                    self.ok();
                } else {
                    self.error();
                }
            }
            _ => self.respond_parameterised(command),
        }
    }

    fn respond_parameterised(&mut self, command: &str) {
        let accepted_prefixes = [
            "AT+CMEE=",
            "AT+CMNB=",
            "AT+CNCFG=",
            "AT+SHCONF=",
            "AT+CSSLCFG=",
            "AT+SHSSL=",
            "AT+SHAHEAD=",
        ];
        if accepted_prefixes
            .iter()
            .any(|prefix| command.starts_with(prefix))
        {
            self.ok();
        } else if let Some(args) = command.strip_prefix("AT+SHBOD=") {
            let len = args
                .split(',')
                .next()
                .and_then(|len| len.parse::<usize>().ok())
                .filter(|len| *len > 0 && *len <= SIM_BODY_CAPACITY);
            match len {
                Some(len) if self.http_connected => {
                    self.body_len = 0;
                    self.input = Input::Body { remaining: len };
                    self.rx.push(b"\r\n> ");
                }
                _ => self.error(),
            }
        } else if let Some(args) = command.strip_prefix("AT+CGNSMOD=") {
            self.cgnsmod(args);
        } else if let Some(args) = command.strip_prefix("AT+HTTPTOFS=") {
            self.httptofs(args);
        } else if let Some(args) = command.strip_prefix("AT+SHREQ=") {
            self.shreq(args);
        } else if let Some(args) = command.strip_prefix("AT+SHREAD=") {
            self.shread(args);
        } else if let Some(args) = command.strip_prefix("AT+CFSWFILE=") {
            let len = args
                .split(',')
                .nth(3)
                .and_then(|len| len.parse::<usize>().ok())
                .filter(|len| *len > 0);
            match len {
                Some(len) => {
                    self.input = Input::File { remaining: len };
                    self.rx.push(b"\r\nDOWNLOAD\r\n");
                }
                None => self.error(),
            }
        } else {
            self.error();
        }
    }

    /// `AT+CFUN=0`: cellular RF off. The SIM is powered down (a real
    /// SIM7080G prints `+CPIN: NOT READY` before `OK`), registration is
    /// lost and an active PDP context is dropped. Already off: `OK` alone.
    fn cellular_rf_off(&mut self) {
        if self.cfun == 0 {
            self.ok();
            return;
        }
        self.cfun = 0;
        self.cereg_polls = 0;
        self.csq_polls = 0;
        self.http_connected = false;
        let pdp_was_active = core::mem::replace(&mut self.pdp_active, false);
        self.info(format_args!("+CPIN: NOT READY"));
        self.ok();
        if pdp_was_active {
            self.info(format_args!("+APP PDP: 0,DEACTIVE"));
        }
    }

    /// `AT+CPIN?`: `+CME ERROR: 10` without a SIM or with cellular RF off,
    /// a SIM still re-initialising after `AT+CFUN=1` (see
    /// [`SimConfig::sim_reinit_ms`]), otherwise `READY`.
    fn cpin(&mut self) {
        if !self.config.sim_ready || self.cfun == 0 {
            self.info(format_args!("+CME ERROR: 10"));
        } else if self.now_ms < self.sim_ready_at_ms {
            let poll = self.sim_busy_polls;
            self.sim_busy_polls = poll.saturating_add(1);
            match poll % 3 {
                0 => self.info(format_args!("+CME ERROR: 14")),
                1 => {
                    self.info(format_args!("+CPIN: NOT READY"));
                    self.ok();
                }
                _ => self.info(format_args!("+CME ERROR: 10")),
            }
        } else {
            self.info(format_args!("+CPIN: READY"));
            self.ok();
        }
    }

    fn cgnsinf(&mut self) {
        let reports = self.config.gnss_reports;
        let mut report = [0_u8; SIM_GNSS_REPORT_CAPACITY];
        let starved = self.gnss_on && self.antenna && self.cfun != 0;
        if starved {
            self.stats.starved_gnss_polls += 1;
        }
        let body = if !self.gnss_on {
            ENGINE_OFF_CGNSINF
        } else if !self.antenna || starved {
            // No antenna, or cellular RF holding the shared RF front end:
            // the engine runs but never fixes.
            NO_FIX_CGNSINF
        } else if let Some(len) = self.gnss_report {
            let src = self.gnss_buf.get(..len).unwrap_or(&[]);
            let dst = report.get_mut(..src.len()).unwrap_or(&mut []);
            dst.copy_from_slice(src);
            core::str::from_utf8(dst).unwrap_or(NO_FIX_CGNSINF)
        } else {
            let index = self.gnss_index.min(reports.len().saturating_sub(1));
            self.gnss_index = self.gnss_index.saturating_add(1);
            reports.get(index).copied().unwrap_or(NO_FIX_CGNSINF)
        };
        self.info(format_args!("+CGNSINF: {body}"));
        self.ok();
    }

    /// `AT+CGNSMOD=1,<glonass>,<beidou>,<galileo>,<qzss>`: accepted (and
    /// kept) unless it enables more extra constellations than
    /// [`SimConfig::gnss_max_extra_constellations`].
    fn cgnsmod(&mut self, args: &str) {
        match cgnsmod_fields(args) {
            Some(mode)
                if mode.count().saturating_sub(1) <= self.config.gnss_max_extra_constellations =>
            {
                self.gnss_mode = mode;
                self.stats.gnss_mode_writes += 1;
                self.ok();
            }
            // What `1951B17SIM7080` answers to `1,1,1,1,1` and `1,1,1,1,0`.
            Some(_) => self.info(format_args!("+CME ERROR: 3")),
            None => self.error(),
        }
    }

    /// `AT+HTTPTOFS="<url>","<path>"[,<timeout>[,<retrycnt>]]`: `OK`, then
    /// the `+HTTPTOFS: <status>,<len>` result (see
    /// [`SimConfig::file_download_status`]).
    fn httptofs(&mut self, args: &str) {
        fn quoted(field: Option<&str>) -> Option<&str> {
            field
                .and_then(|field| field.strip_prefix('"'))
                .and_then(|field| field.strip_suffix('"'))
                .filter(|inner| !inner.is_empty() && !inner.contains('"'))
        }
        let mut fields = args.split(',');
        let (url, path) = (quoted(fields.next()), quoted(fields.next()));
        let numbers_ok = fields.all(|field| field.parse::<u32>().is_ok());
        let (Some(url), Some(path)) = (url, path) else {
            self.error();
            return;
        };
        if !numbers_ok || url.len() > 255 || path.len() > 127 {
            self.error();
            return;
        }
        self.ok();
        if self.pdp_active && self.config.drop_pdp_on_request {
            self.pdp_active = false;
            self.http_connected = false;
            self.info(format_args!("+APP PDP: 0,DEACTIVE"));
            return;
        }
        let status = if self.pdp_active {
            self.config.file_download_status
        } else {
            Some(601)
        };
        match status {
            Some(200) => {
                let len = self.config.file_download_len;
                if path == XTRA_FILE_PATH {
                    self.xtra_downloaded = true;
                }
                self.stats.file_downloads += 1;
                self.info(format_args!("+HTTPTOFS: 200,{len}"));
            }
            Some(status) => self.info(format_args!("+HTTPTOFS: {status},0")),
            None => {}
        }
    }

    /// `AT+SHREQ="<path>",<type>`: `GET` (1) and `POST` (3).
    fn shreq(&mut self, args: &str) {
        let method = match args
            .rsplit_once(',')
            .and_then(|(_, code)| code.trim().parse::<u8>().ok())
        {
            Some(1) => HttpMethod::Get,
            Some(3) => HttpMethod::Post,
            _ => {
                self.error();
                return;
            }
        };
        if !self.http_connected {
            self.error();
            return;
        }
        self.stats.http_requests += 1;
        if self.config.drop_pdp_on_request {
            self.drop_pdp();
            return;
        }
        self.http_method = Some(method);
        let status = match method {
            HttpMethod::Get => {
                self.stats.http_get_requests += 1;
                self.config.http_get_status
            }
            HttpMethod::Post | HttpMethod::Put => {
                self.response_status.unwrap_or(self.config.http_status)
            }
        };
        let len = self.body_len();
        let name = method.as_str();
        self.ok();
        self.info(format_args!("+SHREQ: \"{name}\",{status},{len}"));
    }

    /// The network drops the data session: the HTTP session goes with it,
    /// the pending command fails.
    fn drop_pdp(&mut self) {
        self.pdp_active = false;
        self.http_connected = false;
        self.info(format_args!("+APP PDP: 0,DEACTIVE"));
        self.error();
    }

    /// The body of the current `POST` response.
    fn response_body(&self) -> &[u8] {
        match self.response_status {
            Some(_) => self.response.get(..self.response_len).unwrap_or(&[]),
            None => self.config.http_body,
        }
    }

    const fn serving_get(&self) -> bool {
        matches!(self.http_method, Some(HttpMethod::Get))
    }

    /// Length of the current response body.
    fn body_len(&self) -> usize {
        if self.serving_get() {
            self.config.http_get_body.len()
        } else {
            self.response_body().len()
        }
    }

    /// Byte `index` of the current response body, as sent.
    fn body_byte(&self, index: usize) -> Option<u8> {
        if !self.serving_get() {
            return self.response_body().get(index).copied();
        }
        let byte = self.config.http_get_body.byte(index)?;
        let corrupt = self
            .config
            .get_corrupt_at
            .and_then(|at| usize::try_from(at).ok())
            == Some(index);
        Some(if corrupt { byte ^ 0x01 } else { byte })
    }

    /// `AT+SHREAD=<offset>,<len>`: up to `len` bytes from `offset`. Like the
    /// SIM7080G, an offset past the end or a zero length is an `ERROR`.
    fn shread(&mut self, args: &str) {
        let mut fields = args
            .split(',')
            .map(|field| field.trim().parse::<usize>().ok());
        let (Some(Some(offset)), Some(Some(requested)), None) =
            (fields.next(), fields.next(), fields.next())
        else {
            self.error();
            return;
        };
        let total = self.body_len();
        if !self.http_connected || requested == 0 || offset >= total {
            self.error();
            return;
        }
        let len = requested.min(total - offset);
        if self.serving_get() {
            let drop_at = self
                .config
                .get_drop_pdp_at
                .and_then(|at| usize::try_from(at).ok());
            if drop_at.is_some_and(|at| (offset..offset + len).contains(&at)) {
                self.config.get_drop_pdp_at = None;
                self.drop_pdp();
                return;
            }
            self.stats.http_get_bytes += len;
        }
        // Copied out first: the response and the RX queue are both fields of
        // `self`.
        let mut chunk = [0_u8; 512];
        let mut sent = 0;
        if !self.config.shread_before_ok {
            self.ok();
        }
        self.info(format_args!("+SHREAD: {len}"));
        while sent < len {
            let start = offset + sent;
            let step = (len - sent).min(chunk.len());
            let mut copied = 0;
            for (index, slot) in (start..start + step).zip(chunk.iter_mut()) {
                let Some(byte) = self.body_byte(index) else {
                    break;
                };
                *slot = byte;
                copied += 1;
            }
            self.rx.push(chunk.get(..copied).unwrap_or(&[]));
            if copied == 0 {
                break;
            }
            sent += copied;
        }
        self.rx.push(b"\r\n");
        if self.config.shread_before_ok {
            self.ok();
        }
        self.stats.http_reads += 1;
    }
}

/// The simulated modem. Hand [`SimModem::uart`] and [`SimModem::control`]
/// to [`crate::Modem::new`]; inspect it afterwards through `&self`.
pub struct SimModem {
    core: RefCell<SimCore>,
}

impl fmt::Debug for SimModem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SimModem")
            .field("snapshot", &self.snapshot())
            .finish_non_exhaustive()
    }
}

impl SimModem {
    /// A simulated modem, powered off unless `config.start_running`.
    #[must_use]
    pub const fn new(config: SimConfig) -> Self {
        Self {
            core: RefCell::new(SimCore::new(config)),
        }
    }

    /// The UART end.
    #[must_use]
    pub const fn uart(&self) -> SimUart<'_> {
        SimUart(self)
    }

    /// The PWRKEY / `DC3` / `BLDO2` / clock end.
    #[must_use]
    pub const fn control(&self) -> SimControl<'_> {
        SimControl(self)
    }

    fn with<R>(&self, f: impl FnOnce(&mut SimCore) -> R) -> Result<R, SimControlError> {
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
                gnss_constellations: GnssConstellations::GPS_ONLY,
                xtra_enabled: false,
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
    pub fn configure(&self, update: impl FnOnce(&mut SimConfig)) {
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
pub struct SimUart<'a>(&'a SimModem);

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
pub struct SimControl<'a>(&'a SimModem);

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
    use crate::gnss::{CGNSXTRA_PREFIX, XtraStatus};
    use crate::modem::Modem;

    #[test]
    fn a_stalled_xtra_engine_answers_minus_two_until_a_cold_start() {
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
        assert_eq!(
            block_on(modem.query_xtra_status()),
            Err(ModemError::UnexpectedResponse)
        );

        // Refused while the engine is off; the state survives a power cycle.
        assert_eq!(
            block_on(modem.exec_ok(b"AT+CGNSCOLD")),
            Err(ModemError::CommandFailed)
        );
        let (off, _) = block_on(modem.power_off());
        let mut modem = block_on(off.power_on()).unwrap();
        assert!(sim.snapshot().xtra_stalled);
        assert_eq!(sim.stats().gnss_cold_starts, 0);

        // With the engine on, the cold start purges the stalled state and the
        // file in the engine.
        assert_eq!(block_on(modem.exec_ok(b"AT+CGNSPWR=1")), Ok(()));
        assert_eq!(block_on(modem.exec_ok(b"AT+CGNSCOLD")), Ok(()));
        assert_eq!(sim.stats().gnss_cold_starts, 1);
        let snapshot = sim.snapshot();
        assert!(!snapshot.xtra_stalled && snapshot.gnss_on);
        assert_eq!(snapshot.xtra_file, None);
        assert_eq!(block_on(modem.query_xtra_stalled()), Ok(false));
        assert_eq!(block_on(modem.query_xtra_status()), Ok(XtraStatus::Missing));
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
