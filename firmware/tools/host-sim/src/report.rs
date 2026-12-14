//! Human-readable summary of the portable crates, computed by calling them.

use std::fmt;

use axp2101::{ControllableRail, Dc3VoltageMv, LdoVoltageMv};
use sim7080g::Modem;
use sim7080g::state::StateKind;
use storage::{RecordKind, StoredRecordHeader, codec};
use tracker_core::backoff::BackoffPolicy;
use tracker_core::battery::{
    CRITICAL_BATTERY_PCT, CRITICAL_EXIT_PCT, LOW_BATTERY_PCT, LOW_EXIT_PCT,
};
use tracker_core::rtc_state::{BOOT_LOOP_PANIC_THRESHOLD, BOOT_LOOP_SLEEP_S, BOOT_LOOP_WINDOW_S};
use tracker_core::{
    BatteryPercent, Coordinates, DeviceConfig, RtcState, TelemetryFix, TrackingMode, UnixTime,
    classify_battery_tier, effective_mode,
};

/// Battery levels shown in the policy table: both sides of each threshold.
const SAMPLE_LEVELS: [u8; 6] = [
    100,
    LOW_BATTERY_PCT + 1,
    LOW_BATTERY_PCT,
    CRITICAL_BATTERY_PCT + 1,
    CRITICAL_BATTERY_PCT,
    0,
];

/// The summary report. Render it with `to_string()` or `{}`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Summary;

/// Walks the modem through one full duty cycle and records each state.
#[must_use]
pub fn modem_duty_cycle() -> [StateKind; 7] {
    let off = Modem::new(());
    let s0 = off.state();
    let idle = off.power_on();
    let s1 = idle.state();
    let gnss = idle.start_gnss();
    let s2 = gnss.state();
    let idle = gnss.stop_gnss();
    let s3 = idle.state();
    let cellular = idle.attach_cellular();
    let s4 = cellular.state();
    let idle = cellular.detach_cellular();
    let s5 = idle.state();
    let off = idle.power_off();
    [s0, s1, s2, s3, s4, s5, off.state()]
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "pet-tracker firmware host simulator (milestone 1)")?;
        write_tracker_core(f)?;
        write_sim7080g(f)?;
        write_axp2101(f)?;
        write_storage(f)
    }
}

fn write_tracker_core(f: &mut fmt::Formatter<'_>) -> fmt::Result {
    writeln!(f)?;
    writeln!(
        f,
        "[tracker-core] battery policy: Low <= {LOW_BATTERY_PCT}%, Critical <= {CRITICAL_BATTERY_PCT}%, charging => Normal"
    )?;
    writeln!(
        f,
        "  {:<9} {:<9} {:<9} Live requested ->",
        "battery", "charging", "tier"
    )?;
    for (level, charging) in SAMPLE_LEVELS
        .map(|level| (level, false))
        .into_iter()
        .chain([(5, true)])
    {
        let level = BatteryPercent::saturating(level);
        let tier = classify_battery_tier(level, charging);
        let mode = effective_mode(TrackingMode::Live, tier);
        writeln!(
            f,
            "  {:<9} {:<9} {:<9} {mode:?}",
            level.to_string(),
            charging,
            format!("{tier:?}")
        )?;
    }
    writeln!(
        f,
        "  hysteresis: Low exits at >= {LOW_EXIT_PCT}%, Critical exits at >= {CRITICAL_EXIT_PCT}%"
    )?;

    let policy = BackoffPolicy::DEFAULT;
    let schedule: Vec<String> = (1..=6)
        .map(|failures| policy.nominal_transient_delay_s(failures).to_string())
        .collect();
    writeln!(
        f,
        "  upload backoff: {} s (+-{}% jitter), auth rejection {} s",
        schedule.join(", "),
        policy.jitter_pct,
        policy.auth_failure_s
    )?;
    let config = DeviceConfig::DEFAULT;
    writeln!(
        f,
        "  default config: Normal {} s, Live {} s, Eco {} s, stationary <= {} s within {} m",
        config.normal_interval_s,
        config.live_interval_s,
        config.eco_interval_s,
        config.stationary_max_interval_s,
        config.stationary_radius_m
    )?;
    writeln!(
        f,
        "  RTC state {} B + CRC32; boot loop: {BOOT_LOOP_PANIC_THRESHOLD} panics within \
         {BOOT_LOOP_WINDOW_S} s -> sleep {BOOT_LOOP_SLEEP_S} s",
        RtcState::ENCODED_LEN
    )
}

