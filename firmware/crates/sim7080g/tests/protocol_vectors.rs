//! The collar-backend protocol vectors in `protocol/vectors/` (shared with the
//! backend's `mix test`), checked against the `sim7080g` codec: the single
//! and batch telemetry encoders must produce the expected bytes exactly, and
//! `ConfigExtractor` / `parse_device_config_json` must read every upload
//! response and `DeviceConfig` vector as specified.
//!
//! The vectors are the authority (`protocol/README.md`). An encoder or parser
//! change on this side only fails here; the backend decodes the same bytes in
//! `backend/test/internet_of_dogs/protocol_vectors_test.exs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use sim7080g::cell::bounds;
use sim7080g::config_json::ConfigExtractor;
use sim7080g::http::BodySink;
use sim7080g::json::{
    BATCH_ENVELOPE_LEN, GUARANTEED_BATCH_FIXES, MAX_BATCH_FIXES, MAX_CELL_JSON_LEN,
    MAX_POINT_JSON_LEN, MIN_POINT_JSON_LEN,
};
use sim7080g::{
    CellInfo, CellNeighbor, CellRat, CellSignal, ConfigParseError, MAX_CELL_NEIGHBORS,
    MAX_RESPONSE_SCAN_BYTES, ModemError, SAFE_BATCH_BODY_BYTES, encode_telemetry_batch_json,
    encode_telemetry_batch_json_with_cell, encode_telemetry_json, encode_telemetry_json_with_cell,
    format_rfc3339_utc, parse_device_config_json,
};
use tracker_core::config::ConfigError;
use tracker_core::{
    BatteryPercent, Coordinates, DeviceConfig, TelemetryFix, TrackingMode, UnixTime, UploadOutcome,
    parse_uuid,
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

fn int<T: TryFrom<i64>>(value: &Value, key: &str) -> T {
    let raw = value[key]
        .as_i64()
        .unwrap_or_else(|| panic!("`{key}` must be an integer in {value}"));
    T::try_from(raw).unwrap_or_else(|_| panic!("`{key}` does not fit its firmware type"))
}

fn usize_of(value: &Value, key: &str) -> usize {
    uint(value, key)
}

fn device_id(text: &str) -> [u8; 16] {
    parse_uuid(text).unwrap_or_else(|| panic!("{text:?} is not a UUID"))
}

/// Builds the `TelemetryFix` a vector `fix` describes, checking that its
/// redundant fields (decimal degrees, RFC 3339 text) agree with the inputs.
fn telemetry_fix(fix: &Value) -> TelemetryFix {
    let latitude: i32 = int(fix, "latitude_microdeg");
    let longitude: i32 = int(fix, "longitude_microdeg");
    assert_eq!(
        f64::from(latitude) / 1e6,
        fix["latitude"].as_f64().unwrap(),
        "{fix}"
    );
    assert_eq!(
        f64::from(longitude) / 1e6,
        fix["longitude"].as_f64().unwrap(),
        "{fix}"
    );
    let recorded_at = UnixTime::from_secs(uint(fix, "recorded_at_unix"));
    assert_eq!(
        format_rfc3339_utc(recorded_at).as_slice(),
        str_of(fix, "recorded_at_rfc3339").as_bytes()
    );
    let coordinates =
        Coordinates::from_microdegrees(latitude, longitude).expect("vector coordinates are valid");
    let mut out = TelemetryFix::new(coordinates, recorded_at);
    let measurement = |key: &str| fix.get(key).map(|value| value.as_f64().unwrap() as f32);
    if let Some(altitude) = measurement("altitude_m") {
        out = out.with_altitude_m(altitude).unwrap();
    }
    if let Some(accuracy) = measurement("accuracy_m") {
        out = out.with_accuracy_m(accuracy).unwrap();
    }
    if let Some(speed) = measurement("speed_mps") {
        out = out.with_speed_mps(speed).unwrap();
    }
    if fix.get("battery_pct").is_some() {
        out = out.with_battery(BatteryPercent::new(uint(fix, "battery_pct")).unwrap());
    }
    if fix.get("signal_rssi").is_some() {
        out = out.with_signal_rssi_dbm(int(fix, "signal_rssi"));
    }
    out
}

/// Checks that a firmware-encoded point (as parsed by `serde_json`) holds
/// the values the backend is expected to decode.
fn assert_point_matches(point: &Map<String, Value>, decoded: &Value, context: &str) {
    for key in [
        "latitude",
        "longitude",
        "altitude_m",
        "accuracy_m",
        "speed_mps",
        "battery_pct",
        "signal_rssi",
    ] {
        let expected = &decoded[key];
        match point.get(key) {
            // The firmware never writes `null`: absent is the only encoding.
            None => assert!(expected.is_null(), "{context}: `{key}` missing"),
            Some(actual) => {
                assert!(!actual.is_null(), "{context}: `{key}` is null");
                assert_eq!(
                    actual.as_f64(),
                    expected.as_f64(),
                    "{context}: `{key}` differs"
                );
            }
        }
    }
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

/// The vector name of a `ConfigParseError`, and the field it names (if any).
fn error_name(error: ConfigParseError) -> (&'static str, Option<&'static str>) {
    match error {
        ConfigParseError::NotFound => ("not_found", None),
        ConfigParseError::Truncated => ("truncated", None),
        ConfigParseError::TooLarge => ("too_large", None),
        ConfigParseError::Malformed => ("malformed", None),
        ConfigParseError::DuplicateKey => ("duplicate_key", None),
        ConfigParseError::MissingField(field) => ("missing_field", Some(field)),
        ConfigParseError::WrongType(field) => ("wrong_type", Some(field)),
        ConfigParseError::Overflow(field) => ("overflow", Some(field)),
        ConfigParseError::InvalidUuid => ("invalid_uuid", None),
        ConfigParseError::InvalidTrackingMode => ("invalid_tracking_mode", None),
        ConfigParseError::Invalid(ConfigError::OutOfRange { field, .. }) => {
            ("invalid", Some(field.name()))
        }
        ConfigParseError::Invalid(_) => ("invalid", None),
    }
}

fn tracking_mode(name: &str) -> TrackingMode {
    TrackingMode::from_name(name).unwrap_or_else(|| panic!("unknown tracking_mode {name:?}"))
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
        device_id: device_id(str_of(value, "device_id")),
    }
}

/// Feeds `body` to a fresh extractor in `chunk`-byte pieces.
fn extract(body: &[u8], chunk: usize) -> Result<DeviceConfig, ConfigParseError> {
    let mut extractor = ConfigExtractor::new();
    for piece in body.chunks(chunk) {
        extractor.feed(piece);
    }
    extractor.finish()
}

// Telemetry requests -------------------------------------------------------------

#[test]
fn single_telemetry_constants_match_the_vectors() {
    let vectors = load("telemetry_single.json");
    let constants = &vectors["constants"];
    assert_eq!(
        SAFE_BATCH_BODY_BYTES,
        usize_of(constants, "safe_batch_body_bytes")
    );
    assert_eq!(u64_of(constants, "battery_pct_min"), 0);
    assert_eq!(
        u64_of(constants, "battery_pct_max"),
        u64::from(BatteryPercent::FULL.get())
    );
    assert_eq!(
        constants["signal_rssi_min"].as_i64(),
        Some(i64::from(i16::MIN))
    );
    assert_eq!(
        constants["signal_rssi_max"].as_i64(),
        Some(i64::from(i16::MAX))
    );
}

#[test]
fn single_telemetry_vectors_encode_exactly() {
    let vectors = load("telemetry_single.json");
    let cases = array(&vectors, "firmware_encoded");
    assert!(cases.len() >= 5);
    for case in cases {
        let name = str_of(case, "name");
        let fix_value = &case["fix"];
        let fix = telemetry_fix(fix_value);
        let device = device_id(str_of(fix_value, "device_id"));
        let mut out = [0_u8; SAFE_BATCH_BODY_BYTES];
        let len = encode_telemetry_json(&device, &fix, &mut out).unwrap();
        let expected = str_of(case, "expected_json");
        assert_eq!(
            std::str::from_utf8(&out[..len]).unwrap(),
            expected,
            "{name}: encoded bytes differ"
        );

        // The expected bytes hold the values the backend must decode.
        let parsed: Value = serde_json::from_str(expected).unwrap();
        let object = parsed.as_object().unwrap();
        let decoded = &case["expected_decoded"];
        assert_point_matches(object, decoded, name);
        assert_eq!(
            object["device_id"].as_str(),
            Some(str_of(fix_value, "device_id"))
        );
        assert_eq!(
            object["recorded_at"].as_str(),
            Some(str_of(fix_value, "recorded_at_rfc3339"))
        );
        assert_eq!(
            u64_of(decoded, "recorded_at_unix"),
            u64_of(fix_value, "recorded_at_unix")
        );
    }
}

#[test]
fn firmware_cannot_build_fixes_the_backend_rejects() {
    let vectors = load("telemetry_single.json");
    let mut checked = 0;
    for case in array(&vectors, "invalid_requests") {
        let Some(error) = case.get("firmware_constructor_error") else {
            continue;
        };
        let name = str_of(case, "name");
        let request: Value = serde_json::from_str(str_of(case, "request_json")).unwrap();
        let degrees = |key: &str| (request[key].as_f64().unwrap() * 1e6).round() as i32;
        let base = Coordinates::from_microdegrees(0, 0).unwrap();
        let fix = TelemetryFix::new(base, UnixTime::from_secs(0));
        let rejected = match error.as_str().unwrap() {
            "latitude_out_of_range" | "longitude_out_of_range" => {
                Coordinates::from_microdegrees(degrees("latitude"), degrees("longitude")).is_err()
            }
            "invalid_accuracy" => fix
                .with_accuracy_m(request["accuracy_m"].as_f64().unwrap() as f32)
                .is_err(),
            "invalid_speed" => fix
                .with_speed_mps(request["speed_mps"].as_f64().unwrap() as f32)
                .is_err(),
            "battery_out_of_range" => u8::try_from(request["battery_pct"].as_i64().unwrap())
                .ok()
                .and_then(BatteryPercent::new)
                .is_none(),
            "rssi_out_of_range" => i16::try_from(request["signal_rssi"].as_i64().unwrap()).is_err(),
            other => panic!("{name}: unknown firmware_constructor_error {other:?}"),
        };
        assert!(rejected, "{name}: the firmware could build this fix");
        checked += 1;
    }
    assert!(checked >= 10);
}

#[test]
fn single_telemetry_vectors_never_carry_null() {
    let vectors = load("telemetry_single.json");
    for case in array(&vectors, "firmware_encoded") {
        assert!(!str_of(case, "expected_json").contains("null"));
    }
}

#[test]
fn batch_constants_match_the_vectors() {
    let vectors = load("telemetry_batch.json");
    let constants = &vectors["constants"];
    assert_eq!(
        SAFE_BATCH_BODY_BYTES,
        usize_of(constants, "firmware_safe_batch_body_bytes")
    );
    assert_eq!(
        BATCH_ENVELOPE_LEN,
        usize_of(constants, "firmware_batch_envelope_len")
    );
    assert_eq!(
        GUARANTEED_BATCH_FIXES,
        usize_of(constants, "firmware_guaranteed_batch_fixes")
    );
    assert_eq!(
        MAX_BATCH_FIXES,
        usize_of(constants, "firmware_max_batch_fixes")
    );
    assert_eq!(
        MAX_POINT_JSON_LEN,
        usize_of(constants, "firmware_max_point_json_len")
    );
    assert_eq!(
        MIN_POINT_JSON_LEN,
        usize_of(constants, "firmware_min_point_json_len")
    );
    // A firmware batch never exceeds what one backend request may carry.
    assert!(MAX_BATCH_FIXES <= usize_of(constants, "backend_max_points"));
}

#[test]
fn batch_vectors_encode_exactly() {
    let vectors = load("telemetry_batch.json");
    let cases = array(&vectors, "firmware_encoded");
    assert!(cases.len() >= 7);
    for case in cases {
        let name = str_of(case, "name");
        let device_text = str_of(case, "device_id");
        let fix_values = array(case, "fixes");
        let fixes: Vec<TelemetryFix> = fix_values.iter().map(telemetry_fix).collect();
        let mut out = [0_u8; SAFE_BATCH_BODY_BYTES];
        let (len, packed) =
            encode_telemetry_batch_json(&device_id(device_text), &fixes, &mut out).unwrap();
        let expected = str_of(case, "expected_json");
        let expected_packed = usize_of(case, "expected_packed");
        assert_eq!(
            (len, packed),
            (expected.len(), expected_packed),
            "{name}: (bytes_written, packed)"
        );
        assert_eq!(
            std::str::from_utf8(&out[..len]).unwrap(),
            expected,
            "{name}: encoded bytes differ"
        );

        // The envelope names the device once; the points are the packed
        // prefix of `fixes`, in order.
        let parsed: Value = serde_json::from_str(expected).unwrap();
        let object = parsed.as_object().unwrap();
        assert_eq!(object.len(), 2, "{name}: envelope keys");
        assert_eq!(object["device_id"].as_str(), Some(device_text));
        let points = object["points"].as_array().unwrap();
        let decoded_points = array(case, "expected_decoded_points");
        assert_eq!(points.len(), expected_packed);
        assert_eq!(decoded_points.len(), expected_packed);
        for (index, ((point, fix), decoded)) in points
            .iter()
            .zip(fix_values)
            .zip(decoded_points)
            .enumerate()
        {
            let point = point.as_object().unwrap();
            assert!(!point.contains_key("device_id"), "{name}[{index}]");
            assert_eq!(
                point["recorded_at"].as_str(),
                Some(str_of(fix, "recorded_at_rfc3339"))
            );
            assert_eq!(
                u64_of(decoded, "recorded_at_unix"),
                u64_of(fix, "recorded_at_unix")
            );
            assert_point_matches(point, decoded, &format!("{name}[{index}]"));
        }
    }
}

#[test]
fn empty_batch_is_rejected_before_encoding() {
    let vectors = load("telemetry_batch.json");
    let device = device_id(str_of(&array(&vectors, "firmware_encoded")[0], "device_id"));
    let mut out = [0_u8; SAFE_BATCH_BODY_BYTES];
    assert_eq!(
        encode_telemetry_batch_json(&device, &[], &mut out),
        Err(ModemError::InvalidArgument("fixes"))
    );
}

// Serving cell -------------------------------------------------------------------

const TELEMETRY_FILES: [&str; 2] = ["telemetry_batch.json", "telemetry_single.json"];

/// An optional vector integer; absent is `None`.
fn optional<T: TryFrom<i64>>(value: &Value, key: &str) -> Option<T> {
    value.get(key).map(|_| int(value, key))
}

fn cell_signal(value: &Value) -> CellSignal {
    CellSignal::new(
        optional(value, "rsrp"),
        optional(value, "rsrq"),
        optional(value, "rssi"),
        optional(value, "sinr"),
    )
}

/// Builds the `CellInfo` a vector `cell` describes.
fn cell_info(value: &Value) -> CellInfo {
    let rat = CellRat::ALL
        .into_iter()
        .find(|rat| rat.name() == str_of(value, "rat"))
        .unwrap_or_else(|| panic!("unknown rat in {value}"));
    let mut cell = CellInfo::new(
        rat,
        uint(value, "mcc"),
        uint(value, "mnc"),
        uint(value, "tac"),
        uint(value, "cell_id"),
    )
    .expect("vector identities are within bounds")
    .with_channel(optional(value, "pci"), optional(value, "earfcn"))
    .with_signal(cell_signal(value));
    if value.get("neighbors").is_some() {
        for neighbor in array(value, "neighbors") {
            cell.push_neighbor(
                CellNeighbor::new(
                    uint(neighbor, "earfcn"),
                    uint(neighbor, "pci"),
                    cell_signal(neighbor),
                )
                .expect("vector neighbors are within bounds"),
            );
        }
    }
    cell
}

/// Checks that an encoded `cell` or neighbor holds exactly what the backend
/// is expected to decode: the firmware omits what is `null` or empty there.
fn assert_cell_matches(actual: &Value, decoded: &Value, context: &str) {
    let actual = actual.as_object().unwrap();
    let decoded = decoded.as_object().unwrap();
    for key in actual.keys() {
        assert!(decoded.contains_key(key), "{context}: unknown `{key}`");
    }
    for (key, expected) in decoded {
        match (key.as_str(), actual.get(key)) {
            ("neighbors", None) => assert_eq!(expected, &Value::Array(Vec::new()), "{context}"),
            ("neighbors", Some(list)) => {
                let (list, expected) = (list.as_array().unwrap(), expected.as_array().unwrap());
                assert_eq!(list.len(), expected.len(), "{context}");
                for (neighbor, expected) in list.iter().zip(expected) {
                    assert_cell_matches(neighbor, expected, context);
                }
            }
            (_, None) => assert!(expected.is_null(), "{context}: `{key}` missing"),
            (_, Some(value)) => assert_eq!(value, expected, "{context}: `{key}`"),
        }
    }
}

#[test]
fn cell_constants_match_the_vectors() {
    for file in TELEMETRY_FILES {
        let vectors = load(file);
        let constants = &vectors["constants"];
        let rats: Vec<&str> = array(constants, "cell_rats")
            .iter()
            .map(|rat| rat.as_str().unwrap())
            .collect();
        assert_eq!(rats, CellRat::ALL.map(CellRat::name), "{file}");
        assert_eq!(
            MAX_CELL_NEIGHBORS,
            usize_of(constants, "cell_max_neighbors"),
            "{file}"
        );
        let expected = serde_json::json!({
            "mcc": [bounds::MCC.start(), bounds::MCC.end()],
            "mnc": [bounds::MNC.start(), bounds::MNC.end()],
            "tac": [bounds::TAC.start(), bounds::TAC.end()],
            "cell_id": [bounds::CELL_ID.start(), bounds::CELL_ID.end()],
            "pci": [bounds::PCI.start(), bounds::PCI.end()],
            "earfcn": [bounds::EARFCN.start(), bounds::EARFCN.end()],
            "rsrp": [bounds::RSRP.start(), bounds::RSRP.end()],
            "rsrq": [bounds::RSRQ.start(), bounds::RSRQ.end()],
            "rssi": [bounds::RSSI.start(), bounds::RSSI.end()],
            "sinr": [bounds::SINR.start(), bounds::SINR.end()],
        });
        assert_eq!(constants["cell_bounds"], expected, "{file}");
    }
    let vectors = load("telemetry_batch.json");
    assert_eq!(
        MAX_CELL_JSON_LEN,
        usize_of(&vectors["constants"], "firmware_max_cell_json_len")
    );
}

#[test]
fn batch_cell_vectors_encode_exactly() {
    let vectors = load("telemetry_batch.json");
    let cases = array(&vectors, "cell_firmware_encoded");
    assert!(cases.len() >= 5);
    for case in cases {
        let name = str_of(case, "name");
        let device = device_id(str_of(case, "device_id"));
        let fixes: Vec<TelemetryFix> = array(case, "fixes").iter().map(telemetry_fix).collect();
        let cell = cell_info(&case["cell"]);
        let mut out = [0_u8; SAFE_BATCH_BODY_BYTES];
        let (len, packed) =
            encode_telemetry_batch_json_with_cell(&device, &fixes, Some(&cell), &mut out).unwrap();
        let expected = str_of(case, "expected_json");
        assert_eq!(
            std::str::from_utf8(&out[..len]).unwrap(),
            expected,
            "{name}: encoded bytes differ"
        );
        assert_eq!(packed, usize_of(case, "expected_packed"), "{name}: packed");
        assert!(!expected.contains("null"), "{name}");

        let parsed: Value = serde_json::from_str(expected).unwrap();
        assert_eq!(parsed.as_object().unwrap().len(), 3, "{name}: envelope");
        let points = array(&parsed, "points");
        let decoded_points = array(case, "expected_decoded_points");
        assert_eq!(points.len(), packed, "{name}");
        assert_eq!(decoded_points.len(), packed, "{name}");
        for (point, decoded) in points.iter().zip(decoded_points) {
            assert_point_matches(point.as_object().unwrap(), decoded, name);
        }
        assert_cell_matches(&parsed["cell"], &case["expected_decoded_cell"], name);
    }
}

#[test]
fn single_cell_vectors_encode_exactly() {
    let vectors = load("telemetry_single.json");
    let cases = array(&vectors, "cell_firmware_encoded");
    assert!(cases.len() >= 2);
    for case in cases {
        let name = str_of(case, "name");
        let fix = telemetry_fix(&case["fix"]);
        let device = device_id(str_of(&case["fix"], "device_id"));
        let cell = cell_info(&case["cell"]);
        let mut out = [0_u8; SAFE_BATCH_BODY_BYTES];
        let len = encode_telemetry_json_with_cell(&device, &fix, Some(&cell), &mut out).unwrap();
        let expected = str_of(case, "expected_json");
        assert_eq!(
            std::str::from_utf8(&out[..len]).unwrap(),
            expected,
            "{name}: encoded bytes differ"
        );
        assert!(!expected.contains("null"), "{name}");

        let parsed: Value = serde_json::from_str(expected).unwrap();
        assert_point_matches(parsed.as_object().unwrap(), &case["expected_decoded"], name);
        assert_cell_matches(&parsed["cell"], &case["expected_decoded_cell"], name);
    }
}

// Upload responses ---------------------------------------------------------------

/// An upload response belongs to one device: every echoed `telemetry` row
/// (a single object or an array) and every `alerts_triggered` entry names the
/// device the config is for, or `DeviceConfig::check_update` on the collar
/// would reject its own answer with `DeviceIdMismatch`.
fn assert_single_device(name: &str, body: &[u8], device: &str) {
    let response: Value = serde_json::from_slice(body).unwrap();
    let telemetry = match &response["telemetry"] {
        Value::Null => Vec::new(),
        Value::Array(rows) => rows.iter().collect(),
        row @ Value::Object(_) => vec![row],
        other => panic!("{name}: `telemetry` is neither an object nor an array: {other}"),
    };
    let alerts = match &response["alerts_triggered"] {
        Value::Null => Vec::new(),
        Value::Array(alerts) => alerts.iter().collect(),
        other => panic!("{name}: `alerts_triggered` is not an array: {other}"),
    };
    for (member, objects) in [("telemetry", telemetry), ("alerts_triggered", alerts)] {
        for (index, object) in objects.into_iter().enumerate() {
            assert_eq!(
                object["device_id"].as_str(),
                Some(device),
                "{name}: {member}[{index}].device_id differs from expected_config.device_id"
            );
        }
    }
}

#[test]
fn valid_responses_yield_the_expected_config_in_any_chunking() {
    let vectors = load("upload_responses.json");
    let cases = array(&vectors, "valid_responses");
    assert!(cases.len() >= 6);
    for case in cases {
        let name = str_of(case, "name");
        let status: u16 = uint(case, "http_status");
        let body = str_of(case, "response_json").as_bytes();
        let expected = device_config(&case["expected_config"]);
        assert_eq!(expected.validate(), Ok(()), "{name}: expected_config");
        assert_single_device(name, body, str_of(&case["expected_config"], "device_id"));
        for chunk in [body.len(), 7, 1] {
            assert_eq!(
                extract(body, chunk),
                Ok(expected),
                "{name}: {chunk}-byte chunks"
            );
        }
        assert_eq!(
            outcome_name(UploadOutcome::from_http_status(status)),
            str_of(case, "expected_outcome"),
            "{name}"
        );
        // The uplink reads the body of every answer that carries a config.
        let mut extractor = ConfigExtractor::new();
        assert_eq!(
            extractor.wanted(status, body.len()),
            body.len().min(MAX_RESPONSE_SCAN_BYTES),
            "{name}"
        );
        assert!(body.len() <= MAX_RESPONSE_SCAN_BYTES, "{name}");
    }
}

#[test]
fn invalid_config_responses_report_the_expected_error() {
    let vectors = load("upload_responses.json");
    let cases = array(&vectors, "invalid_config_responses");
    assert!(cases.len() >= 11);
    for case in cases {
        let name = str_of(case, "name");
        let body = str_of(case, "response_json").as_bytes();
        let expected_error = str_of(case, "expected_firmware_error");
        let expected_field = case
            .get("expected_firmware_error_field")
            .map(|field| field.as_str().unwrap());
        for chunk in [body.len(), 5, 1] {
            let error = extract(body, chunk)
                .expect_err(&format!("{name}: {chunk}-byte chunks accepted the config"));
            let (actual_error, actual_field) = error_name(error);
            assert_eq!(actual_error, expected_error, "{name}: {error:?}");
            if expected_field.is_some() {
                assert_eq!(actual_field, expected_field, "{name}: {error:?}");
            }
        }
    }
}

// DeviceConfig -------------------------------------------------------------------

#[test]
fn device_config_validation_cases_match_the_strict_parser() {
    let vectors = load("device_config.json");
    for case in array(&vectors, "validation_cases") {
        let name = str_of(case, "name");
        let config = &case["config"];
        let valid = case["valid"].as_bool().unwrap();
        let json = serde_json::to_string(config).unwrap();
        let result = parse_device_config_json(json.as_bytes());
        if valid {
            assert_eq!(result, Ok(device_config(config)), "{name}");
        } else {
            assert!(
                matches!(result, Err(ConfigParseError::Invalid(_))),
                "{name}: {result:?}"
            );
        }
    }
}

#[test]
fn device_config_tracking_modes_match_the_strict_parser() {
    let vectors = load("device_config.json");
    let base = array(&vectors, "validation_cases")
        .iter()
        .find(|case| case["valid"].as_bool() == Some(true))
        .map(|case| case["config"].clone())
        .unwrap();
    let with_mode = |mode: &str| {
        let mut config = base.clone();
        config["tracking_mode"] = Value::from(mode);
        serde_json::to_string(&config).unwrap()
    };
    for mode in array(&vectors["tracking_modes"], "valid") {
        let mode = mode.as_str().unwrap();
        let parsed = parse_device_config_json(with_mode(mode).as_bytes()).unwrap();
        assert_eq!(parsed.tracking_mode, tracking_mode(mode));
    }
    for mode in array(&vectors["tracking_modes"], "invalid") {
        let mode = mode.as_str().unwrap();
        assert_eq!(
            parse_device_config_json(with_mode(mode).as_bytes()),
            Err(ConfigParseError::InvalidTrackingMode),
            "{mode:?}"
        );
    }
}
