//! pet-tracker collar firmware for the LILYGO T-SIM7080G-S3.
//!
//! Milestone 3 wires the drivers to the real board and runs the real wake
//! cycle against the backend:
//!
//! 1. Initialise esp-hal, start the esp-rtos scheduler and Embassy executor.
//! 2. Log the board pin map, power domains, storage format and the
//!    build-time [`provisioning`] (the bearer token is always redacted).
//! 3. Self-tests on target ([`self_test`]): RTC state CRC, record codecs,
//!    `+CGNSINF` -> JSON, the `Modem` typestate over the simulated SIM7080G,
//!    the AXP2101 bring-up on the simulated PMU, the streaming `"config"`
//!    downlink extractor, and a `ModemSession` batch upload with chunked
//!    `AT+SHREAD` over the simulated modem.
//! 4. Bring up the real AXP2101: identify it, then
//!    `Axp2101::init_t_sim7080g_s3` (battery ADC on, level shifter on, modem
//!    `DC3` and GNSS antenna `BLDO2` **off** and preset, microSD off; `DC1`
//!    is never touched).
//! 5. Mount the real SPI flash ([`flash`]): read the MD5-checked partition
//!    table, locate the `config` and `telemetry` partitions, open the
//!    `ConfigStore` and the `TelemetryQueue` on them and read both back.
//! 6. Dry-run one wake cycle on RAM flash with the real battery reading
//!    ([`self_test::dry_run_wake`]).
//! 7. Then, depending on the build:
//!    - **Provisioned** (`PET_TRACKER_*` set and valid, PMU initialised,
//!      flash mounted): the collar loop. Each wake runs
//!      `tracker_core::run_wake_cycle` with the real PMU battery reader, the
//!      real SIM7080G (`UART1`, PWRKEY, DTR and the PMU rails, see
//!      [`modem_hw`]) through `sim7080g::ModemSession` (GNSS fix, then
//!      `POST /api/v1/telemetry/batch` with the piggybacked `"config"`
//!      adopted), and the flash-backed queue and config store. The modem is
//!      powered off after every wake and a configuration update is persisted
//!      before sleeping. Sleep is an `embassy_time` timer for now: deep
//!      sleep with the `RtcState` in RTC RAM arrives in M4, so the RTC state
//!      lives in RAM and resets with the chip.
//!    - **Unprovisioned** (the default build) or anything missing: bench
//!      mode. A 10 s heartbeat reports uptime, the user button, the battery
//!      tier (with hysteresis) and the effective tracking mode. No modem pin
//!      is driven and the radio is never powered.

#![no_std]
#![no_main]

mod board;
mod flash;
mod modem_hw;
mod provisioning;
mod self_test;

use core::cell::RefCell;

use axp2101::{Axp2101, BatteryStatus, ControllableRail};
use embassy_executor::Spawner;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_backtrace as _;
use esp_hal::clock::CpuClock;
use esp_hal::gpio::{Input, InputConfig, Pin, Pull};
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::peripherals::{GPIO0, GPIO7, GPIO15, I2C0};
use esp_hal::timer::timg::TimerGroup;
use esp_storage::FlashStorage;
use log::{error, info, warn};
use sim7080g::{CellularConfig, Modem, ModemSession, ModemSlot, SessionSettings};
use storage::{ConfigStore, RecordKind, StorageError, StoredRecordHeader, TelemetryQueue};
use tracker_core::cycle::FlushStatus;
use tracker_core::ports::{BatteryReader, WakeClock};
use tracker_core::{
    BatteryPercent, BatterySnapshot, BatteryTier, DeviceConfig, RtcState, TrackingMode, WakePorts,
    WakeSummary, classify_battery_tier_with_hysteresis, effective_mode, run_wake_cycle,
};

use crate::flash::{PartitionFlash, SharedFlash};
use crate::modem_hw::{BoardModemControl, ModemUart, PMU_TIMEOUT, Pmu, SharedPmu};
use crate::provisioning::{Credentials, Provisioning};

// Application descriptor required by the ESP-IDF second-stage bootloader.
esp_bootloader_esp_idf::esp_app_desc!();

