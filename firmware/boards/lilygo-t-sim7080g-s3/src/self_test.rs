//! Milestone 1 on-target self-tests.
//!
//! They run the hardware-agnostic M1 code on the Xtensa target, so the real
//! toolchain compiles, links and executes it before M2 wires it to the radio
//! and the SPI flash:
//!
//! - [`rtc_state`]: CRC32-protected RTC state round trip, and rejection of
//!   every single-bit flip.
//! - [`record_codecs`]: telemetry-fix and device-configuration records.
//! - [`dry_run_wake`]: one full [`run_wake_cycle`] over a [`TelemetryQueue`]
//!   and a [`ConfigStore`] on RAM-backed NOR flash ([`SimNorFlash`]), with a
//!   canned GNSS fix, a loopback uplink and the caller's battery reader. No
//!   RF is powered and the SPI flash is not touched.

use core::convert::Infallible;
use core::ops::Range;

use embassy_time::Instant;
use storage::codec::{CONFIG_RECORD_LEN, FIX_RECORD_MAX_LEN};
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash};
use storage::{ConfigStore, StorageError, TelemetryQueue};
use tracker_core::ports::{
    BatteryReader, PositionSource, TelemetryUplink, UplinkResponse, WakeClock,
};
use tracker_core::{
    BackoffState, BatteryPercent, BatteryTier, Coordinates, DeviceConfig, FixError, MicroDegrees,
    RtcState, TelemetryFix, UnixTime, UploadOutcome, WakePorts, WakeSummary, run_wake_cycle,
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
