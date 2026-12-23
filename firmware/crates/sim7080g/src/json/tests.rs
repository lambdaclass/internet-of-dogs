//! JSON codec tests. `serde_json` (host-only dev-dependency) is the strict
//! RFC 8259 oracle; the field set and types mirror `TelemetryRequest` in
//! `backend/lib/internet_of_dogs/domain/telemetry.ex`.

use std::string::{String, ToString};

use proptest::prelude::*;
use serde_json::{Map, Value};
use tracker_core::{BatteryPercent, Coordinates, MicroDegrees, TelemetryFix, UnixTime};

use super::*;

const DEVICE: [u8; 16] = [
    0x6f, 0x1e, 0x3c, 0x52, 0x9a, 0x4b, 0x4c, 0x2d, 0x8e, 0x7f, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab,
];
const DEVICE_TEXT: &str = "6f1e3c52-9a4b-4c2d-8e7f-0123456789ab";

/// Field name -> JSON type of `TelemetryRequest` (backend decoder).
const SCHEMA: [(&str, Kind); 9] = [
    ("device_id", Kind::String),
    ("recorded_at", Kind::String),
    ("latitude", Kind::Number),
    ("longitude", Kind::Number),
    ("altitude_m", Kind::Number),
    ("accuracy_m", Kind::Number),
    ("speed_mps", Kind::Number),
    ("battery_pct", Kind::Integer),
    ("signal_rssi", Kind::Integer),
];
const REQUIRED: [&str; 4] = ["device_id", "recorded_at", "latitude", "longitude"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    String,
    Number,
    Integer,
}

fn full_fix() -> TelemetryFix {
    TelemetryFix::new(
        Coordinates::new(
            MicroDegrees::new(-34_603_700),
            MicroDegrees::new(-58_381_600),
        )
        .unwrap(),
        UnixTime::from_secs(1_797_258_600),
    )
    .with_altitude_m(25.5)
    .unwrap()
    .with_accuracy_m(4.0)
    .unwrap()
    .with_speed_mps(1.25)
    .unwrap()
    .with_battery(BatteryPercent::new(87).unwrap())
    .with_signal_rssi_dbm(-85)
}

fn encode(fix: &TelemetryFix) -> String {
    let mut out = [0_u8; SAFE_BATCH_BODY_BYTES];
    let len = encode_telemetry_json(&DEVICE, fix, &mut out).unwrap();
    String::from_utf8(out[..len].to_vec()).unwrap()
}

/// Validates one single-upload object (`TelemetryRequest`, with
/// `device_id`) against the backend schema and returns it.
fn check_schema(value: &Value) -> &Map<String, Value> {
    let object = check_fields(value, &SCHEMA);
    let device_id = object["device_id"].as_str().unwrap();
    assert_eq!(device_id.len(), 36);
    assert!(
        device_id
            .chars()
            .all(|c| c == '-' || (c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))
    );
    object
}

/// Validates one element of a batch `points` array: the `point_decoder`
/// fields only (the device is named once, in the envelope).
fn check_point_schema(value: &Value) -> &Map<String, Value> {
    let object = check_fields(value, &SCHEMA[1..]);
    assert!(
        !object.contains_key("device_id"),
        "points must not repeat device_id"
    );
    object
}

fn check_fields<'v>(value: &'v Value, schema: &[(&str, Kind)]) -> &'v Map<String, Value> {
    let object = value.as_object().expect("a JSON object");
    for key in object.keys() {
        assert!(
            schema.iter().any(|(name, _)| name == key),
            "unknown field `{key}`"
        );
    }
    for required in REQUIRED {
        if schema.iter().any(|(name, _)| *name == required) {
            assert!(object.contains_key(required), "missing `{required}`");
        }
    }
    for (name, kind) in schema {
        let Some(field) = object.get(*name) else {
            continue;
        };
        match kind {
            Kind::String => assert!(field.is_string(), "`{name}` must be a string"),
            Kind::Number => assert!(field.is_number(), "`{name}` must be a number"),
            Kind::Integer => assert!(
                field.is_i64() || field.is_u64(),
                "`{name}` must be an integer (the backend decodes it as one)"
            ),
        }
    }
    check_rfc3339(object["recorded_at"].as_str().unwrap());
    object
}