/// Interval between bench-mode heartbeat log lines.
const HEARTBEAT_PERIOD: Duration = Duration::from_secs(10);

/// Upper bound for the whole AXP2101 bring-up (about twenty transactions).
const PMU_INIT_TIMEOUT: Duration = Duration::from_millis(500);

// The SIM7080G driver is generic over `embedded-io-async` 0.7; esp-hal 1.2.3
// implements those traits for its async UART (feature `unstable`). This
// fails to compile if the versions ever diverge.
const _: () = {
    const fn assert_transport<T: sim7080g::Transport>() {}
    assert_transport::<ModemUart>();
};

/// The flash-backed durable stores.
struct Stores<'f, 'd> {
    config: ConfigStore<PartitionFlash<'f, 'd>>,
    queue: TelemetryQueue<PartitionFlash<'f, 'd>>,
}

/// The modem in whichever state it is, shared by the wake's port adapters.
type BoardModemSlot<'p> = RefCell<ModemSlot<ModemUart, BoardModemControl<'p>>>;

#[esp_rtos::main]
async fn main(_spawner: Spawner) -> ! {
    esp_println::logger::init_logger_from_env();

    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    let provisioning = provisioning::load();
    log_banner(&provisioning);
    run_self_tests().await;

    let (pmu, pmu_ready) =
        bring_up_pmu(peripherals.I2C0, peripherals.GPIO15, peripherals.GPIO7).await;
    let pmu: Option<SharedPmu> = pmu.map(Mutex::new);

    let flash: SharedFlash<'static> = RefCell::new(FlashStorage::new(peripherals.FLASH));
    let mut stores = mount_stores(&flash);
    let stored_config = match stores.as_mut() {
        Some(stores) => verify_stores(stores).await,
        None => None,
    };

    let tier = dry_run_wake(&mut PmuBattery(pmu.as_ref())).await;

    match (provisioning, pmu.as_ref(), stores) {
        (Provisioning::Provisioned(credentials), Some(pmu), Some(mut stores)) if pmu_ready => {
            let uart =
                modem_hw::modem_uart(peripherals.UART1, peripherals.GPIO4, peripherals.GPIO5);
            match uart {
                Ok(uart) => {
                    let control =
                        BoardModemControl::new(peripherals.GPIO41, peripherals.GPIO42, pmu);
                    let slot: BoardModemSlot<'_> =
                        RefCell::new(ModemSlot::Off(Modem::new(uart, control)));
                    let config = boot_config(stored_config, &credentials);
                    run_tracker(&credentials, &mut stores, pmu, &slot, config).await
                }
                Err(error) => {
                    error!("modem UART configuration failed: {error:?}; bench mode");
                    bench_mode(peripherals.GPIO0, Some(pmu), tier).await
                }
            }
        }
        (Provisioning::Provisioned(_), pmu, stores) => {
            error!(
                "provisioned, but {}: bench mode, the radio stays off",
                if pmu.is_none() || !pmu_ready {
                    "the PMU is not initialised"
                } else if stores.is_none() {
                    "the flash stores are not mounted"
                } else {
                    "a precondition failed"
                }
            );
            bench_mode(peripherals.GPIO0, pmu, tier).await
        }
        (Provisioning::Invalid(problem), pmu, _) => {
            error!("provisioning rejected ({problem}): bench mode, the radio stays off");
            bench_mode(peripherals.GPIO0, pmu, tier).await
        }
        (Provisioning::Unprovisioned, pmu, _) => {
            info!("unprovisioned build: bench mode, the radio stays off");
            bench_mode(peripherals.GPIO0, pmu, tier).await
        }
    }
}

// ---------------------------------------------------------------------------
// Collar loop (provisioned builds)
// ---------------------------------------------------------------------------