fn write_sim7080g(f: &mut fmt::Formatter<'_>) -> fmt::Result {
    writeln!(f)?;
    let walk: Vec<String> = modem_duty_cycle()
        .iter()
        .map(|state| format!("{state:?}"))
        .collect();
    writeln!(
        f,
        "[sim7080g] RF typestate duty cycle: {}",
        walk.join(" -> ")
    )?;
    writeln!(
        f,
        "  HTTP: max body {} B, telemetry batch budget {} B, AT+SHREQ POST = {}",
        sim7080g::MAX_HTTP_BODY_BYTES,
        sim7080g::SAFE_BATCH_BODY_BYTES,
        sim7080g::HttpMethod::Post.shreq_code()
    )
}

fn write_axp2101(f: &mut fmt::Formatter<'_>) -> fmt::Result {
    writeln!(f)?;
    writeln!(
        f,
        "[axp2101] I2C {:#04x}, chip id {:#04x}; DC1 (ESP32-S3 core) is not controllable",
        axp2101::I2C_ADDR,
        axp2101::CHIP_ID
    )?;
    for rail in ControllableRail::ALL {
        writeln!(
            f,
            "  {:<6} {:<42} enable {:#04x}/{:#04x}  voltage {:#04x}  may disable: {}",
            format!("{rail:?}"),
            rail.load(),
            rail.enable_register().addr(),
            rail.enable_mask(),
            rail.voltage_register().addr(),
            if rail.may_disable() { "yes" } else { "NO" }
        )?;
    }
    writeln!(
        f,
        "  DC3 {} mV -> code {}; BLDO2 {} mV -> code {}",
        Dc3VoltageMv::SIM7080G_NOMINAL.millivolts(),
        Dc3VoltageMv::SIM7080G_NOMINAL.code(),
        LdoVoltageMv::GNSS_ANTENNA.millivolts(),
        LdoVoltageMv::GNSS_ANTENNA.code()
    )
}

fn write_storage(f: &mut fmt::Formatter<'_>) -> fmt::Result {
    writeln!(f)?;
    writeln!(
        f,
        "[storage] format v{}, {}-byte header, max payload {} B, partitions `{}` + `{}`",
        storage::FORMAT_VERSION,
        StoredRecordHeader::ENCODED_LEN,
        storage::MAX_PAYLOAD_LEN,
        storage::CONFIG_PARTITION_LABEL,
        storage::TELEMETRY_PARTITION_LABEL
    )?;
    match StoredRecordHeader::new(RecordKind::Telemetry, 32) {
        Ok(header) => writeln!(
            f,
            "  telemetry header (32 B payload): {:02x?}",
            header.encode()
        )?,
        Err(error) => writeln!(f, "  telemetry header: {error}")?,
    }
    let minimal_fix = TelemetryFix::new(Coordinates::ORIGIN, UnixTime::from_secs(0));
    let mut record = [0_u8; codec::FIX_RECORD_MAX_LEN];
    match storage::encode_fix(&minimal_fix, &mut record) {
        Ok(len) => writeln!(
            f,
            "  records: fix {len}..={} B, config {} B; queue: power-loss-safe ring on `{}`, \
             drop-oldest when full",
            codec::FIX_RECORD_MAX_LEN,
            codec::CONFIG_RECORD_LEN,
            storage::TELEMETRY_PARTITION_LABEL
        ),
        Err(error) => writeln!(f, "  fix record: {error}"),
    }
}
