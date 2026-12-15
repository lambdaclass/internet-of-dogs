//! On-target self-tests.
//!
//! They run the hardware-agnostic code on the Xtensa target, so the real
//! toolchain compiles, links and executes it before later milestones wire it
//! to the radio, the PMU rails and the SPI flash.
//!
//! Milestone 1:
//!
//! - [`rtc_state`]: CRC32-protected RTC state round trip, and rejection of
//!   every single-bit flip.
//! - [`record_codecs`]: telemetry-fix and device-configuration records.
//! - [`dry_run_wake`]: one full [`run_wake_cycle`] over a [`TelemetryQueue`]
//!   and a [`ConfigStore`] on RAM-backed NOR flash ([`SimNorFlash`]), with a
//!   canned GNSS fix, a loopback uplink and the caller's battery reader. No
//!   RF is powered and the SPI flash is not touched.
//!
//! Milestone 2 (drivers against simulators; no modem pin or PMU register of
//! the real board is touched):
//!
//! - [`gnss_json`]: a literal `+CGNSINF` line through [`parse_cgnsinf`], the
//!   fix-quality gates and [`encode_telemetry_json`], compared byte for byte
//!   with the expected backend JSON (exercises the Xtensa float formatting).
//! - [`modem_round_trip`]: one complete duty cycle through the `Modem`
//!   typestate over the simulated SIM7080G (`sim7080g::sim::SimModem`):
//!   power on, GNSS fix, LTE-M attach, HTTPS POST, detach, power off.
//! - [`pmu_bring_up`]: `init_t_sim7080g_s3` on the simulated AXP2101
//!   register file (`axp2101::sim::SimPmu`), checking that DC1 is never
//!   touched and that a BLDO1 disable is refused before any I2C traffic.
//!
//! Milestone 3 (the backend protocol, still against simulators):
//!
//! - [`config_downlink`]: a real-shaped `201` batch answer, fed in odd-sized
//!   chunks through the streaming [`ConfigExtractor`]; the root `"config"`
//!   member (not the decoys inside the echoed rows) must decode to v2/Live.
//! - [`session_round_trip`]: the `tracker-core` port adapters
//!   (`sim7080g::ModemSession`) over the simulated SIM7080G: GNSS fix,
//!   `POST /api/v1/telemetry/batch`, the >1 KiB answer read back with
//!   chunked `AT+SHREAD=<offset>,<len>`, the piggybacked config adopted, and
//!   a graceful power-off with both rails off.
//!
//! Milestone 4 (deep-sleep bookkeeping, pure logic and the simulated PMU;
//! the real RTC memory is not touched):
//!
//! - [`reconcile`]: [`RtcState::reconcile_sleep`] on time, early (clamped to
//!   the pre-sleep clock), late and saturating, and the [`SleepMeta`] codec.
//! - [`panic_codes`]: [`panic_location_code`] stays above the reserved codes
//!   and separates lines.
//! - [`boot_loop_breaker`]: three crashes recorded the way the panic handler
//!   does trip the breaker; the 900 s cooldown sleep, reconciled on the
//!   deep-sleep wake, clears it.
//! - [`pmu_irq`]: the AXP2101 interrupt enable and the write-1-to-clear
//!   status registers on `SimPmu`: only pending bits are written back, the
//!   `IRQ` line is released, DC1 is never touched.

use core::cell::RefCell;
use core::convert::Infallible;
use core::ops::Range;

