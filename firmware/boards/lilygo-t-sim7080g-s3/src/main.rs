//! pet-tracker collar firmware for the LILYGO T-SIM7080G-S3.
//!
//! Milestone 2 adds the async SIM7080G and AXP2101 drivers and proves them on
//! the target against simulators, still without powering any radio:
//!
//! 1. Initialise esp-hal, start the esp-rtos scheduler and Embassy executor.
//! 2. Log the board pin map, power domains and storage format.
//! 3. M1 self-tests on target: the RTC state CRC (round trip, every bit flip
//!    rejected) and the fix and configuration record codecs.
//! 4. M2 self-tests on target ([`self_test`]): `+CGNSINF` parsing and the
//!    backend JSON encoder (byte-exact), a complete simulated duty cycle
//!    through the `sim7080g::Modem` typestate (power on, GNSS fix, LTE-M
//!    attach, HTTPS POST, detach, power off) over `SimModem`, and the
//!    AXP2101 bring-up sequence on `SimPmu`.
//! 5. Probe the AXP2101 PMU **read-only** (chip ID, battery status and
//!    battery voltage).
//! 6. Dry-run one complete wake cycle ([`self_test::dry_run_wake`]): real
//!    PMU battery reading, canned GNSS fix, loopback uplink, and the flash
//!    queue and config store on RAM-backed NOR flash.
//! 7. Run an async heartbeat that reports uptime, the user button, the battery
//!    tier (with hysteresis) and the effective tracking mode.
//!
//! The firmware still writes no PMU register, drives no modem pin and does
//! not touch the SPI flash. A compile-time check below proves that the
//! esp-hal async UART satisfies [`sim7080g::Transport`]; M3 wires the real
//! UART, PWRKEY and PMU rails into the driver (`ModemControl`), runs
//! `init_t_sim7080g_s3` on the real PMU, and replaces the heartbeat with deep
//! sleep.

#![no_std]
#![no_main]

mod board;
mod self_test;

use axp2101::{Axp2101, BatteryStatus};
use embassy_executor::Spawner;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_backtrace as _;
use esp_hal::Async;
use esp_hal::clock::CpuClock;
use esp_hal::gpio::{Input, InputConfig, Pin, Pull};
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::peripherals::{GPIO7, GPIO15, I2C0};
use esp_hal::timer::timg::TimerGroup;
use log::{error, info, warn};
use storage::{RecordKind, StoredRecordHeader};
use tracker_core::cycle::FlushStatus;
use tracker_core::ports::BatteryReader;
use tracker_core::{
    BatteryPercent, BatterySnapshot, BatteryTier, TrackingMode,
    classify_battery_tier_with_hysteresis, effective_mode,
};

// Application descriptor required by the ESP-IDF second-stage bootloader.
esp_bootloader_esp_idf::esp_app_desc!();

/// Interval between heartbeat log lines.
const HEARTBEAT_PERIOD: Duration = Duration::from_secs(10);

/// Upper bound for one PMU transaction. The I2C peripheral has no bus timeout
/// by default, so a stuck bus must not stall the executor.
const PMU_TIMEOUT: Duration = Duration::from_millis(50);

type Pmu = Axp2101<I2c<'static, Async>>;

// The SIM7080G driver is generic over `embedded-io-async` 0.7; esp-hal 1.2.3
// implements those traits for its async UART (feature `unstable`). This
// fails to compile if the versions ever diverge.
const _: () = {
    const fn assert_transport<T: sim7080g::Transport>() {}
    assert_transport::<esp_hal::uart::Uart<'static, Async>>();
};

