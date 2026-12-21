//! The collar-backend protocol vectors in `protocol/vectors/` (shared with the
//! backend's `mix test`), checked against `tracker-core`: `DeviceConfig`
//! bounds, defaults, validation and the update rule; battery tier thresholds
//! and hysteresis; and the HTTP status to `UploadOutcome` classification.
//!
//! The vectors are the authority (`protocol/README.md`). A constant changed
//! on this side only fails here; the same change on the backend side fails
//! `backend/test/internet_of_dogs/protocol_vectors_test.exs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use std::collections::BTreeSet;
use std::fs;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tracker_core::battery::{
    CRITICAL_BATTERY_PCT, CRITICAL_EXIT_PCT, LOW_BATTERY_PCT, LOW_EXIT_PCT,
};
use tracker_core::config::{ConfigError, bounds};
use tracker_core::{
    BatteryPercent, BatteryTier, DeviceConfig, TrackingMode, UploadOutcome, classify_battery_tier,
    classify_battery_tier_with_hysteresis, format_uuid, parse_uuid,
};

fn vectors_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol/vectors")
}

fn load(name: &str) -> Value {
    let path = vectors_dir().join(name);
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{} is not valid JSON: {error}", path.display()))
}

fn array<'a>(value: &'a Value, key: &str) -> &'a Vec<Value> {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("`{key}` must be an array"))
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("`{key}` must be a string in {value}"))
}

fn u64_of(value: &Value, key: &str) -> u64 {
    value[key]
        .as_u64()
        .unwrap_or_else(|| panic!("`{key}` must be a non-negative integer in {value}"))
}

fn uint<T: TryFrom<u64>>(value: &Value, key: &str) -> T {
    T::try_from(u64_of(value, key))
        .unwrap_or_else(|_| panic!("`{key}` does not fit its firmware type in {value}"))
}

fn tracking_mode(name: &str) -> TrackingMode {
    match name {
        "normal" => TrackingMode::Normal,
        "live" => TrackingMode::Live,
        "eco" => TrackingMode::Eco,
        other => panic!("unknown tracking_mode {other:?}"),
    }
}

/// A vector `config` object (all 11 wire fields) as a `DeviceConfig`.
fn device_config(value: &Value) -> DeviceConfig {
    DeviceConfig {
        tracking_mode: tracking_mode(str_of(value, "tracking_mode")),
        normal_interval_s: uint(value, "normal_interval_s"),
        live_interval_s: uint(value, "live_interval_s"),
        eco_interval_s: uint(value, "eco_interval_s"),
        stationary_max_interval_s: uint(value, "stationary_max_interval_s"),
        stationary_radius_m: uint(value, "stationary_radius_m"),
        gnss_timeout_warm_s: uint(value, "gnss_timeout_warm_s"),
        gnss_timeout_cold_s: uint(value, "gnss_timeout_cold_s"),
        max_batches_per_wake: uint(value, "max_batches_per_wake"),
        config_version: uint(value, "config_version"),
        device_id: parse_uuid(str_of(value, "device_id")).expect("device_id must be a UUID"),
    }
}

/// `bounds::*` by wire field name, widened to `u64`.
fn firmware_bounds(field: &str) -> RangeInclusive<u64> {
    fn widen<T: Copy + Into<u64>>(range: &RangeInclusive<T>) -> RangeInclusive<u64> {
        (*range.start()).into()..=(*range.end()).into()
    }
    match field {
        "normal_interval_s" => widen(&bounds::NORMAL_INTERVAL_S),
        "live_interval_s" => widen(&bounds::LIVE_INTERVAL_S),
        "eco_interval_s" => widen(&bounds::ECO_INTERVAL_S),
        "stationary_max_interval_s" => widen(&bounds::STATIONARY_MAX_INTERVAL_S),
        "stationary_radius_m" => widen(&bounds::STATIONARY_RADIUS_M),
        "gnss_timeout_warm_s" => widen(&bounds::GNSS_TIMEOUT_WARM_S),
        "gnss_timeout_cold_s" => widen(&bounds::GNSS_TIMEOUT_COLD_S),
        "max_batches_per_wake" => widen(&bounds::MAX_BATCHES_PER_WAKE),
        other => panic!("unknown bounded field {other:?}"),
    }
}