use axp2101::register::DC1_VOLTAGE_ADDR;
use axp2101::sim::SimPmu;
use axp2101::{Axp2101, ControllableRail, IrqMask, RailError};
use embassy_time::Instant;
use sim7080g::sim::{SimConfig, SimModem};
use sim7080g::{
    CellularConfig, ConfigExtractor, GnssCriteria, HttpEndpoint, Modem, ModemSession, ModemSlot,
    SAFE_BATCH_BODY_BYTES, SHREAD_CHUNK_BYTES, SessionSettings, TELEMETRY_PATH, TlsConfig,
    encode_telemetry_json, parse_cgnsinf,
};
use storage::codec::{CONFIG_RECORD_LEN, FIX_RECORD_MAX_LEN};
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash};
use storage::{ConfigStore, StorageError, TelemetryQueue};
use tracker_core::ports::{
    BatteryReader, PositionSource, TelemetryUplink, UplinkResponse, WakeClock,
};
use tracker_core::rtc_state::{BOOT_LOOP_SLEEP_S, BOOT_LOOP_WINDOW_S};
use tracker_core::{
    BackoffState, BatteryPercent, BatteryTier, Coordinates, DeviceConfig, FixError, MicroDegrees,
    ResetCause, RtcState, SleepMeta, TelemetryFix, TrackingMode, UnixTime, UploadOutcome,
    WakePorts, WakeSummary, panic_code, panic_location_code, run_wake_cycle,
};

/// RAM stand-in for the flash partitions: two 4 KiB sectors for the queue,
/// two for the configuration.
type RamFlash = SimNorFlash<{ 4 * SECTOR_SIZE }>;
const QUEUE_REGION: Range<u32> = 0..(2 * SECTOR_SIZE) as u32;
const CONFIG_REGION: Range<u32> = (2 * SECTOR_SIZE) as u32..(4 * SECTOR_SIZE) as u32;

/// The canned fix: a position, a date, and every optional field set.
fn sample_fix() -> Result<TelemetryFix, FixError> {
    let coordinates = Coordinates::new(
        MicroDegrees::new(-34_603_700),
        MicroDegrees::new(-58_381_600),
    )?;
    TelemetryFix::new(coordinates, UnixTime::from_secs(1_765_000_000))
        .with_altitude_m(25.0)?
        .with_accuracy_m(4.5)?
        .with_speed_mps(1.25)
        .map(|fix| {
            fix.with_battery(BatteryPercent::saturating(77))
                .with_signal_rssi_dbm(-87)
        })
}

/// Round-trips a non-default [`RtcState`] and checks that each of its
/// `8 * ENCODED_LEN` single-bit corruptions is rejected.
///
/// # Errors
///
/// What went wrong.
pub fn rtc_state() -> Result<(), &'static str> {
    let state = RtcState {
        boot_count: 42,
        monotonic_secs: 123_456,
        last_battery_tier: BatteryTier::Low,
        last_fix: sample_fix().ok().map(|fix| fix.coordinates()),
        stationary_streak: 3,
        backoff: BackoffState::from_parts(2, 123_700),
        last_known_utc: Some(UnixTime::from_secs(1_765_000_000)),
        ..RtcState::DEFAULT
    };
    let bytes = state.encode();
    if RtcState::decode(&bytes) != Ok(state) {
        return Err("round trip mismatch");
    }
    for bit in 0..RtcState::ENCODED_LEN * 8 {
        let mut corrupted = bytes;
        if let Some(byte) = corrupted.get_mut(bit / 8) {
            *byte ^= 1 << (bit % 8);
        }
        if RtcState::decode(&corrupted).is_ok() {
            return Err("single-bit flip not detected");
        }
    }
    Ok(())
}

/// Round-trips a fully populated fix and the default configuration through
/// their flash record codecs.
///
/// # Errors
///
/// What went wrong.
pub fn record_codecs() -> Result<(), &'static str> {
    let fix = sample_fix().map_err(|_| "sample fix rejected")?;
    let mut record = [0_u8; FIX_RECORD_MAX_LEN];
    let len = storage::encode_fix(&fix, &mut record).map_err(|_| "fix encode failed")?;
    let decoded = record
        .get(..len)
        .ok_or("fix record length out of range")
        .and_then(|bytes| storage::decode_fix(bytes).map_err(|_| "fix decode failed"))?;
    if decoded != fix {
        return Err("fix round trip mismatch");
    }

    let mut record = [0_u8; CONFIG_RECORD_LEN];
    let len = storage::encode_config(&DeviceConfig::DEFAULT, &mut record)
        .map_err(|_| "config encode failed")?;
    let decoded = record
        .get(..len)
        .ok_or("config record length out of range")
        .and_then(|bytes| storage::decode_config(bytes).map_err(|_| "config decode failed"))?;
    if decoded != DeviceConfig::DEFAULT {
        return Err("config round trip mismatch");
    }
    Ok(())
}

