//! Human-readable summary of the portable crates, computed by calling them.

use std::fmt;

use crate::drivers::{self, DEMO_APN, DEMO_ENDPOINT, register_name};
use axp2101::{ControllableRail, Dc3VoltageMv, LdoVoltageMv};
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

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "internet-of-dogs firmware host simulator (milestone 2)")?;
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
    writeln!(
        f,
        "[sim7080g] async AT/URC driver over embedded-io-async; HTTP: max body {} B, \
         telemetry batch budget {} B, AT+SHREQ POST = {}",
        sim7080g::MAX_HTTP_BODY_BYTES,
        sim7080g::SAFE_BATCH_BODY_BYTES,
        sim7080g::HttpMethod::Post.shreq_code()
    )?;

    match drivers::gnss_pipeline() {
        Ok(gnss) => {
            writeln!(f, "  {}", gnss.line)?;
            let sample = &gnss.sample;
            writeln!(
                f,
                "    -> fix={} sats used {} HDOP {} accuracy {} m speed {} m/s",
                sample.fix,
                show(sample.satellites_used),
                show(sample.hdop),
                show(sample.accuracy_m()),
                show(sample.speed_mps),
            )?;
            writeln!(
                f,
                "    -> TelemetryFix {} {} at {}",
                gnss.fix.coordinates().latitude(),
                gnss.fix.coordinates().longitude(),
                gnss.fix.recorded_at().as_secs()
            )?;
            writeln!(f, "    -> JSON {}", gnss.json)?;
            match gnss.no_fix {
                Ok(_) => writeln!(f, "  no-fix report: unexpectedly accepted")?,
                Err(rejection) => writeln!(f, "  no-fix report rejected: {rejection}")?,
            }
            let (bytes, packed, offered) = gnss.batch;
            writeln!(
                f,
                "  batch: {packed} of {offered} full fixes packed into {bytes} B (budget {} B)",
                sim7080g::SAFE_BATCH_BODY_BYTES
            )?;
        }
        Err(error) => writeln!(f, "  +CGNSINF pipeline FAILED: {error}")?,
    }

    match drivers::modem_duty_cycle() {
        Ok(cycle) => {
            let walk: Vec<String> = cycle
                .states
                .iter()
                .map(|state| format!("{state:?}"))
                .collect();
            writeln!(f, "  simulated wake: {}", walk.join(" -> "))?;
            writeln!(
                f,
                "    attach ({DEMO_APN}): {:?}, RSSI {} dBm",
                cycle.attach.registration,
                show(cycle.attach.rssi_dbm)
            )?;
            writeln!(
                f,
                "    POST {}{} ({} B, TLS 1.2 + SNI) -> {} {:?} {}",
                DEMO_ENDPOINT.base_url,
                sim7080g::TELEMETRY_PATH,
                cycle.body.len(),
                cycle.response.status,
                cycle.response.outcome,
                cycle.response_body
            )?;
            writeln!(
                f,
                "    power-off: graceful {}, rails off {}; {} AT commands, {} PWRKEY pulse(s), \
                 {}.{} s virtual",
                cycle.shutdown.graceful,
                cycle.shutdown.rails_off,
                cycle.stats.commands,
                cycle.stats.pwrkey_pulses,
                cycle.virtual_ms / 1000,
                cycle.virtual_ms % 1000 / 100
            )
        }
        Err(error) => writeln!(f, "  simulated wake FAILED: {error}"),
    }
}

/// Formats an optional value, `-` when absent.
fn show<T: fmt::Display>(value: Option<T>) -> String {
    value.map_or_else(|| "-".to_owned(), |value| value.to_string())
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
    )?;
    match drivers::pmu_bring_up() {
        Ok(bring_up) => {
            writeln!(
                f,
                "  bring-up (init_t_sim7080g_s3 on SimPmu): {} writes",
                bring_up.writes.len()
            )?;
            for write in &bring_up.writes {
                writeln!(
                    f,
                    "    {:#04x} {:<15} {:#04x} -> {:#04x}",
                    write.addr,
                    register_name(write.addr),
                    write.before,
                    write.after
                )?;
            }
            let rails: Vec<String> = bring_up
                .rails
                .iter()
                .map(|(rail, on)| format!("{rail:?} {}", if *on { "on" } else { "off" }))
                .collect();
            writeln!(f, "    rails: {}", rails.join(", "))?;
            writeln!(
                f,
                "    DC1 untouched: {}; 0x82 written: {}; re-run writes: {}; BLDO1 disable \
                 rejected: {} ({} I2C transactions)",
                !bring_up.dc1_violated,
                bring_up.dc1_voltage_written,
                bring_up.rerun_writes,
                bring_up.bldo1_disable_rejected,
                bring_up.bldo1_disable_transactions
            )?;
            writeln!(
                f,
                "    battery {} mV, {} %, {:?}, VBUS good {}",
                show(bring_up.battery_mv),
                show(bring_up.battery.percent),
                bring_up.battery.charge_state,
                bring_up.battery.vbus_good
            )
        }
        Err(error) => writeln!(f, "  bring-up FAILED: {error}"),
    }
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