const BOUNDED_FIELDS: [&str; 8] = [
    "normal_interval_s",
    "live_interval_s",
    "eco_interval_s",
    "stationary_max_interval_s",
    "stationary_radius_m",
    "gnss_timeout_warm_s",
    "gnss_timeout_cold_s",
    "max_batches_per_wake",
];

fn tier(name: &str) -> BatteryTier {
    match name {
        "normal" => BatteryTier::Normal,
        "low" => BatteryTier::Low,
        "critical" => BatteryTier::Critical,
        other => panic!("unknown battery tier {other:?}"),
    }
}

fn percent(value: &Value, key: &str) -> BatteryPercent {
    BatteryPercent::new(uint(value, key)).expect("battery_pct must be within 0..=100")
}

fn outcome_name(outcome: UploadOutcome) -> &'static str {
    match outcome {
        UploadOutcome::Accepted => "accepted",
        UploadOutcome::DuplicateAccepted => "duplicate_accepted",
        UploadOutcome::MalformedRejected => "malformed_rejected",
        UploadOutcome::AuthOrDeviceRejected => "auth_or_device_rejected",
        UploadOutcome::TransientFailure => "transient_failure",
    }
}

// DeviceConfig ---------------------------------------------------------------

#[test]
fn device_config_bounds_match_the_vectors() {
    let vectors = load("device_config.json");
    let bounds = vectors["bounds"].as_object().unwrap();
    let names: BTreeSet<&str> = bounds.keys().map(String::as_str).collect();
    assert_eq!(names, BTreeSet::from(BOUNDED_FIELDS));
    for (field, range) in bounds {
        let range = range.as_array().unwrap();
        assert_eq!(range.len(), 2, "{field}: bounds are [min, max]");
        let expected = range[0].as_u64().unwrap()..=range[1].as_u64().unwrap();
        assert_eq!(firmware_bounds(field), expected, "bounds of {field}");
    }
}

#[test]
fn device_config_defaults_match_the_vectors() {
    let vectors = load("device_config.json");
    let defaults = &vectors["defaults"];
    let config = DeviceConfig::DEFAULT;
    assert_eq!(
        config.tracking_mode,
        tracking_mode(str_of(defaults, "tracking_mode"))
    );
    assert_eq!(
        u64::from(config.normal_interval_s),
        u64_of(defaults, "normal_interval_s")
    );
    assert_eq!(
        u64::from(config.live_interval_s),
        u64_of(defaults, "live_interval_s")
    );
    assert_eq!(
        u64::from(config.eco_interval_s),
        u64_of(defaults, "eco_interval_s")
    );
    assert_eq!(
        u64::from(config.stationary_max_interval_s),
        u64_of(defaults, "stationary_max_interval_s")
    );
    assert_eq!(
        u64::from(config.stationary_radius_m),
        u64_of(defaults, "stationary_radius_m")
    );
    assert_eq!(
        u64::from(config.gnss_timeout_warm_s),
        u64_of(defaults, "gnss_timeout_warm_s")
    );
    assert_eq!(
        u64::from(config.gnss_timeout_cold_s),
        u64_of(defaults, "gnss_timeout_cold_s")
    );
    assert_eq!(
        u64::from(config.max_batches_per_wake),
        u64_of(defaults, "max_batches_per_wake")
    );
    assert_eq!(
        u64::from(config.config_version),
        u64_of(defaults, "firmware_default_config_version")
    );
    assert_eq!(
        config.device_uuid().as_str(),
        str_of(defaults, "firmware_default_device_id")
    );
    assert!(!config.is_provisioned());
    // The backend's first configuration is newer than the firmware default.
    assert!(u64_of(defaults, "backend_default_config_version") > u64::from(config.config_version));
    assert_eq!(config.validate(), Ok(()));
}