/// Result of [`dry_run_wake`].
pub struct DryRun {
    /// The controller's account of the wake.
    pub summary: WakeSummary,
    /// Fixes left in the queue afterwards (0 expected: the loopback uplink
    /// accepts everything).
    pub queued_after: usize,
    /// The configuration loaded back from the RAM config store.
    pub config: DeviceConfig,
}

/// Runs one wake cycle against RAM-backed storage and stub radios.
///
/// # Errors
///
/// A storage error from the RAM flash (a bug: it cannot fail physically).
pub async fn dry_run_wake<B: BatteryReader>(battery: &mut B) -> Result<DryRun, StorageError> {
    let mut config_store = ConfigStore::new(RamFlash::new(), CONFIG_REGION)?;
    config_store.save(&DeviceConfig::DEFAULT).await?;
    let config = config_store.load().await?.unwrap_or(DeviceConfig::DEFAULT);

    let mut queue = TelemetryQueue::new(config_store.into_flash(), QUEUE_REGION)?;
    let mut rtc = RtcState::DEFAULT;
    let summary = run_wake_cycle(
        &mut rtc,
        &config,
        WakePorts {
            gnss: &mut CannedGnss,
            uplink: &mut LoopbackUplink,
            queue: &mut queue,
            battery,
            clock: &mut UptimeClock(Instant::now()),
        },
    )
    .await;
    let queued_after = queue.len().await?;
    Ok(DryRun {
        summary,
        queued_after,
        config,
    })
}

/// GNSS stand-in: reports [`sample_fix`] at once.
struct CannedGnss;

impl PositionSource for CannedGnss {
    type Error = FixError;

    async fn acquire_fix(&mut self, _timeout_s: u32) -> Result<TelemetryFix, FixError> {
        sample_fix()
    }
}

/// Uplink stand-in: acknowledges every batch without transmitting.
struct LoopbackUplink;

impl TelemetryUplink for LoopbackUplink {
    type Error = Infallible;

    async fn upload(&mut self, _batch: &[TelemetryFix]) -> Result<UplinkResponse, Infallible> {
        Ok(UplinkResponse::new(UploadOutcome::Accepted))
    }
}

/// Wake clock on the Embassy time driver.
struct UptimeClock(Instant);

impl WakeClock for UptimeClock {
    fn elapsed_s(&mut self) -> u32 {
        u32::try_from(self.0.elapsed().as_secs()).unwrap_or(u32::MAX)
    }
}

// ---------------------------------------------------------------------------
// Milestone 2
// ---------------------------------------------------------------------------

/// Device UUID used by the M2 self-tests.
const SELF_TEST_DEVICE_ID: [u8; 16] = [
    0x3f, 0x2a, 0x6c, 0x1e, 0x9b, 0x4d, 0x4f, 0x8a, 0xa1, 0x52, 0x0e, 0x7c, 0x45, 0xd3, 0x90, 0x6b,
];

/// A 3D fix as the SIM7080G reports it (HDOP 1.1, 9 satellites used).
const CGNSINF_LINE: &str = "+CGNSINF: 1,1,20261214143000.000,-34.603700,-58.381600,25.500,\
                            4.500,90.0,1,,1.1,1.6,1.2,,12,9,,,38,,";