/// The provisioned collar: one [`run_wake_cycle`] per period, forever.
async fn run_tracker(
    credentials: &Credentials,
    stores: &mut Stores<'_, '_>,
    pmu: &SharedPmu,
    slot: &BoardModemSlot<'_>,
    mut config: DeviceConfig,
) -> ! {
    info!(
        "collar mode: config v{} {:?} for device {}",
        config.config_version,
        config.tracking_mode,
        config.device_uuid()
    );
    // M4 keeps this in RTC RAM across deep sleep; until then it lives in
    // RAM and resets with the chip.
    let mut rtc = RtcState::DEFAULT;
    loop {
        let session = ModemSession::new(
            slot,
            SessionSettings::new(
                credentials.device_id,
                credentials.endpoint,
                CellularConfig::new(credentials.apn),
            ),
        );
        let summary = run_wake_cycle(
            &mut rtc,
            &config,
            WakePorts {
                gnss: &mut session.position_source(),
                uplink: &mut session.uplink(),
                queue: &mut stores.queue,
                battery: &mut PmuBattery(Some(pmu)),
                clock: &mut UptimeClock(Instant::now()),
            },
        )
        .await;

        // Whatever happened, the radio is off before the collar sleeps.
        let shutdown = session.power_off().await;
        let stats = session.stats();
        rtc.modem_hard_resets = rtc
            .modem_hard_resets
            .saturating_add(u32::from(stats.hard_resets));
        match shutdown {
            Ok(report) if report.rails_off => {
                if !report.graceful {
                    warn!("modem did not confirm NORMAL POWER DOWN; rails cut");
                }
            }
            Ok(_) => {
                error!("modem rails not confirmed off; cutting them directly");
                cut_modem_rails(pmu).await;
            }
            Err(error) => {
                error!("modem power-off failed ({error}); cutting the rails directly");
                cut_modem_rails(pmu).await;
            }
        }
        log_wake(&summary, &stats);

        if let Some(update) = summary.config_update {
            match stores.config.save(&update).await {
                Ok(()) => info!(
                    "config v{} ({:?}) adopted and saved",
                    update.config_version, update.tracking_mode
                ),
                Err(error) => error!(
                    "config v{} adopted but not saved ({error}); the backend resends it",
                    update.config_version
                ),
            }
            config = update;
        }

        Timer::after(Duration::from_secs(u64::from(summary.next_sleep_s))).await;
    }
}

/// The configuration to boot with: the stored one if it belongs to this
/// image's device, otherwise the defaults for the provisioned device.
fn boot_config(stored: Option<DeviceConfig>, credentials: &Credentials) -> DeviceConfig {
    let fresh = DeviceConfig {
        device_id: credentials.device_id,
        ..DeviceConfig::DEFAULT
    };
    match stored {
        Some(config) if config.device_id == credentials.device_id => config,
        Some(config) => {
            warn!(
                "stored config belongs to device {}, not this image's: using defaults",
                config.device_uuid()
            );
            fresh
        }
        None => fresh,
    }
}

/// Last-resort safety net: switches the modem supply and the GNSS antenna
/// off directly on the PMU.
async fn cut_modem_rails(pmu: &SharedPmu) {
    let mut pmu = pmu.lock().await;
    for rail in [board::power::GNSS_ANTENNA_RAIL, board::power::MODEM_RAIL] {
        match with_timeout(PMU_TIMEOUT, pmu.set_rail_enabled(rail, false)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => error!("{} off failed: {error}", RailName(rail)),
            Err(_) => error!("{} off timed out", RailName(rail)),
        }
    }
}

fn log_wake(summary: &WakeSummary, stats: &sim7080g::session::SessionStats) {
    info!(
        "wake #{}: tier={:?} mode={:?} battery={} gnss={:?} queue={:?} flush={:?} \
         requests={} accepted={} duplicates={} dropped={} next_sleep={}s",
        summary.boot_count,
        summary.tier,
        summary.mode,
        SnapshotDisplay(summary.battery.as_ref(), summary.battery_read_failed),
        summary.gnss,
        summary.queue_write,
        summary.flush.status,
        summary.flush.requests,
        summary.flush.accepted,
        summary.flush.duplicates,
        summary.flush.dropped_malformed,
        summary.next_sleep_s,
    );
    info!(
        "  modem: power_ons={} gnss={} attaches={} http={} last_status={:?} shread={} \
         hard_resets={} rssi={:?}",
        stats.power_ons,
        stats.gnss_sessions,
        stats.attaches,
        stats.requests,
        stats.last_status,
        stats.last_reads,
        stats.hard_resets,
        stats.last_attach.and_then(|attach| attach.rssi_dbm),
    );
    if let Some(error) = stats.last_error {
        warn!("  modem: last error: {error}");
    }
    if let Some(error) = stats.last_config_error {
        warn!("  config downlink ignored: {error:?}");
    }
    if summary.config_updates_rejected > 0 {
        warn!(
            "  {} config update(s) rejected (invalid, another device or stale)",
            summary.config_updates_rejected
        );
    }
}