#[test]
fn device_config_validation_cases_match_validate() {
    let vectors = load("device_config.json");
    let bounds = &vectors["bounds"];
    let mut boundary_points = BTreeSet::new();
    for case in array(&vectors, "validation_cases") {
        let name = str_of(case, "name");
        let config = device_config(&case["config"]);
        let valid = case["valid"].as_bool().unwrap();
        let result = config.validate();
        assert_eq!(result.is_ok(), valid, "{name}: validate() = {result:?}");
        if !valid {
            assert!(
                matches!(result, Err(ConfigError::OutOfRange { .. })),
                "{name}: {result:?}"
            );
        }
        // Static-bound cases sit exactly on the bound they name.
        if let Some(boundary) = case.get("boundary") {
            let field = str_of(boundary, "field");
            let point = str_of(boundary, "point");
            let min = bounds[field][0].as_u64().unwrap();
            let max = bounds[field][1].as_u64().unwrap();
            let expected = match point {
                "min" => min,
                "max" => max,
                "below_min" => min - 1,
                "above_max" => max + 1,
                other => panic!("{name}: unknown boundary point {other:?}"),
            };
            assert_eq!(u64_of(&case["config"], field), expected, "{name}");
            assert_eq!(valid, matches!(point, "min" | "max"), "{name}");
            assert!(boundary_points.insert((field.to_owned(), point.to_owned())));
        }
    }
    // Every bounded field at min, max, min - 1 and max + 1.
    assert_eq!(boundary_points.len(), BOUNDED_FIELDS.len() * 4);
}

#[test]
fn device_config_update_cases_match_check_update() {
    let vectors = load("device_config.json");
    let cases = array(&vectors, "update_cases");
    assert!(!cases.is_empty());
    for case in cases {
        let name = str_of(case, "name");
        let current = device_config(&case["current"]);
        let candidate = device_config(&case["candidate"]);
        let actual = match current.check_update(&candidate) {
            Ok(()) => "accepted",
            Err(ConfigError::StaleVersion { .. }) => "stale_version",
            Err(ConfigError::DeviceIdMismatch) => "device_id_mismatch",
            Err(ConfigError::OutOfRange { .. }) => "invalid",
        };
        assert_eq!(actual, str_of(case, "expected"), "{name}");
    }
}

#[test]
fn device_config_tracking_modes_are_the_firmware_modes() {
    let vectors = load("device_config.json");
    let valid: Vec<&str> = array(&vectors["tracking_modes"], "valid")
        .iter()
        .map(|mode| mode.as_str().unwrap())
        .collect();
    assert_eq!(valid, ["normal", "live", "eco"]);
    for mode in valid {
        // Round trip through the firmware enum.
        let name = match tracking_mode(mode) {
            TrackingMode::Normal => "normal",
            TrackingMode::Live => "live",
            TrackingMode::Eco => "eco",
        };
        assert_eq!(name, mode);
    }
    // The vector field list matches what `device_config` reads.
    let fields: Vec<&str> = array(&vectors, "fields")
        .iter()
        .map(|field| field.as_str().unwrap())
        .collect();
    assert_eq!(fields.len(), 11);
    let config = &array(&vectors, "validation_cases")[0]["config"];
    let keys: BTreeSet<&str> = config
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, fields.iter().copied().collect::<BTreeSet<_>>());
    assert_eq!(
        format_uuid(&device_config(config).device_id).as_str(),
        str_of(config, "device_id")
    );
}

// Battery tiers ----------------------------------------------------------------

#[test]
fn battery_thresholds_match_the_vectors() {
    let vectors = load("battery_tiers.json");
    let thresholds = &vectors["thresholds"];
    assert_eq!(
        u64::from(CRITICAL_BATTERY_PCT),
        u64_of(thresholds, "critical_battery_pct")
    );
    assert_eq!(
        u64::from(CRITICAL_EXIT_PCT),
        u64_of(thresholds, "critical_exit_pct")
    );
    assert_eq!(
        u64::from(LOW_BATTERY_PCT),
        u64_of(thresholds, "low_battery_pct")
    );
    assert_eq!(u64::from(LOW_EXIT_PCT), u64_of(thresholds, "low_exit_pct"));
}