/// The `POST /api/v1/telemetry` body expected for [`CGNSINF_LINE`].
const EXPECTED_JSON: &str = concat!(
    r#"{"device_id":"3f2a6c1e-9b4d-4f8a-a152-0e7c45d3906b","#,
    r#""recorded_at":"2026-12-14T14:30:00Z","#,
    r#""latitude":-34.603700,"longitude":-58.381600,"#,
    r#""altitude_m":25.5,"accuracy_m":5.5,"speed_mps":1.25}"#
);

/// Endpoint used against the simulated modem (nothing leaves the board).
const SELF_TEST_ENDPOINT: HttpEndpoint<'static> = HttpEndpoint {
    base_url: "https://api.pet-tracker.test",
    tls: TlsConfig::Tls12 {
        ca_cert_name: "ca.pem",
    },
    bearer_token: Some("self-test"),
};

/// Parses [`CGNSINF_LINE`], gates the fix and encodes it; the JSON must
/// equal [`EXPECTED_JSON`]. Returns the body length.
///
/// # Errors
///
/// The first mismatch.
pub fn gnss_json() -> Result<usize, &'static str> {
    let sample = parse_cgnsinf(CGNSINF_LINE).map_err(|_| "+CGNSINF parse failed")?;
    let fix = GnssCriteria::DEFAULT
        .evaluate(&sample)
        .map_err(|_| "fix rejected by the quality gates")?;
    let coordinates = fix.coordinates();
    if coordinates.latitude().get() != -34_603_700 || coordinates.longitude().get() != -58_381_600 {
        return Err("coordinates mismatch");
    }
    if fix.recorded_at() != UnixTime::from_secs(1_797_258_600) {
        return Err("UTC conversion mismatch");
    }

    let mut out = [0_u8; SAFE_BATCH_BODY_BYTES];
    let len = encode_telemetry_json(&SELF_TEST_DEVICE_ID, &fix, &mut out)
        .map_err(|_| "JSON encode failed")?;
    if out.get(..len) != Some(EXPECTED_JSON.as_bytes()) {
        return Err("JSON mismatch");
    }
    Ok(len)
}

/// Outcome of [`modem_round_trip`].
pub struct ModemRun {
    /// HTTP status returned by the simulated backend.
    pub http_status: u16,
    /// Bytes POSTed.
    pub body_len: usize,
    /// AT command lines the simulator received.
    pub at_commands: u32,
    /// Virtual time the cycle took, milliseconds.
    pub virtual_ms: u64,
}

/// Runs one duty cycle through the `Modem` typestate over the simulated
/// SIM7080G and checks the uploaded body and the final power state.
///
/// # Errors
///
/// The failing step.
pub async fn modem_round_trip() -> Result<ModemRun, &'static str> {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let off = Modem::new(sim.uart(), sim.control());

    let idle = off.power_on().await.map_err(|_| "power_on failed")?;
    let mut gnss = idle.start_gnss().await.map_err(|_| "start_gnss failed")?;
    let fix = gnss
        .acquire_fix(&GnssCriteria::DEFAULT, 30_000)
        .await
        .map_err(|_| "acquire_fix failed")?;
    let idle = gnss.stop_gnss().await.map_err(|_| "stop_gnss failed")?;
    let (mut cellular, _attach) = idle
        .attach_cellular(&CellularConfig::new("iot.example"))
        .await
        .map_err(|_| "attach_cellular failed")?;

    let mut body = [0_u8; SAFE_BATCH_BODY_BYTES];
    let len = encode_telemetry_json(&SELF_TEST_DEVICE_ID, &fix, &mut body)
        .map_err(|_| "JSON encode failed")?;
    let body = body.get(..len).ok_or("JSON length out of range")?;
    let response = cellular
        .http_post_json(&SELF_TEST_ENDPOINT, TELEMETRY_PATH, body, &mut [])
        .await
        .map_err(|_| "http_post_json failed")?;
    let mut sent = [0_u8; SAFE_BATCH_BODY_BYTES];
    let sent_len = sim.last_body(&mut sent);
    if sent.get(..sent_len) != Some(body) {
        return Err("uploaded body differs from the encoded one");
    }

    let idle = cellular
        .detach_cellular()
        .await
        .map_err(|_| "detach_cellular failed")?;
    let (_off, shutdown) = idle.power_off().await;
    let snapshot = sim.snapshot();
    if !(shutdown.graceful && shutdown.rails_off) || snapshot.dc3 || snapshot.antenna {
        return Err("modem not powered down cleanly");
    }
    Ok(ModemRun {
        http_status: response.status,
        body_len: len,
        at_commands: sim.stats().commands,
        virtual_ms: snapshot.now_ms,
    })
}