// ---------------------------------------------------------------------------
// Bench mode (unprovisioned builds)
// ---------------------------------------------------------------------------

/// Heartbeat forever, radio off.
async fn bench_mode(button: GPIO0<'static>, pmu: Option<&SharedPmu>, mut tier: BatteryTier) -> ! {
    check_pin_map(&button, board::USER_BUTTON, "user button");
    let button = Input::new(button, InputConfig::default().with_pull(Pull::Up));
    let requested_mode = TrackingMode::default();

    let mut beat: u32 = 0;
    loop {
        beat = beat.wrapping_add(1);
        let battery = match pmu {
            Some(pmu) => read_pmu_battery(pmu).await,
            None => None,
        };
        // Unknown battery state: keep the last tier rather than guess.
        if let Some(snapshot) = battery.as_ref().and_then(battery_snapshot) {
            tier = classify_battery_tier_with_hysteresis(snapshot.level, snapshot.charging, tier);
        }
        let mode = effective_mode(requested_mode, tier);

        info!(
            "heartbeat #{beat}: uptime={}s button={} battery={} tier={:?} mode={:?}",
            Instant::now().as_secs(),
            if button.is_low() {
                "pressed"
            } else {
                "released"
            },
            BatteryDisplay(battery.as_ref()),
            tier,
            mode,
        );
        Timer::after(HEARTBEAT_PERIOD).await;
    }
}

// ---------------------------------------------------------------------------
// Boot: banner, self-tests, PMU, flash
// ---------------------------------------------------------------------------

fn log_banner(provisioning: &Provisioning) {
    info!(
        "pet-tracker firmware v{} on LILYGO T-SIM7080G-S3 (ESP32-S3)",
        env!("CARGO_PKG_VERSION")
    );
    info!("pin map:");
    for (signal, gpio) in board::SIGNALS {
        info!("  {signal:<14} GPIO{gpio}");
    }
    info!(
        "  reserved: GPIO{:?} (octal PSRAM), GPIO{:?} (flash/PSRAM bus), GPIO{:?} (USB)",
        board::reserved::OCTAL_PSRAM,
        board::reserved::MEMORY_BUS,
        board::reserved::USB
    );
    info!("power domains (AXP2101 @ {:#04x}):", board::pmu::I2C_ADDR);
    info!("  DC1    ESP32-S3 core (not controllable by firmware)");
    for (role, rail) in board::power::RAILS {
        info!(
            "  {:<6} {role}: {}{}",
            RailName(rail),
            rail.load(),
            if rail.may_disable() {
                ""
            } else {
                " [must stay on]"
            }
        );
    }
    info!(
        "  modem {} mV, GNSS antenna {} mV",
        board::power::MODEM_VOLTAGE.millivolts(),
        board::power::GNSS_ANTENNA_VOLTAGE.millivolts()
    );
    info!(
        "modem: UART {} baud, batch body budget {}/{} B, {}",
        board::modem::UART_BAUD,
        sim7080g::SAFE_BATCH_BODY_BYTES,
        sim7080g::MAX_HTTP_BODY_BYTES,
        sim7080g::TELEMETRY_BATCH_PATH,
    );
    info!(
        "storage: format v{}, partitions `{}` + `{}`",
        storage::FORMAT_VERSION,
        storage::CONFIG_PARTITION_LABEL,
        storage::TELEMETRY_PARTITION_LABEL
    );
    match provisioning {
        Provisioning::Unprovisioned => info!("provisioning: none (bench image)"),
        Provisioning::Invalid(problem) => error!("provisioning: invalid: {problem}"),
        Provisioning::Provisioned(credentials) => info!("provisioning: {credentials}"),
    }
}