/// Validates a batch envelope: exactly `device_id` and a non-empty
/// `points` array. Returns the points.
fn check_batch(value: &Value) -> &[Value] {
    let object = value.as_object().expect("a JSON object");
    assert_eq!(object.len(), 2, "only device_id and points: {object:?}");
    assert_eq!(object["device_id"], DEVICE_TEXT);
    let points = object["points"].as_array().expect("points is an array");
    assert!(!points.is_empty(), "the backend rejects empty batches");
    for point in points {
        check_point_schema(point);
    }
    points
}

/// Strict `YYYY-MM-DDTHH:MM:SSZ` check, decoded independently.
fn check_rfc3339(text: &str) -> UnixTime {
    let bytes = text.as_bytes();
    assert_eq!(bytes.len(), RFC3339_LEN, "{text}");
    for (index, byte) in bytes.iter().enumerate() {
        match index {
            4 | 7 => assert_eq!(*byte, b'-'),
            10 => assert_eq!(*byte, b'T'),
            13 | 16 => assert_eq!(*byte, b':'),
            19 => assert_eq!(*byte, b'Z'),
            _ => assert!(byte.is_ascii_digit(), "{text}"),
        }
    }
    let number = |range: core::ops::Range<usize>| text[range].parse::<u16>().unwrap();
    CivilDateTime {
        year: number(0..4),
        month: number(5..7) as u8,
        day: number(8..10) as u8,
        hour: number(11..13) as u8,
        minute: number(14..16) as u8,
        second: number(17..19) as u8,
    }
    .to_unix()
    .expect("a real calendar instant")
}

#[test]
fn rfc3339_formatting() {
    let format =
        |secs| String::from_utf8(format_rfc3339_utc(UnixTime::from_secs(secs)).to_vec()).unwrap();
    assert_eq!(format(0), "1970-01-01T00:00:00Z");
    assert_eq!(format(1_797_258_600), "2026-12-14T14:30:00Z");
    assert_eq!(format(1_835_481_599), "2028-02-29T23:59:59Z");
    assert_eq!(format(u32::MAX), "2106-02-07T06:28:15Z");
}

#[test]
fn full_fix_matches_the_backend_example_byte_for_byte() {
    assert_eq!(
        encode(&full_fix()),
        "{\"device_id\":\"6f1e3c52-9a4b-4c2d-8e7f-0123456789ab\",\
         \"recorded_at\":\"2026-12-14T14:30:00Z\",\
         \"latitude\":-34.603700,\"longitude\":-58.381600,\
         \"altitude_m\":25.5,\"accuracy_m\":4.0,\"speed_mps\":1.25,\
         \"battery_pct\":87,\"signal_rssi\":-85}"
    );
}

#[test]
fn full_fix_is_strict_json_with_backend_field_types() {
    let text = encode(&full_fix());
    let value: Value = serde_json::from_str(&text).unwrap();
    let object = check_schema(&value);
    assert_eq!(object.len(), SCHEMA.len(), "every optional field present");
    assert_eq!(object["device_id"], DEVICE_TEXT);
    assert_eq!(object["recorded_at"], "2026-12-14T14:30:00Z");
    assert_eq!(object["latitude"].as_f64(), Some(-34.6037));
    assert_eq!(object["longitude"].as_f64(), Some(-58.3816));
    assert_eq!(object["altitude_m"].as_f64(), Some(25.5));
    assert_eq!(object["accuracy_m"].as_f64(), Some(4.0));
    assert_eq!(object["speed_mps"].as_f64(), Some(1.25));
    assert_eq!(object["battery_pct"].as_u64(), Some(87));
    assert_eq!(object["signal_rssi"].as_i64(), Some(-85));
}

#[test]
fn minimal_fix_omits_optional_fields() {
    let fix = TelemetryFix::new(Coordinates::ORIGIN, UnixTime::from_secs(1_767_225_600));
    let text = encode(&fix);
    assert_eq!(
        text,
        "{\"device_id\":\"6f1e3c52-9a4b-4c2d-8e7f-0123456789ab\",\
         \"recorded_at\":\"2026-01-01T00:00:00Z\",\"latitude\":0.000000,\"longitude\":0.000000}"
    );
    let value: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(check_schema(&value).len(), REQUIRED.len());
}