/// Runs the board bring-up on the simulated AXP2101. Returns the number of
/// register writes it made.
///
/// # Errors
///
/// The violated invariant.
pub async fn pmu_bring_up() -> Result<usize, &'static str> {
    let mut pmu = Axp2101::new(SimPmu::new());
    pmu.init_t_sim7080g_s3()
        .await
        .map_err(|_| "init_t_sim7080g_s3 failed")?;
    let mut bus = pmu.release();
    let writes = bus.write_count();
    if bus.writes().iter().any(|w| w.addr == DC1_VOLTAGE_ADDR) || bus.dc1_violated() {
        return Err("DC1 touched");
    }

    bus.clear_log();
    let mut pmu = Axp2101::new(bus);
    let refused = matches!(
        pmu.set_rail_enabled(ControllableRail::Bldo1, false).await,
        Err(axp2101::Error::Rail(RailError::Protected(
            ControllableRail::Bldo1
        )))
    );
    let bldo1_on = pmu
        .rail_enabled(ControllableRail::Bldo1)
        .await
        .map_err(|_| "rail read failed")?;
    let dc3_on = pmu
        .rail_enabled(ControllableRail::Dc3)
        .await
        .map_err(|_| "rail read failed")?;
    let bus = pmu.release();
    // Two reads (BLDO1, DC3) and nothing for the refused disable.
    if !refused || bus.transactions() != 2 || bus.write_count() != 0 {
        return Err("BLDO1 disable not refused before I2C");
    }
    if !bldo1_on || dc3_on {
        return Err("unexpected rail state after bring-up");
    }
    Ok(writes)
}

// ---------------------------------------------------------------------------
// Milestone 3
// ---------------------------------------------------------------------------

/// One echoed telemetry row of a batch answer. Its nested `"config"` member
/// is a decoy: only the root member counts.
macro_rules! echoed_row {
    () => {
        concat!(
            r#"{"device_id":"3f2a6c1e-9b4d-4f8a-a152-0e7c45d3906b","#,
            r#""recorded_at":"2026-12-14T14:30:00Z","received_at":"2026-12-14T14:30:01.204Z","#,
            r#""latitude":-34.6037,"longitude":-58.3816,"altitude_m":25.5,"accuracy_m":5.5,"#,
            r#""speed_mps":1.25,"battery_pct":null,"signal_rssi":null,"#,
            r#""config":{"config_version":99,"tracking_mode":"eco"}}"#
        )
    };
}

/// A `201` answer to `POST /api/v1/telemetry/batch` as the backend shapes
/// it (key order included), long enough to need several `AT+SHREAD` chunks.
const CREATED_RESPONSE: &str = concat!(
    r#"{"accepted":1,"duplicates":0,"telemetry":["#,
    echoed_row!(),
    ",",
    echoed_row!(),
    ",",
    echoed_row!(),
    r#"],"geofence_status":[{"zone":"Home Yard","inside":true}],"alerts_triggered":[],"#,
    r#""config":{"device_id":"3f2a6c1e-9b4d-4f8a-a152-0e7c45d3906b","config_version":2,"#,
    r#""tracking_mode":"live","normal_interval_s":300,"live_interval_s":30,"#,
    r#""eco_interval_s":900,"stationary_max_interval_s":1800,"stationary_radius_m":25,"#,
    r#""gnss_timeout_warm_s":45,"gnss_timeout_cold_s":90,"max_batches_per_wake":8}}"#
);