/// Runs every on-target self-test and logs the results.
async fn run_self_tests() {
    storage_self_test();
    report_self_test("RTC state", self_test::rtc_state());
    report_self_test("record codecs", self_test::record_codecs());

    match self_test::gnss_json() {
        Ok(len) => info!("+CGNSINF -> JSON self-test: ok ({len} B body)"),
        Err(reason) => error!("+CGNSINF -> JSON self-test: {reason}"),
    }
    match self_test::modem_round_trip().await {
        Ok(run) => info!(
            "SIM7080G typestate self-test (simulated modem): ok (HTTP {}, {} B, {} AT commands, \
             {} ms virtual)",
            run.http_status, run.body_len, run.at_commands, run.virtual_ms
        ),
        Err(reason) => error!("SIM7080G typestate self-test (simulated modem): {reason}"),
    }
    match self_test::pmu_bring_up().await {
        Ok(writes) => {
            info!("AXP2101 bring-up self-test (simulated PMU): ok ({writes} writes, DC1 untouched)")
        }
        Err(reason) => error!("AXP2101 bring-up self-test (simulated PMU): {reason}"),
    }

    match self_test::config_downlink() {
        Ok(scanned) => info!("config downlink self-test: ok ({scanned} B scanned, root v2 live)"),
        Err(reason) => error!("config downlink self-test: {reason}"),
    }
    match self_test::session_round_trip().await {
        Ok(run) => info!(
            "ModemSession batch self-test (simulated modem): ok (HTTP {}, {} B answer in {} \
             AT+SHREAD, config v{} adopted, {} ms virtual)",
            run.http_status, run.response_len, run.reads, run.config_version, run.virtual_ms
        ),
        Err(reason) => error!("ModemSession batch self-test (simulated modem): {reason}"),
    }
}

fn report_self_test(name: &str, result: Result<(), &'static str>) {
    match result {
        Ok(()) => info!("{name} self-test: ok"),
        Err(reason) => error!("{name} self-test: {reason}"),
    }
}

/// Round-trips a record header through the codec on the target.
fn storage_self_test() {
    let result = StoredRecordHeader::new(RecordKind::Telemetry, 32).and_then(|header| {
        StoredRecordHeader::decode(&header.encode()).map(|decoded| (header, decoded))
    });
    match result {
        Ok((header, decoded)) if header == decoded => info!("storage codec self-test: ok"),
        Ok(_) => error!("storage codec self-test: round trip mismatch"),
        Err(error) => error!("storage codec self-test: {error}"),
    }
}

/// Runs [`self_test::dry_run_wake`] and logs what the controller did.
/// Returns the battery tier it settled on, to seed the heartbeat.
async fn dry_run_wake(battery: &mut PmuBattery<'_>) -> BatteryTier {
    match self_test::dry_run_wake(battery).await {
        Ok(run) => {
            let summary = &run.summary;
            info!(
                "wake-cycle dry run: tier={:?} mode={:?} gnss={:?} queue={:?} flush={:?} \
                 accepted={} queued_after={} next_sleep={}s config v{} device {}",
                summary.tier,
                summary.mode,
                summary.gnss,
                summary.queue_write,
                summary.flush.status,
                summary.flush.accepted,
                run.queued_after,
                summary.next_sleep_s,
                run.config.config_version,
                run.config.device_uuid(),
            );
            // The loopback uplink accepts everything, so whatever was queued
            // (nothing on a critical battery) must have been drained.
            let drained = run.queued_after == 0
                && matches!(
                    summary.flush.status,
                    FlushStatus::Drained | FlushStatus::QueueEmpty
                );
            report_self_test(
                "wake-cycle dry run",
                if drained {
                    Ok(())
                } else {
                    Err("queue not drained")
                },
            );
            summary.tier
        }
        Err(error) => {
            error!("wake-cycle dry run: storage error: {error}");
            BatteryTier::Normal
        }
    }
}

/// Logs an error if the peripheral handed to a driver is not the GPIO the pin
/// map assigns to `signal` (catches edits that update only one side).
fn check_pin_map(pin: &impl Pin, expected: board::Gpio, signal: &str) {
    if pin.number() != expected {
        error!(
            "pin map mismatch: {signal} is GPIO{expected} in board.rs, firmware uses GPIO{}",
            pin.number()
        );
    }
}