#[test]
fn measurements_round_to_two_decimals_without_negative_zero() {
    let at = |altitude: f32| {
        let fix = TelemetryFix::new(Coordinates::ORIGIN, UnixTime::from_secs(0))
            .with_altitude_m(altitude)
            .unwrap();
        let value: Value = serde_json::from_str(&encode(&fix)).unwrap();
        value.get("altitude_m").map(Value::to_string)
    };
    assert_eq!(at(-12.345).as_deref(), Some("-12.35"));
    assert_eq!(at(-0.004).as_deref(), Some("0.0"));
    assert_eq!(at(0.006).as_deref(), Some("0.01"));
    assert_eq!(at(0.004).as_deref(), Some("0.0"));
    assert_eq!(at(1.2).as_deref(), Some("1.2"));
    assert_eq!(at(9_999_999.0).as_deref(), Some("9999999.0"));
    assert_eq!(at(1.0e7), None, "absurd values are omitted, not fatal");
    assert_eq!(at(-3.0e38), None);
}

#[test]
fn small_buffers_are_rejected() {
    let mut tiny = [0_u8; 40];
    assert_eq!(
        encode_telemetry_json(&DEVICE, &full_fix(), &mut tiny),
        Err(ModemError::BufferTooSmall)
    );
    assert_eq!(
        encode_telemetry_batch_json(&DEVICE, &[full_fix()], &mut tiny),
        Err(ModemError::BufferTooSmall)
    );
    assert_eq!(
        encode_telemetry_batch_json(&DEVICE, &[full_fix()], &mut []),
        Err(ModemError::BufferTooSmall)
    );
    // The envelope fits but the first point does not.
    let mut envelope_only = [0_u8; BATCH_ENVELOPE_LEN + 10];
    assert_eq!(
        encode_telemetry_batch_json(&DEVICE, &[full_fix()], &mut envelope_only),
        Err(ModemError::BufferTooSmall)
    );
}

#[test]
fn empty_batches_are_rejected_before_encoding() {
    let mut out = [0_u8; SAFE_BATCH_BODY_BYTES];
    assert_eq!(
        encode_telemetry_batch_json(&DEVICE, &[], &mut out),
        Err(ModemError::InvalidArgument("fixes"))
    );
}

fn encode_point(fix: &TelemetryFix) -> String {
    let mut out = [0_u8; SAFE_BATCH_BODY_BYTES];
    let (len, packed) = encode_telemetry_batch_json(&DEVICE, &[*fix], &mut out).unwrap();
    assert_eq!(packed, 1);
    let text = std::str::from_utf8(&out[..len]).unwrap();
    let prefix = std::format!("{{\"device_id\":\"{DEVICE_TEXT}\",\"points\":[");
    text.strip_prefix(&prefix)
        .and_then(|rest| rest.strip_suffix("]}"))
        .unwrap()
        .to_string()
}

#[test]
fn batch_matches_the_backend_batch_example_byte_for_byte() {
    let mut out = [0_u8; SAFE_BATCH_BODY_BYTES];
    let minimal = TelemetryFix::new(Coordinates::ORIGIN, UnixTime::from_secs(1_767_225_600));
    let (len, packed) =
        encode_telemetry_batch_json(&DEVICE, &[full_fix(), minimal], &mut out).unwrap();
    assert_eq!(packed, 2);
    assert_eq!(
        std::str::from_utf8(&out[..len]).unwrap(),
        "{\"device_id\":\"6f1e3c52-9a4b-4c2d-8e7f-0123456789ab\",\"points\":[\
         {\"recorded_at\":\"2026-12-14T14:30:00Z\",\
         \"latitude\":-34.603700,\"longitude\":-58.381600,\
         \"altitude_m\":25.5,\"accuracy_m\":4.0,\"speed_mps\":1.25,\
         \"battery_pct\":87,\"signal_rssi\":-85},\
         {\"recorded_at\":\"2026-01-01T00:00:00Z\",\"latitude\":0.000000,\"longitude\":0.000000}]}"
    );
}

#[test]
fn envelope_length_matches_its_constant() {
    let point = encode_point(&full_fix());
    let mut out = [0_u8; SAFE_BATCH_BODY_BYTES];
    let (len, _) = encode_telemetry_batch_json(&DEVICE, &[full_fix()], &mut out).unwrap();
    assert_eq!(len, BATCH_ENVELOPE_LEN + point.len());
}