const _: () = assert!(
    CREATED_RESPONSE.len() > 2 * SHREAD_CHUNK_BYTES,
    "the self-test answer must span at least three AT+SHREAD chunks"
);

/// `true` for the configuration [`CREATED_RESPONSE`] carries.
fn is_expected_config(config: &DeviceConfig) -> bool {
    config.device_id == SELF_TEST_DEVICE_ID
        && config.config_version == 2
        && config.tracking_mode == TrackingMode::Live
        && config.live_interval_s == 30
        && config.validate().is_ok()
}

/// Streams [`CREATED_RESPONSE`] through [`ConfigExtractor`] in 97-byte
/// chunks. Returns the bytes scanned before the root object closed.
///
/// # Errors
///
/// The first mismatch.
pub fn config_downlink() -> Result<usize, &'static str> {
    let mut extractor = ConfigExtractor::new();
    for chunk in CREATED_RESPONSE.as_bytes().chunks(97) {
        extractor.feed(chunk);
    }
    if !extractor.is_finished() {
        return Err("root object not closed");
    }
    let config = extractor
        .finish()
        .map_err(|_| "root \"config\" not extracted")?;
    if !is_expected_config(&config) {
        return Err("wrong config (decoy taken?)");
    }
    Ok(extractor.scanned())
}

/// Outcome of [`session_round_trip`].
pub struct SessionRun {
    /// HTTP status of the batch upload.
    pub http_status: u16,
    /// `AT+SHREAD` commands that read the answer.
    pub reads: u16,
    /// Answer length.
    pub response_len: usize,
    /// `config_version` adopted from the answer.
    pub config_version: u32,
    /// Virtual time the session took, milliseconds.
    pub virtual_ms: u64,
}

/// One fix and one batch upload through the `tracker-core` port adapters
/// over the simulated SIM7080G, then a graceful power-off.
///
/// # Errors
///
/// The failing step.
pub async fn session_round_trip() -> Result<SessionRun, &'static str> {
    let sim = SimModem::new(SimConfig::DEFAULT);
    if !sim.set_http_response(201, CREATED_RESPONSE.as_bytes()) {
        return Err("answer exceeds the simulator buffer");
    }
    let slot = RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())));
    let session = ModemSession::new(
        &slot,
        SessionSettings::new(
            SELF_TEST_DEVICE_ID,
            SELF_TEST_ENDPOINT,
            CellularConfig::new("iot.example"),
        ),
    );

    let fix = session
        .position_source()
        .acquire_fix(30)
        .await
        .map_err(|_| "GNSS fix failed")?;
    let response = session
        .uplink()
        .upload(&[fix])
        .await
        .map_err(|_| "batch upload failed")?;
    if response.outcome != UploadOutcome::Accepted || response.fixes_sent != Some(1) {
        return Err("upload not acknowledged");
    }
    let config = response
        .config_update
        .ok_or("piggybacked config not parsed")?;
    if !is_expected_config(&config) {
        return Err("wrong piggybacked config");
    }
    let stats = session.stats();
    let expected_reads = CREATED_RESPONSE.len().div_ceil(SHREAD_CHUNK_BYTES);
    if usize::from(stats.last_reads) != expected_reads {
        return Err("answer not read in AT+SHREAD chunks");
    }

    let shutdown = session.power_off().await.map_err(|_| "power_off failed")?;
    let snapshot = sim.snapshot();
    if !(shutdown.graceful && shutdown.rails_off) || snapshot.dc3 || snapshot.antenna {
        return Err("modem not powered down cleanly");
    }
    Ok(SessionRun {
        http_status: stats.last_status.unwrap_or(0),
        reads: stats.last_reads,
        response_len: CREATED_RESPONSE.len(),
        config_version: config.config_version,
        virtual_ms: snapshot.now_ms,
    })
}