/// Brings up I2C0 on the PMU pins, identifies the AXP2101 and runs the
/// board bring-up. Returns the PMU (if it answered) and whether the bring-up
/// succeeded; without it the modem rails are in an unknown state and the
/// radio must not be used.
async fn bring_up_pmu(
    i2c: I2C0<'static>,
    sda: GPIO15<'static>,
    scl: GPIO7<'static>,
) -> (Option<Pmu>, bool) {
    check_pin_map(&sda, board::pmu::SDA, "PMU I2C SDA");
    check_pin_map(&scl, board::pmu::SCL, "PMU I2C SCL");

    let bus = match I2c::new(i2c, I2cConfig::default()) {
        Ok(bus) => bus.with_sda(sda).with_scl(scl).into_async(),
        Err(error) => {
            error!("PMU I2C configuration failed: {error:?}");
            return (None, false);
        }
    };
    let mut pmu = Axp2101::new(bus);
    match with_timeout(PMU_TIMEOUT, pmu.verify_chip_id()).await {
        Ok(Ok(())) => info!("AXP2101 detected (chip id {:#04x})", axp2101::CHIP_ID),
        Ok(Err(error)) => {
            error!("AXP2101 probe failed: {error}");
            return (None, false);
        }
        Err(_) => {
            error!("AXP2101 probe timed out");
            return (None, false);
        }
    }
    let ready = match with_timeout(PMU_INIT_TIMEOUT, pmu.init_t_sim7080g_s3()).await {
        Ok(Ok(())) => {
            info!(
                "AXP2101 bring-up: ok (battery ADC on, level shifter on, modem and GNSS antenna \
                 off and preset, microSD off)"
            );
            true
        }
        Ok(Err(error)) => {
            error!("AXP2101 bring-up failed: {error}");
            false
        }
        Err(_) => {
            error!("AXP2101 bring-up timed out");
            false
        }
    };
    log_battery_voltage(&mut pmu).await;
    (Some(pmu), ready)
}

/// Logs the battery voltage ADC reading (enabled by the bring-up).
async fn log_battery_voltage(pmu: &mut Pmu) {
    match with_timeout(PMU_TIMEOUT, pmu.battery_voltage_mv()).await {
        Ok(Ok(Some(mv))) => info!("battery voltage ADC: {mv} mV"),
        Ok(Ok(None)) => info!("battery voltage ADC: no battery"),
        Ok(Err(error)) => warn!("battery voltage read failed: {error}"),
        Err(_) => warn!("battery voltage read timed out"),
    }
}

/// Locates the data partitions and opens the stores on them. Nothing is
/// written.
fn mount_stores<'f, 'd>(flash: &'f SharedFlash<'d>) -> Option<Stores<'f, 'd>> {
    let capacity = flash.try_borrow().map_or(0, |flash| flash.capacity());
    info!("SPI flash: {} KiB", capacity / 1024);
    let partitions = match flash::locate(flash) {
        Ok(partitions) => partitions,
        Err(error) => {
            error!("flash mount: {error}");
            return None;
        }
    };
    for (label, region) in [
        (storage::CONFIG_PARTITION_LABEL, partitions.config),
        (storage::TELEMETRY_PARTITION_LABEL, partitions.telemetry),
    ] {
        info!(
            "flash partition `{label}`: {:#08x}..{:#08x} ({} KiB)",
            region.offset,
            region.offset.saturating_add(region.len),
            region.len / 1024
        );
    }
    match open_stores(flash, partitions) {
        Ok(stores) => Some(stores),
        Err(error) => {
            error!("flash mount: {error}");
            None
        }
    }
}

/// Opens the config store and the telemetry queue on their partitions.
fn open_stores<'f, 'd>(
    flash: &'f SharedFlash<'d>,
    partitions: flash::DataPartitions,
) -> Result<Stores<'f, 'd>, StorageError> {
    let config_flash = PartitionFlash::new(flash, partitions.config);
    let config_range = config_flash.store_range();
    let queue_flash = PartitionFlash::new(flash, partitions.telemetry);
    let queue_range = queue_flash.store_range();
    Ok(Stores {
        config: ConfigStore::new(config_flash, config_range)?,
        queue: TelemetryQueue::new(queue_flash, queue_range)?,
    })
}

