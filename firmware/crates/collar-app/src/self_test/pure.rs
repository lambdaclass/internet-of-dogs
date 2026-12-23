//! Self-tests of pure logic: no simulator, no I/O, no `await`.
//!
//! - [`storage_header`], [`record_codecs`]: the flash record header, and the
//!   telemetry-fix and device-configuration records.
//! - [`rtc_state`]: CRC32-protected RTC state round trip, and rejection of
//!   every single-bit flip.
//! - [`gnss_json`]: a literal `+CGNSINF` line through [`parse_cgnsinf`], the
//!   fix-quality gates and [`encode_telemetry_json`], compared byte for byte
//!   with the expected backend JSON (exercises the Xtensa float formatting).
//! - [`config_downlink`]: a real-shaped `201` batch answer, fed in odd-sized
//!   chunks through the streaming [`ConfigExtractor`]; the root `"config"`
//!   member (not the decoys inside the echoed rows) must decode to v2/Live.
//! - [`reconcile`]: [`RtcState::reconcile_sleep`] on time, early (clamped to
//!   the pre-sleep clock), late and saturating, and the [`SleepMeta`] codec.
//! - [`panic_codes`]: [`panic_location_code`] stays above the reserved codes
//!   and separates lines.
//! - [`boot_loop_breaker`]: three crashes recorded the way the panic handler
//!   does trip the breaker; the 900 s cooldown sleep, reconciled on the
//!   deep-sleep wake, clears it.

use core::fmt::from_fn;

use sim7080g::{
    ConfigExtractor, GnssCriteria, SAFE_BATCH_BODY_BYTES, SHREAD_CHUNK_BYTES,
    encode_telemetry_json, parse_cgnsinf,
};
use storage::codec::{CONFIG_RECORD_LEN, FIX_RECORD_MAX_LEN};
use storage::{RecordKind, StoredRecordHeader};
use tracker_core::rtc_state::{BOOT_LOOP_SLEEP_S, BOOT_LOOP_WINDOW_S};
use tracker_core::{
    BackoffState, BatteryPercent, BatteryTier, Coordinates, DeviceConfig, FixError, ResetCause,
    RtcState, SleepMeta, TelemetryFix, TrackingMode, UnixTime, panic_code, panic_location_code,
};

use super::Runner;
use crate::Progress;

/// Runs every test of this module.
pub fn run<P: Progress>(runner: &mut Runner<'_, P>) {
    runner.check("storage header", storage_header());
    runner.check("RTC state", rtc_state());
    runner.check("record codecs", record_codecs());
    runner.check_with(
        "+CGNSINF -> JSON",
        gnss_json().map(|len| from_fn(move |f| write!(f, "{len} B body"))),
    );
    runner.check_with(
        "config downlink",
        config_downlink()
            .map(|scanned| from_fn(move |f| write!(f, "{scanned} B scanned, root v2 live"))),
    );
    runner.check("deep-sleep clock reconciliation", reconcile());
    runner.check("panic location codes", panic_codes());
    runner.check("boot-loop breaker", boot_loop_breaker());
}

// ---------------------------------------------------------------------------
// Codecs
// ---------------------------------------------------------------------------

/// Round-trips a flash record header through its codec.
///
/// # Errors
///
/// What went wrong.
pub fn storage_header() -> Result<(), &'static str> {
    let header =
        StoredRecordHeader::new(RecordKind::Telemetry, 32).map_err(|_| "header refused")?;
    if StoredRecordHeader::decode(&header.encode()) != Ok(header) {
        return Err("round trip mismatch");
    }
    Ok(())
}

/// The canned fix: a position, a date, and every optional field set.
pub(super) fn sample_fix() -> Result<TelemetryFix, FixError> {
    let coordinates = Coordinates::from_microdegrees(-34_603_700, -58_381_600)?;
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

// ---------------------------------------------------------------------------
// Backend protocol
// ---------------------------------------------------------------------------

/// Device UUID used by the self-tests.
pub(super) const SELF_TEST_DEVICE_ID: [u8; 16] = [
    0x3f, 0x2a, 0x6c, 0x1e, 0x9b, 0x4d, 0x4f, 0x8a, 0xa1, 0x52, 0x0e, 0x7c, 0x45, 0xd3, 0x90, 0x6b,
];

/// A 3D fix as the SIM7080G reports it: 18 fields, HDOP 1.1, HPA 15.9 m.
const CGNSINF_LINE: &str = "+CGNSINF: 1,1,20261214143000.000,-34.603700,-58.381600,25.500,\
                            4.500,90.0,0,,1.1,1.6,1.2,,12,,15.9,19.3";

/// The `POST /api/v1/telemetry` body expected for `CGNSINF_LINE`.
const EXPECTED_JSON: &str = concat!(
    r#"{"device_id":"3f2a6c1e-9b4d-4f8a-a152-0e7c45d3906b","#,
    r#""recorded_at":"2026-12-14T14:30:00Z","#,
    r#""latitude":-34.603700,"longitude":-58.381600,"#,
    r#""altitude_m":25.5,"accuracy_m":15.9,"speed_mps":1.25}"#
);

/// Parses `CGNSINF_LINE`, gates the fix and encodes it; the JSON must
/// equal `EXPECTED_JSON`. Returns the body length.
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

/// One echoed telemetry row of a batch answer. Its nested `"config"` member
/// is a decoy: only the root member counts.
macro_rules! echoed_row {
    () => {
        concat!(
            r#"{"device_id":"3f2a6c1e-9b4d-4f8a-a152-0e7c45d3906b","#,
            r#""recorded_at":"2026-12-14T14:30:00Z","received_at":"2026-12-14T14:30:01.204Z","#,
            r#""latitude":-34.6037,"longitude":-58.3816,"altitude_m":25.5,"accuracy_m":15.9,"#,
            r#""speed_mps":1.25,"battery_pct":null,"signal_rssi":null,"#,
            r#""config":{"config_version":99,"tracking_mode":"eco"}}"#
        )
    };
}

/// A `201` answer to `POST /api/v1/telemetry/batch` as the backend shapes
/// it (key order included), long enough to need several `AT+SHREAD` chunks.
pub(super) const CREATED_RESPONSE: &str = concat!(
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
    r#""gnss_timeout_warm_s":75,"gnss_timeout_cold_s":90,"max_batches_per_wake":8}}"#
);

const _: () = assert!(
    CREATED_RESPONSE.len() > 2 * SHREAD_CHUNK_BYTES,
    "the self-test answer must span at least three AT+SHREAD chunks"
);

/// `true` for the configuration `CREATED_RESPONSE` carries.
pub(super) fn is_expected_config(config: &DeviceConfig) -> bool {
    config.device_id == SELF_TEST_DEVICE_ID
        && config.config_version == 2
        && config.tracking_mode == TrackingMode::Live
        && config.live_interval_s == 30
        && config.validate().is_ok()
}

/// Streams `CREATED_RESPONSE` through [`ConfigExtractor`] in 97-byte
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

// ---------------------------------------------------------------------------
// Deep sleep, panics and the boot-loop breaker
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