// ---------------------------------------------------------------------------
// Milestone 4
// ---------------------------------------------------------------------------

/// [`RtcState::reconcile_sleep`] in every direction, and a [`SleepMeta`]
/// round trip with single-bit-flip rejection.
///
/// # Errors
///
/// The first mismatch.
pub fn reconcile() -> Result<(), &'static str> {
    // The controller projected the clock to 1_000 + 300 before sleeping.
    let projected = RtcState {
        monotonic_secs: 1_300,
        ..RtcState::DEFAULT
    };
    let reconciled = |planned: u32, actual: u32, start: RtcState| {
        let mut state = start;
        state.reconcile_sleep(planned, actual);
        state.monotonic_secs
    };
    if reconciled(300, 300, projected) != 1_300 {
        return Err("on-time wake changed the clock");
    }
    if reconciled(300, 40, projected) != 1_040 {
        return Err("early wake not subtracted");
    }
    if reconciled(300, 0, projected) != 1_000 {
        return Err("early wake went below the pre-sleep clock");
    }
    if reconciled(300, 360, projected) != 1_360 {
        return Err("late wake not added");
    }
    let near_max = RtcState {
        monotonic_secs: u32::MAX - 10,
        ..RtcState::DEFAULT
    };
    if reconciled(0, 100, near_max) != u32::MAX {
        return Err("late wake did not saturate");
    }
    let short = RtcState {
        monotonic_secs: 5,
        ..RtcState::DEFAULT
    };
    if reconciled(300, 0, short) != 0 {
        return Err("early wake did not saturate at zero");
    }

    let meta = SleepMeta::before_sleep(300, 86_400);
    let bytes = meta.encode();
    if SleepMeta::decode(&bytes) != Ok(meta) {
        return Err("sleep meta round trip mismatch");
    }
    for bit in 0..SleepMeta::ENCODED_LEN * 8 {
        let mut corrupted = bytes;
        if let Some(byte) = corrupted.get_mut(bit / 8) {
            *byte ^= 1 << (bit % 8);
        }
        if SleepMeta::decode(&corrupted).is_ok() {
            return Err("sleep meta single-bit flip not detected");
        }
    }
    Ok(())
}

/// [`panic_location_code`] stays out of the reserved range and tells
/// neighbouring lines of one file apart.
///
/// # Errors
///
/// The first violation.
pub fn panic_codes() -> Result<(), &'static str> {
    let reserved = [
        panic_code::NONE,
        panic_code::PANIC_GENERIC,
        panic_code::WDT_RESET,
        panic_code::BROWNOUT_RESET,
    ];
    if reserved.iter().any(|&code| code > panic_code::RESERVED_MAX) {
        return Err("reserved code outside the reserved range");
    }
    let files = ["src/main.rs", "src/sleep.rs", "", file!()];
    for file in files {
        let mut previous = None;
        for line in [0, 1, 2, 42, line!(), u32::MAX] {
            let code = panic_location_code(file, line);
            if code < panic_code::FIRST_LOCATION_CODE {
                return Err("location code in the reserved range");
            }
            if previous == Some(code) {
                return Err("neighbouring lines share a code");
            }
            previous = Some(code);
        }
    }
    Ok(())
}