/// Reads both stores back (read-only) and returns the stored configuration.
async fn verify_stores(stores: &mut Stores<'_, '_>) -> Option<DeviceConfig> {
    let config = match stores.config.load().await {
        Ok(Some(config)) => {
            info!(
                "config store: v{} {:?} for device {}",
                config.config_version,
                config.tracking_mode,
                config.device_uuid()
            );
            Some(config)
        }
        Ok(None) => {
            info!("config store: empty (defaults)");
            None
        }
        Err(error) => {
            warn!("config store: {error} (defaults; the next save repairs it)");
            None
        }
    };
    match stores.queue.len().await {
        Ok(len) => info!("telemetry queue: {len} fix(es) pending"),
        Err(error) => warn!("telemetry queue: {error}"),
    }
    config
}

// ---------------------------------------------------------------------------
// Battery and clock ports
// ---------------------------------------------------------------------------

async fn read_pmu_battery(pmu: &SharedPmu) -> Option<BatteryStatus> {
    let mut pmu = pmu.lock().await;
    match with_timeout(PMU_TIMEOUT, pmu.battery_status()).await {
        Ok(Ok(status)) => Some(status),
        Ok(Err(error)) => {
            warn!("battery status read failed: {error}");
            None
        }
        Err(_) => {
            warn!("battery status read timed out");
            None
        }
    }
}

/// The policy view of a PMU reading: `None` without a battery or a fuel
/// gauge estimate. USB power counts as charging (the collar never throttles
/// on external power, even once the battery is full).
fn battery_snapshot(status: &BatteryStatus) -> Option<BatterySnapshot> {
    if !status.battery_present {
        return None;
    }
    let level = status.percent.and_then(BatteryPercent::new)?;
    Some(BatterySnapshot {
        level,
        charging: status.is_charging() || status.vbus_good,
    })
}

/// Read-only [`BatteryReader`] over the shared AXP2101.
struct PmuBattery<'a>(Option<&'a SharedPmu>);

/// The PMU is absent, or a read failed or timed out (already logged).
#[derive(Debug)]
struct PmuUnavailable;

impl BatteryReader for PmuBattery<'_> {
    type Error = PmuUnavailable;

    async fn read_battery(&mut self) -> Result<Option<BatterySnapshot>, PmuUnavailable> {
        let pmu = self.0.ok_or(PmuUnavailable)?;
        let status = read_pmu_battery(pmu).await.ok_or(PmuUnavailable)?;
        Ok(battery_snapshot(&status))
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
// Log formatting
// ---------------------------------------------------------------------------

/// `Display` adapter for an optional battery status.
struct BatteryDisplay<'a>(Option<&'a BatteryStatus>);

impl core::fmt::Display for BatteryDisplay<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            None => f.write_str("unknown"),
            Some(status) if !status.battery_present => f.write_str("absent"),
            Some(status) => {
                match status.percent {
                    Some(percent) => write!(f, "{percent}%")?,
                    None => f.write_str("?%")?,
                }
                write!(f, " {:?}", status.charge_state)?;
                if status.vbus_good {
                    f.write_str(" (USB)")?;
                }
                Ok(())
            }
        }
    }
}

/// `Display` adapter for the wake's battery snapshot.
struct SnapshotDisplay<'a>(Option<&'a BatterySnapshot>, bool);

impl core::fmt::Display for SnapshotDisplay<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match (self.0, self.1) {
            (Some(snapshot), _) => write!(
                f,
                "{}%{}",
                snapshot.level,
                if snapshot.charging { " charging" } else { "" }
            ),
            (None, true) => f.write_str("read failed"),
            (None, false) => f.write_str("unknown"),
        }
    }
}

/// Upper-case rail name for logs, e.g. `DC3`.
struct RailName(ControllableRail);

impl core::fmt::Display for RailName {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.pad(match self.0 {
            ControllableRail::Dc3 => "DC3",
            ControllableRail::Bldo1 => "BLDO1",
            ControllableRail::Bldo2 => "BLDO2",
            ControllableRail::Aldo3 => "ALDO3",
        })
    }
}