/// Every optional field at its widest textual form.
#[allow(
    clippy::excessive_precision,
    reason = "spells out the exact f32 value whose two-decimal rendering is widest"
)]
fn widest_fix() -> TelemetryFix {
    TelemetryFix::new(
        Coordinates::new(
            MicroDegrees::new(-90_000_000),
            MicroDegrees::new(-180_000_000),
        )
        .unwrap(),
        UnixTime::from_secs(u32::MAX),
    )
    // 1048575.875 is exact in f32 and rounds to 1048575.88.
    .with_altitude_m(-1_048_575.875)
    .unwrap()
    .with_accuracy_m(1_048_575.875)
    .unwrap()
    .with_speed_mps(1_048_575.875)
    .unwrap()
    .with_battery(BatteryPercent::FULL)
    .with_signal_rssi_dbm(i16::MIN)
}

#[test]
fn point_length_bounds_are_exact() {
    let widest = encode_point(&widest_fix());
    assert_eq!(widest.len(), MAX_POINT_JSON_LEN, "{widest}");
    let narrowest = encode_point(&TelemetryFix::new(
        Coordinates::ORIGIN,
        UnixTime::from_secs(0),
    ));
    assert_eq!(narrowest.len(), MIN_POINT_JSON_LEN, "{narrowest}");
    assert_eq!(
        encode_point(&full_fix()).len(),
        170,
        "typical full GNSS fix"
    );
}

#[test]
fn guaranteed_capacity_always_packs_completely() {
    let mut out = [0_u8; SAFE_BATCH_BODY_BYTES];
    let worst = [widest_fix(); GUARANTEED_BATCH_FIXES + 1];
    let (len, packed) = encode_telemetry_batch_json(&DEVICE, &worst, &mut out).unwrap();
    assert_eq!(packed, GUARANTEED_BATCH_FIXES);
    assert!(len <= SAFE_BATCH_BODY_BYTES);

    let narrowest = [TelemetryFix::new(Coordinates::ORIGIN, UnixTime::from_secs(0)); 16];
    let (len, packed) = encode_telemetry_batch_json(&DEVICE, &narrowest, &mut out).unwrap();
    assert_eq!(packed, MAX_BATCH_FIXES);
    assert!(len <= SAFE_BATCH_BODY_BYTES);
}

#[test]
fn batch_packs_as_many_fixes_as_fit_in_960_bytes() {
    let fixes = [full_fix(); 8];
    let single = encode_point(&full_fix()).len();
    let mut out = [0_u8; 2048];
    let (len, packed) = encode_telemetry_batch_json(&DEVICE, &fixes, &mut out).unwrap();
    assert!(len <= SAFE_BATCH_BODY_BYTES);
    assert_eq!(
        packed,
        (SAFE_BATCH_BODY_BYTES - BATCH_ENVELOPE_LEN + 1) / (single + 1)
    );
    assert_eq!(packed, 5, "five typical GNSS fixes per request");
    let value: Value = serde_json::from_slice(&out[..len]).unwrap();
    assert_eq!(check_batch(&value).len(), packed);
}

fn fix_strategy() -> impl Strategy<Value = TelemetryFix> {
    (
        -90_000_000_i32..=90_000_000,
        -180_000_000_i32..=180_000_000,
        any::<u32>(),
        proptest::option::of(-1.0e7_f32..1.0e7),
        proptest::option::of(0.0_f32..1.0e5),
        proptest::option::of(0.0_f32..500.0),
        proptest::option::of(0_u8..=100),
        proptest::option::of(any::<i16>()),
    )
        .prop_map(
            |(lat, lon, secs, altitude, accuracy, speed, battery, rssi)| {
                let mut fix = TelemetryFix::new(
                    Coordinates::new(MicroDegrees::new(lat), MicroDegrees::new(lon)).unwrap(),
                    UnixTime::from_secs(secs),
                );
                if let Some(altitude) = altitude {
                    fix = fix.with_altitude_m(altitude).unwrap();
                }
                if let Some(accuracy) = accuracy {
                    fix = fix.with_accuracy_m(accuracy).unwrap();
                }
                if let Some(speed) = speed {
                    fix = fix.with_speed_mps(speed).unwrap();
                }
                if let Some(battery) = battery {
                    fix = fix.with_battery(BatteryPercent::new(battery).unwrap());
                }
                if let Some(rssi) = rssi {
                    fix = fix.with_signal_rssi_dbm(rssi);
                }
                fix
            },
        )
}