#[esp_rtos::main]
async fn main(_spawner: Spawner) -> ! {
    esp_println::logger::init_logger_from_env();

    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    log_banner();
    storage_self_test();
    report_self_test("RTC state", self_test::rtc_state());
    report_self_test("record codecs", self_test::record_codecs());
    m2_self_tests().await;

    check_pin_map(&peripherals.GPIO0, board::USER_BUTTON, "user button");
    let button = Input::new(
        peripherals.GPIO0,
        InputConfig::default().with_pull(Pull::Up),
    );
    let mut pmu = probe_pmu(peripherals.I2C0, peripherals.GPIO15, peripherals.GPIO7).await;

    let mut tier = dry_run_wake(&mut PmuBattery(pmu.as_mut())).await;

    let requested_mode = TrackingMode::default();

    let mut beat: u32 = 0;
    loop {
        beat = beat.wrapping_add(1);
        let battery = match pmu.as_mut() {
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

fn log_banner() {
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
        "modem: UART {} baud, HTTP body budget {}/{} B, AT+SHREQ POST={}",
        board::modem::UART_BAUD,
        sim7080g::SAFE_BATCH_BODY_BYTES,
        sim7080g::MAX_HTTP_BODY_BYTES,
        sim7080g::HttpMethod::Post.shreq_code()
    );
    info!(
        "storage: format v{}, partitions `{}` + `{}`",
        storage::FORMAT_VERSION,
        storage::CONFIG_PARTITION_LABEL,
        storage::TELEMETRY_PARTITION_LABEL
    );
}

/// Runs the M2 driver self-tests (simulated modem and PMU) and logs them.
async fn m2_self_tests() {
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
}

fn report_self_test(name: &str, result: Result<(), &'static str>) {
    match result {
        Ok(()) => info!("{name} self-test: ok"),
        Err(reason) => error!("{name} self-test: {reason}"),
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

/// Brings up I2C0 on the PMU pins and identifies the AXP2101. Read-only.
async fn probe_pmu(i2c: I2C0<'static>, sda: GPIO15<'static>, scl: GPIO7<'static>) -> Option<Pmu> {
    check_pin_map(&sda, board::pmu::SDA, "PMU I2C SDA");
    check_pin_map(&scl, board::pmu::SCL, "PMU I2C SCL");

    let bus = match I2c::new(i2c, I2cConfig::default()) {
        Ok(bus) => bus.with_sda(sda).with_scl(scl).into_async(),
        Err(error) => {
            error!("PMU I2C configuration failed: {error:?}");
            return None;
        }
    };
    let mut pmu = Axp2101::new(bus);
    match with_timeout(PMU_TIMEOUT, pmu.verify_chip_id()).await {
        Ok(Ok(())) => {
            info!("AXP2101 detected (chip id {:#04x})", axp2101::CHIP_ID);
            log_battery_voltage(&mut pmu).await;
            Some(pmu)
        }
        Ok(Err(error)) => {
            error!("AXP2101 probe failed: {error}");
            None
        }
        Err(_) => {
            error!("AXP2101 probe timed out");
            None
        }
    }
}

/// Logs the battery voltage ADC reading (read-only: the VBAT channel is
/// enabled by the M3 bring-up, so until then this may read 0 or a stale
/// value left by a previous firmware).
async fn log_battery_voltage(pmu: &mut Pmu) {
    match with_timeout(PMU_TIMEOUT, pmu.battery_voltage_mv()).await {
        Ok(Ok(Some(mv))) => info!("battery voltage ADC: {mv} mV"),
        Ok(Ok(None)) => info!("battery voltage ADC: no battery"),
        Ok(Err(error)) => warn!("battery voltage read failed: {error}"),
        Err(_) => warn!("battery voltage read timed out"),
    }
}

async fn read_pmu_battery(pmu: &mut Pmu) -> Option<BatteryStatus> {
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

/// Read-only [`BatteryReader`] over the AXP2101.
struct PmuBattery<'a>(Option<&'a mut Pmu>);

/// The PMU is absent, or a read failed or timed out (already logged).
#[derive(Debug)]
struct PmuUnavailable;

impl BatteryReader for PmuBattery<'_> {
    type Error = PmuUnavailable;

    async fn read_battery(&mut self) -> Result<Option<BatterySnapshot>, PmuUnavailable> {
        let pmu = self.0.as_deref_mut().ok_or(PmuUnavailable)?;
        let status = read_pmu_battery(pmu).await.ok_or(PmuUnavailable)?;
        Ok(battery_snapshot(&status))
    }
}

/// `Display` adapter for an optional battery snapshot.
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

/// Upper-case rail name for the banner, e.g. `DC3`.
struct RailName(axp2101::ControllableRail);

impl core::fmt::Display for RailName {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        use axp2101::ControllableRail as Rail;
        f.pad(match self.0 {
            Rail::Dc3 => "DC3",
            Rail::Bldo1 => "BLDO1",
            Rail::Bldo2 => "BLDO2",
            Rail::Aldo3 => "ALDO3",
        })
    }
}