#[test]
fn battery_transitions_match_the_hysteresis() {
    let vectors = load("battery_tiers.json");
    let mut covered = BTreeSet::new();
    for case in array(&vectors, "transitions") {
        let from = str_of(case, "from");
        let level = percent(case, "battery_pct");
        let charging = case["charging"].as_bool().unwrap();
        assert!(!charging, "transitions are all on battery");
        let expected = tier(str_of(case, "expected_tier"));
        assert_eq!(
            classify_battery_tier_with_hysteresis(level, charging, tier(from)),
            expected,
            "from {from} at {level}"
        );
        if from == "normal" {
            assert_eq!(classify_battery_tier(level, charging), expected, "{level}");
        }
        covered.insert((from.to_owned(), level.get()));
    }
    // Each prior tier at every threshold and its neighbours.
    for from in ["normal", "low", "critical"] {
        for level in [0, 9, 10, 11, 14, 15, 19, 20, 21, 24, 25, 100] {
            assert!(
                covered.contains(&(from.to_owned(), level)),
                "{from} at {level}"
            );
        }
    }
}

#[test]
fn battery_charging_always_means_normal() {
    let vectors = load("battery_tiers.json");
    let cases = array(&vectors, "charging_transitions");
    assert_eq!(cases.len(), 18);
    for case in cases {
        let from = str_of(case, "from");
        let level = percent(case, "battery_pct");
        assert!(case["charging"].as_bool().unwrap());
        let expected = tier(str_of(case, "expected_tier"));
        assert_eq!(
            classify_battery_tier_with_hysteresis(level, true, tier(from)),
            expected,
            "charging from {from} at {level}"
        );
        assert_eq!(classify_battery_tier(level, true), expected);
    }
}

#[test]
fn battery_sequences_replay_through_the_hysteresis() {
    let vectors = load("battery_tiers.json");
    for case in array(&vectors, "sequences") {
        let name = str_of(case, "name");
        let charging = case["charging"].as_bool().unwrap();
        let readings = array(case, "readings");
        let expected = array(case, "expected_tiers");
        assert_eq!(readings.len(), expected.len(), "{name}");
        let mut previous = tier(str_of(case, "start_tier"));
        for (index, (reading, expected)) in readings.iter().zip(expected).enumerate() {
            let level =
                BatteryPercent::new(u8::try_from(reading.as_u64().unwrap()).unwrap()).unwrap();
            let next = classify_battery_tier_with_hysteresis(level, charging, previous);
            assert_eq!(
                next,
                tier(expected.as_str().unwrap()),
                "{name}[{index}] at {level}"
            );
            previous = next;
        }
    }
}

// Status classification ----------------------------------------------------------

#[test]
fn status_outcomes_match_from_http_status() {
    let vectors = load("status_outcomes.json");
    let cases = array(&vectors, "cases");
    // Every row of the classification table in firmware/README.md "Wake cycle".
    let mut outcomes = BTreeSet::new();
    for case in cases {
        let status: u16 = uint(case, "http_status");
        let outcome = UploadOutcome::from_http_status(status);
        assert_eq!(
            outcome_name(outcome),
            str_of(case, "expected_outcome"),
            "{status}"
        );
        assert_eq!(
            outcome.is_ack(),
            case["is_ack"].as_bool().unwrap(),
            "{status}"
        );
        outcomes.insert(outcome_name(outcome));
    }
    assert_eq!(outcomes.len(), 5, "every UploadOutcome variant is covered");
}

#[test]
fn backend_ingestion_statuses_classify_as_documented() {
    let vectors = load("status_outcomes.json");
    let cases = array(&vectors, "cases");
    for entry in array(&vectors, "backend_ingestion_statuses") {
        let name = str_of(entry, "backend_result");
        let status: u16 = uint(entry, "http_status");
        let expected = str_of(entry, "expected_outcome");
        assert_eq!(
            outcome_name(UploadOutcome::from_http_status(status)),
            expected,
            "{name}"
        );
        // Every status the backend emits is a row of the table.
        assert!(
            cases
                .iter()
                .any(|case| u64_of(case, "http_status") == u64::from(status)
                    && str_of(case, "expected_outcome") == expected),
            "{name} ({status}) is missing from `cases`"
        );
    }
}