/// The raw text of a top-level numeric field in a single-object document.
fn raw_field<'a>(document: &'a str, name: &str) -> &'a str {
    let key = std::format!("\"{name}\":");
    let start = document.find(&key).unwrap() + key.len();
    let rest = &document[start..];
    let end = rest.find([',', '}']).unwrap();
    &rest[..end]
}

fn assert_close(field: Option<&Value>, expected: Option<f32>) {
    match (field, expected) {
        (None, None) => {}
        (Some(value), Some(expected)) => {
            let actual = value.as_f64().unwrap();
            let tolerance = 0.005 + f64::from(expected).abs() * 1e-6;
            assert!(
                (actual - f64::from(expected)).abs() <= tolerance,
                "{actual} vs {expected}"
            );
            assert_ne!(value.to_string(), "-0.0");
        }
        other => panic!("presence mismatch: {other:?}"),
    }
}

proptest! {
    #[test]
    fn every_fix_encodes_to_schema_valid_json(fix in fix_strategy()) {
        let text = encode(&fix);
        prop_assert!(text.len() <= SAFE_BATCH_BODY_BYTES);
        let value: Value = serde_json::from_str(&text).unwrap();
        let object = check_schema(&value);
        prop_assert_eq!(check_rfc3339(object["recorded_at"].as_str().unwrap()), fix.recorded_at());
        // Exact text as emitted (serde_json would re-render the number).
        let micro = |name: &str| {
            let text = raw_field(&text, name);
            let (whole, fraction) = text.split_once('.').unwrap();
            assert_eq!(fraction.len(), 6, "{text}");
            let magnitude = whole.trim_start_matches('-').parse::<i64>().unwrap() * 1_000_000
                + fraction.parse::<i64>().unwrap();
            if text.starts_with('-') { -magnitude } else { magnitude }
        };
        prop_assert_eq!(micro("latitude"), i64::from(fix.coordinates().latitude().get()));
        prop_assert_eq!(micro("longitude"), i64::from(fix.coordinates().longitude().get()));
        assert_close(object.get("altitude_m"), fix.altitude_m());
        assert_close(object.get("accuracy_m"), fix.accuracy_m());
        assert_close(object.get("speed_mps"), fix.speed_mps());
        prop_assert_eq!(
            object.get("battery_pct").and_then(Value::as_u64),
            fix.battery().map(|b| u64::from(b.get()))
        );
        prop_assert_eq!(
            object.get("signal_rssi").and_then(Value::as_i64),
            fix.signal_rssi_dbm().map(i64::from)
        );
    }

    #[test]
    fn batches_are_valid_maximal_and_within_budget(
        fixes in proptest::collection::vec(fix_strategy(), 0..14),
        capacity in 0_usize..1200,
    ) {
        let mut out = std::vec![0_u8; capacity];
        let budget = SAFE_BATCH_BODY_BYTES.min(capacity);
        match encode_telemetry_batch_json(&DEVICE, &fixes, &mut out) {
            Ok((len, packed)) => {
                prop_assert!(len <= budget);
                prop_assert!(packed >= 1);
                let value: Value = serde_json::from_slice(&out[..len]).unwrap();
                let points = check_batch(&value);
                prop_assert_eq!(points.len(), packed);
                for (point, fix) in points.iter().zip(&fixes) {
                    prop_assert_eq!(
                        check_rfc3339(point["recorded_at"].as_str().unwrap()),
                        fix.recorded_at()
                    );
                }
                if let Some(next) = fixes.get(packed) {
                    // Maximal: the next fix would not have fit.
                    prop_assert!(len + 1 + encode_point(next).len() > budget);
                }
                if budget == SAFE_BATCH_BODY_BYTES {
                    prop_assert!(packed >= fixes.len().min(GUARANTEED_BATCH_FIXES));
                }
            }
            Err(ModemError::InvalidArgument("fixes")) => prop_assert!(fixes.is_empty()),
            Err(error) => {
                prop_assert_eq!(error, ModemError::BufferTooSmall);
                let first = encode_point(&fixes[0]).len();
                prop_assert!(BATCH_ENVELOPE_LEN + first > budget);
            }
        }
    }
}