/// Three crashes recorded the way the panic handler records them (5 s into
/// three consecutive boots) trip the breaker; the cooldown sleep and its
/// reconciled deep-sleep wake clear it.
///
/// # Errors
///
/// The step that misbehaved.
pub fn boot_loop_breaker() -> Result<(), &'static str> {
    let mut state = RtcState {
        monotonic_secs: 10_000,
        ..RtcState::DEFAULT
    };
    let code = panic_location_code(file!(), line!());
    for crash in 1..=3_u8 {
        if state.is_boot_looping(state.monotonic_secs) {
            return Err("breaker open before the third crash");
        }
        if state.record_panic_at_uptime(5, code) != crash {
            return Err("panic count mismatch");
        }
        // The software reset that follows: nothing to reconcile, no fault.
        let effects = state.apply_boot(true, Some(SleepMeta::EMPTY), ResetCause::Software, 0);
        if effects.reconciled_sleep.is_some() || effects.hw_fault_recorded.is_some() {
            return Err("software reset treated as a sleep or a fault");
        }
    }
    if !state.is_boot_looping(state.monotonic_secs) || state.last_panic_code != code {
        return Err("three quick crashes did not trip the breaker");
    }

    let boots = state.boot_count;
    let sleep_s = state.begin_boot_loop_cooldown();
    if sleep_s != BOOT_LOOP_SLEEP_S || state.boot_count != boots.wrapping_add(1) {
        return Err("cooldown mismatch");
    }
    // The cooldown sleep, entered at RTC 50 s, wakes on time.
    let meta = SleepMeta::before_sleep(sleep_s, 50);
    let effects = state.apply_boot(
        true,
        Some(meta),
        ResetCause::DeepSleepWake,
        50 + BOOT_LOOP_SLEEP_S,
    );
    if effects.reconciled_sleep != Some((BOOT_LOOP_SLEEP_S, BOOT_LOOP_SLEEP_S)) {
        return Err("cooldown sleep not reconciled");
    }
    if state.is_boot_looping(state.monotonic_secs)
        || state.monotonic_secs
            < state
                .panic_window_start_s
                .saturating_add(BOOT_LOOP_WINDOW_S)
    {
        return Err("breaker still open after the cooldown");
    }
    Ok(())
}

/// The sleep-time PMU interrupt setup on the simulated AXP2101. Returns the
/// register writes it made.
///
/// # Errors
///
/// The violated expectation.
pub async fn pmu_irq() -> Result<usize, &'static str> {
    let mut pmu = Axp2101::new(SimPmu::new());
    pmu.set_irq_enable(IrqMask::SLEEP_WAKE_DEFAULTS)
        .await
        .map_err(|_| "IRQ enable failed")?;
    if pmu.irq_enabled().await != Ok(IrqMask::SLEEP_WAKE_DEFAULTS) {
        return Err("IRQ enable read-back mismatch");
    }
    let mut bus = pmu.release();
    // A charger plug-in (enabled) and a fuel-gauge warning (not enabled).
    let pending = IrqMask::VBUS_INSERT.union(IrqMask::WARNING_LEVEL1);
    bus.raise_irq(pending);
    if !bus.irq_line_asserted() {
        return Err("enabled event does not assert the IRQ line");
    }
    bus.clear_log();

    let mut pmu = Axp2101::new(bus);
    if pmu.clear_irq_status().await != Ok(pending) {
        return Err("clear did not return the pending events");
    }
    let bus = pmu.release();
    if bus.irq_status() != IrqMask::NONE || bus.irq_line_asserted() {
        return Err("events still pending after the clear");
    }
    // Two status registers had bits pending; each got exactly those bits.
    let [first, second, _] = pending.to_registers();
    let expected = [
        (axp2101::Register::IrqStatus1.addr(), first),
        (axp2101::Register::IrqStatus2.addr(), second),
    ];
    let writes = bus.writes();
    if writes.len() != expected.len()
        || writes
            .iter()
            .zip(expected)
            .any(|(write, (addr, bits))| write.addr != addr || write.after != bits)
    {
        return Err("write-1-to-clear wrote other bits or registers");
    }
    if bus.dc1_violated() {
        return Err("DC1 touched");
    }
    Ok(bus.write_count())
}
