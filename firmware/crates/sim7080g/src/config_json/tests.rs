//! `"config"` extraction and parsing tests. `serde_json` (host-only
//! dev-dependency) is the oracle for the generated documents; the field set
//! mirrors `to_json` in `backend/lib/internet_of_dogs/domain/device_config.ex`.

use std::string::{String, ToString};
use std::vec::Vec;

use proptest::prelude::*;
use serde_json::{Map, Value, json};
use tracker_core::config::ConfigError;

use super::*;

const DEVICE_TEXT: &str = "5e7a3c10-9b2d-4f61-8a07-c43e52d1960f";
const DEVICE: [u8; 16] = [
    0x5e, 0x7a, 0x3c, 0x10, 0x9b, 0x2d, 0x4f, 0x61, 0x8a, 0x07, 0xc4, 0x3e, 0x52, 0xd1, 0x96, 0x0f,
];

/// The backend's `DeviceConfig` JSON, byte for byte as `to_json` emits it
/// (compact, keys in declaration order).
const BACKEND_CONFIG: &str = concat!(
    r#"{"device_id":"5e7a3c10-9b2d-4f61-8a07-c43e52d1960f","config_version":2,"#,
    r#""tracking_mode":"live","normal_interval_s":300,"live_interval_s":30,"#,
    r#""eco_interval_s":900,"stationary_max_interval_s":1800,"stationary_radius_m":25,"#,
    r#""gnss_timeout_warm_s":75,"gnss_timeout_cold_s":90,"max_batches_per_wake":8}"#
);

fn expected() -> DeviceConfig {
    DeviceConfig {
        device_id: DEVICE,
        config_version: 2,
        tracking_mode: TrackingMode::Live,
        ..DeviceConfig::DEFAULT
    }
}

/// A `201` batch answer shaped like `handlers/telemetry.gleam`: two echoed
/// rows, the zone status, alerts whose messages contain `"config"`, and the
/// configuration last.
fn created_body(config: &str) -> String {
    let row = |at: &str, battery: u8| {
        std::format!(
            r#"{{"device_id":"{DEVICE_TEXT}","recorded_at":"{at}","received_at":"2026-12-14T15:00:01.204Z","latitude":-34.6037,"longitude":-58.3816,"altitude_m":25.0,"accuracy_m":4.5,"speed_mps":null,"battery_pct":{battery},"signal_rssi":-85}}"#
        )
    };
    std::format!(
        r#"{{"accepted":2,"duplicates":0,"telemetry":[{},{}],"geofence_status":[{{"safe_zone_id":"0b1e8f8e-3c1a-4f0e-9a51-6f2b8c0d9e11","name":"Home \"config\": yard","inside":false,"distance_m":212.31}}],"alerts_triggered":[{{"id":"7d4c","device_id":"{DEVICE_TEXT}","safe_zone_id":null,"alert_type":"low_battery","message":"Rex \\\"config\\\":{{ battery is low (19%)","latitude":-34.6037,"longitude":-58.3816,"recorded_at":"2026-12-14T14:59:00Z","created_at":"2026-12-14T15:00:01.204Z","acknowledged_at":null,"config":{{"device_id":"not-the-root"}}}}],"config":{config}}}"#,
        row("2026-12-14T14:54:00Z", 21),
        row("2026-12-14T14:59:00Z", 19),
    )
}

fn extract_in_chunks(body: &[u8], chunk: usize) -> Result<DeviceConfig, ConfigParseError> {
    let mut extractor = ConfigExtractor::new();
    for piece in body.chunks(chunk.max(1)) {
        extractor.feed(piece);
    }
    extractor.finish()
}

fn extract(body: &str) -> Result<DeviceConfig, ConfigParseError> {
    extract_in_chunks(body.as_bytes(), body.len().max(1))
}

// ---------------------------------------------------------------------------
// parse_device_config_json
// ---------------------------------------------------------------------------

#[test]
fn parses_the_backend_config_byte_for_byte() {
    assert_eq!(
        parse_device_config_json(BACKEND_CONFIG.as_bytes()),
        Ok(expected())
    );
}

#[test]
fn whitespace_key_order_unknown_keys_and_upper_case_uuid_are_accepted() {
    let text = r#"
      { "max_batches_per_wake" : 8, "gnss_timeout_cold_s":90 ,"gnss_timeout_warm_s":75,
        "future_flag": {"nested": [1, 2.5e3, -0.0, "x\"y", true, false, null, {}]},
        "stationary_radius_m":25,"stationary_max_interval_s":1800,"eco_interval_s":900,
        "live_interval_s":30,"normal_interval_s":300,"tracking_mode":"live",
        "config_version":2,"device_id":"5E7A3C10-9B2D-4F61-8A07-C43E52D1960F",
        "comment": "\u00e9\n" }
    "#;
    assert_eq!(parse_device_config_json(text.as_bytes()), Ok(expected()));
}

#[test]
fn every_field_is_required() {
    let full: Map<String, Value> = serde_json::from_str(BACKEND_CONFIG).unwrap();
    for name in FIELDS {
        let mut object = full.clone();
        object.remove(name);
        let text = serde_json::to_string(&object).unwrap();
        assert_eq!(
            parse_device_config_json(text.as_bytes()),
            Err(ConfigParseError::MissingField(name)),
            "{name}"
        );
    }
}

#[test]
fn integer_fields_reject_fractions_signs_strings_and_overflow() {
    let cases: [(&str, ConfigParseError); 9] = [
        ("300.0", ConfigParseError::WrongType("normal_interval_s")),
        ("3e2", ConfigParseError::WrongType("normal_interval_s")),
        ("\"300\"", ConfigParseError::WrongType("normal_interval_s")),
        ("true", ConfigParseError::WrongType("normal_interval_s")),
        ("null", ConfigParseError::WrongType("normal_interval_s")),
        ("-300", ConfigParseError::Overflow("normal_interval_s")),
        (
            "4294967296",
            ConfigParseError::Overflow("normal_interval_s"),
        ),
        (
            "99999999999999999999999",
            ConfigParseError::Overflow("normal_interval_s"),
        ),
        ("0300", ConfigParseError::Malformed),
    ];
    for (value, error) in cases {
        let text = BACKEND_CONFIG.replace(
            "\"normal_interval_s\":300",
            &std::format!("\"normal_interval_s\":{value}"),
        );
        assert_eq!(
            parse_device_config_json(text.as_bytes()),
            Err(error),
            "{value}"
        );
    }
    // A u16 field holding a u32 value.
    let text = BACKEND_CONFIG.replace(
        "\"stationary_radius_m\":25",
        "\"stationary_radius_m\":65536",
    );
    assert_eq!(
        parse_device_config_json(text.as_bytes()),
        Err(ConfigParseError::Overflow("stationary_radius_m"))
    );
    // `-0` is zero, which then fails validation, not the integer parser.
    let text = BACKEND_CONFIG.replace("\"max_batches_per_wake\":8", "\"max_batches_per_wake\":-0");
    assert!(matches!(
        parse_device_config_json(text.as_bytes()),
        Err(ConfigParseError::Invalid(ConfigError::OutOfRange { .. }))
    ));
}

#[test]
fn strings_are_checked() {
    for (from, to, error) in [
        (DEVICE_TEXT, "not-a-uuid", ConfigParseError::InvalidUuid),
        (DEVICE_TEXT, "", ConfigParseError::InvalidUuid),
        (
            "\"live\"",
            "\"LIVE\"",
            ConfigParseError::InvalidTrackingMode,
        ),
        (
            "\"live\"",
            "\"li\\u0076e\"",
            ConfigParseError::WrongType("tracking_mode"),
        ),
        (
            "\"live\"",
            "1",
            ConfigParseError::WrongType("tracking_mode"),
        ),
        (
            &std::format!("\"{DEVICE_TEXT}\""),
            "null",
            ConfigParseError::WrongType("device_id"),
        ),
    ] {
        let text = BACKEND_CONFIG.replacen(from, to, 1);
        assert_eq!(
            parse_device_config_json(text.as_bytes()),
            Err(error),
            "{to}"
        );
    }
}

#[test]
fn values_must_pass_validate() {
    let text = BACKEND_CONFIG.replace("\"live_interval_s\":30", "\"live_interval_s\":301");
    assert!(matches!(
        parse_device_config_json(text.as_bytes()),
        Err(ConfigParseError::Invalid(ConfigError::OutOfRange { .. }))
    ));
    let text = BACKEND_CONFIG.replace("\"gnss_timeout_warm_s\":75", "\"gnss_timeout_warm_s\":95");
    assert!(matches!(
        parse_device_config_json(text.as_bytes()),
        Err(ConfigParseError::Invalid(_))
    ));
}

#[test]
fn structure_errors() {
    let duplicate = BACKEND_CONFIG.replacen("{", "{\"config_version\":3,", 1);
    for (text, error) in [
        ("", ConfigParseError::Malformed),
        ("[]", ConfigParseError::Malformed),
        ("{}", ConfigParseError::MissingField("device_id")),
        (&duplicate, ConfigParseError::DuplicateKey),
        (
            &std::format!("{BACKEND_CONFIG} x"),
            ConfigParseError::Malformed,
        ),
        (
            &std::format!("{BACKEND_CONFIG}{{}}"),
            ConfigParseError::Malformed,
        ),
        (
            &BACKEND_CONFIG.replacen(",", ",,", 1),
            ConfigParseError::Malformed,
        ),
        (
            &BACKEND_CONFIG.replacen("}", ",}", 1),
            ConfigParseError::Malformed,
        ),
        (
            &BACKEND_CONFIG.replacen("{", "{\"x\":\"a\u{1}b\",", 1),
            ConfigParseError::Malformed,
        ),
        (
            &BACKEND_CONFIG.replacen("{", "{\"x\":\"\\q\",", 1),
            ConfigParseError::Malformed,
        ),
        (
            &BACKEND_CONFIG.replacen("{", "{\"x\":tru,", 1),
            ConfigParseError::Malformed,
        ),
        (
            &BACKEND_CONFIG.replacen("{", "{\"x\":[1,],", 1),
            ConfigParseError::Malformed,
        ),
        (
            &BACKEND_CONFIG.replacen("{", "{\"x\":{\"a\"},", 1),
            ConfigParseError::Malformed,
        ),
        (
            &BACKEND_CONFIG.replacen("{", "{\"x\":[}],", 1),
            ConfigParseError::Malformed,
        ),
    ] {
        assert_eq!(
            parse_device_config_json(text.as_bytes()),
            Err(error),
            "{text}"
        );
    }
}

#[test]
fn nesting_is_bounded() {
    let depth = usize::from(MAX_JSON_DEPTH);
    let nested = |levels: usize| {
        std::format!(
            "{{\"x\":{}{},{}",
            "[".repeat(levels),
            "]".repeat(levels),
            &BACKEND_CONFIG[1..]
        )
    };
    assert_eq!(
        parse_device_config_json(nested(depth).as_bytes()),
        Ok(expected())
    );
    assert_eq!(
        parse_device_config_json(nested(depth + 1).as_bytes()),
        Err(ConfigParseError::Malformed)
    );
}

// ---------------------------------------------------------------------------
// ConfigExtractor
// ---------------------------------------------------------------------------

#[test]
fn extracts_config_from_a_created_response_with_decoys() {
    let body = created_body(BACKEND_CONFIG);
    assert!(body.len() > 1000, "a realistic multi-row body");
    let value: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["config"]["config_version"], 2, "the oracle agrees");
    for chunk in [1, 2, 3, 7, 64, 512, body.len()] {
        assert_eq!(
            extract_in_chunks(body.as_bytes(), chunk),
            Ok(expected()),
            "{chunk}"
        );
    }
}

#[test]
fn extracts_config_from_a_conflict_response() {
    let body = std::format!(
        r#"{{"error":"All telemetry points in batch have already been received","accepted":0,"duplicates":3,"config":{BACKEND_CONFIG}}}"#
    );
    assert_eq!(extract(&body), Ok(expected()));
}

#[test]
fn only_the_root_config_key_counts() {
    // Nested "config" members, an escaped key spelling "config", and keys
    // that merely start or end like it.
    let body = std::format!(
        r#"{{"a":{{"config":{{"device_id":"x"}}}},"confi\u0067":1,"configs":{{}},"xconfig":[],"b":["config",{{"config":2}}],"config":{BACKEND_CONFIG}}}"#
    );
    assert_eq!(extract(&body), Ok(expected()));
    assert_eq!(
        extract(r#"{"a":{"config":{"device_id":"x"}},"confi\u0067":{}}"#),
        Err(ConfigParseError::NotFound)
    );
}

#[test]
fn extractor_errors() {
    let long = std::format!(
        r#"{{"config":{{"padding":"{}",{}}}"#,
        "x".repeat(CONFIG_JSON_CAPACITY),
        &BACKEND_CONFIG[1..]
    );
    for (body, error) in [
        (r#"{"accepted":1}"#.to_string(), ConfigParseError::NotFound),
        (
            r#"{"config":null}"#.to_string(),
            ConfigParseError::WrongType("config"),
        ),
        (
            r#"{"config":[1]}"#.to_string(),
            ConfigParseError::WrongType("config"),
        ),
        (
            r#"{"config":"{}"}"#.to_string(),
            ConfigParseError::WrongType("config"),
        ),
        (
            std::format!(r#"{{"config":{BACKEND_CONFIG},"config":{BACKEND_CONFIG}}}"#),
            ConfigParseError::DuplicateKey,
        ),
        (long, ConfigParseError::TooLarge),
        ("[]".to_string(), ConfigParseError::Malformed),
        ("\"config\"".to_string(), ConfigParseError::Malformed),
        ("{\"a\" 1}".to_string(), ConfigParseError::Malformed),
        ("{\"a\":1 \"b\":2}".to_string(), ConfigParseError::Malformed),
        ("{\"a\":1,}".to_string(), ConfigParseError::Malformed),
        ("{\"a\":[1}".to_string(), ConfigParseError::Malformed),
        ("{\"a\":1}}".to_string(), ConfigParseError::NotFound),
        ("{1:2}".to_string(), ConfigParseError::Malformed),
        ("".to_string(), ConfigParseError::Truncated),
        (
            std::format!(r#"{{"accepted":1,"config":{}"#, &BACKEND_CONFIG[..40]),
            ConfigParseError::Truncated,
        ),
        (
            r#"{"accepted":1,"tel"#.to_string(),
            ConfigParseError::Truncated,
        ),
    ] {
        assert_eq!(extract(&body), Err(error), "{body}");
    }
}

#[test]
fn a_complete_config_survives_a_cut_after_it() {
    let body = std::format!(r#"{{"config":{BACKEND_CONFIG},"later":"cut her"#);
    let mut extractor = ConfigExtractor::new();
    extractor.feed(body.as_bytes());
    assert!(!extractor.is_finished());
    assert_eq!(extractor.config_json(), Some(BACKEND_CONFIG.as_bytes()));
    assert_eq!(extractor.finish(), Ok(expected()));
}

#[test]
fn input_after_the_root_closes_is_ignored() {
    let body = std::format!(r#"{{"config":{BACKEND_CONFIG}}}"#);
    let mut extractor = ConfigExtractor::new();
    extractor.feed(body.as_bytes());
    assert!(extractor.is_finished());
    assert_eq!(extractor.scanned(), body.len());
    extractor.feed(b"garbage {{{");
    assert_eq!(extractor.scanned(), body.len());
    assert_eq!(extractor.finish(), Ok(expected()));
}

#[test]
fn body_sink_reads_only_answers_that_carry_a_config() {
    let mut extractor = ConfigExtractor::new();
    assert_eq!(extractor.wanted(201, 3000), 3000);
    assert_eq!(extractor.wanted(200, 10), 10);
    assert_eq!(extractor.wanted(409, 400), 400);
    assert_eq!(
        extractor.wanted(201, 10 * MAX_RESPONSE_SCAN_BYTES),
        MAX_RESPONSE_SCAN_BYTES
    );
    for status in [400, 401, 403, 404, 413, 500, 503, 504] {
        assert_eq!(extractor.wanted(status, 100), 0, "{status}");
    }
    let body = created_body(BACKEND_CONFIG);
    let mut consumed = 0;
    for chunk in body.as_bytes().chunks(512) {
        consumed += chunk.len();
        if !extractor.consume(chunk) {
            break;
        }
    }
    assert_eq!(consumed, body.len(), "reads until the root closes");
    assert_eq!(extractor.finish(), Ok(expected()));
}

#[test]
fn errors_render() {
    for error in [
        ConfigParseError::NotFound,
        ConfigParseError::Truncated,
        ConfigParseError::TooLarge,
        ConfigParseError::Malformed,
        ConfigParseError::DuplicateKey,
        ConfigParseError::MissingField("device_id"),
        ConfigParseError::WrongType("config"),
        ConfigParseError::Overflow("normal_interval_s"),
        ConfigParseError::InvalidUuid,
        ConfigParseError::InvalidTrackingMode,
        ConfigParseError::Invalid(ConfigError::DeviceIdMismatch),
    ] {
        assert!(!error.to_string().is_empty());
    }
}

// ---------------------------------------------------------------------------
// Properties
// ---------------------------------------------------------------------------

/// Arbitrary JSON values, strings biased towards the tricky characters.
fn json_value() -> impl Strategy<Value = Value> {
    let text =
        proptest::string::string_regex(r#"(config|[\\"{}\[\]:,]|[a-z ]|\u{e9}|\n){0,12}"#).unwrap();
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        (-1.0e6_f64..1.0e6).prop_map(Value::from),
        text.prop_map(Value::String),
    ];
    leaf.prop_recursive(4, 48, 6, |inner| {
        let key =
            proptest::string::string_regex(r#"(config|confi|configs|[a-z"\\]){1,3}"#).unwrap();
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..5).prop_map(Value::Array),
            proptest::collection::vec((key, inner), 0..5)
                .prop_map(|members| Value::Object(members.into_iter().collect())),
        ]
    })
}

fn config_strategy() -> impl Strategy<Value = DeviceConfig> {
    (
        any::<[u8; 16]>(),
        any::<u32>(),
        prop_oneof![
            Just(TrackingMode::Normal),
            Just(TrackingMode::Live),
            Just(TrackingMode::Eco)
        ],
        15_u32..=300,
        0_u32..3000,
        0_u32..4000,
        0_u32..4000,
        5_u16..=500,
        10_u16..=300,
        0_u16..200,
        1_u8..=32,
    )
        .prop_map(
            |(
                id,
                version,
                mode,
                live,
                normal_extra,
                eco_extra,
                stationary_extra,
                radius,
                warm,
                cold_extra,
                batches,
            )| {
                let normal = live.max(60).saturating_add(normal_extra).min(3600);
                let eco = normal.max(300).saturating_add(eco_extra).min(7200);
                DeviceConfig {
                    device_id: id,
                    config_version: version,
                    tracking_mode: mode,
                    live_interval_s: live,
                    normal_interval_s: normal,
                    eco_interval_s: eco,
                    stationary_max_interval_s: normal.saturating_add(stationary_extra).min(7200),
                    stationary_radius_m: radius,
                    gnss_timeout_warm_s: warm,
                    gnss_timeout_cold_s: warm.saturating_add(cold_extra).min(300),
                    max_batches_per_wake: batches,
                }
            },
        )
}

fn config_json(config: &DeviceConfig) -> Value {
    json!({
        "device_id": format_uuid(&config.device_id).as_str(),
        "config_version": config.config_version,
        "tracking_mode": match config.tracking_mode {
            TrackingMode::Normal => "normal",
            TrackingMode::Live => "live",
            TrackingMode::Eco => "eco",
        },
        "normal_interval_s": config.normal_interval_s,
        "live_interval_s": config.live_interval_s,
        "eco_interval_s": config.eco_interval_s,
        "stationary_max_interval_s": config.stationary_max_interval_s,
        "stationary_radius_m": config.stationary_radius_m,
        "gnss_timeout_warm_s": config.gnss_timeout_warm_s,
        "gnss_timeout_cold_s": config.gnss_timeout_cold_s,
        "max_batches_per_wake": config.max_batches_per_wake,
    })
}

use tracker_core::config::format_uuid;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Any configuration the backend can send round-trips, inside a
    /// response with arbitrary other members (before and after it), fed in
    /// arbitrary chunks.
    #[test]
    fn extraction_finds_the_root_config_among_arbitrary_members(
        config in config_strategy(),
        before in proptest::collection::vec(json_value(), 0..4),
        after in proptest::collection::vec(json_value(), 0..3),
        chunk in 1_usize..64,
        pretty in any::<bool>(),
    ) {
        prop_assume!(config.validate().is_ok());
        let mut members = Vec::new();
        for (index, value) in before.into_iter().enumerate() {
            members.push((std::format!("before{index}"), value));
        }
        members.push(("config".to_string(), config_json(&config)));
        for (index, value) in after.into_iter().enumerate() {
            members.push((std::format!("after{index}"), value));
        }
        let document = Value::Object(members.into_iter().collect());
        let text = if pretty {
            serde_json::to_string_pretty(&document).unwrap()
        } else {
            serde_json::to_string(&document).unwrap()
        };
        prop_assert_eq!(extract_in_chunks(text.as_bytes(), chunk), Ok(config));
    }

    /// Documents without a root `"config"` never yield one, whatever they
    /// contain deeper down.
    #[test]
    fn documents_without_a_root_config_report_not_found(
        members in proptest::collection::vec(json_value(), 0..5),
        chunk in 1_usize..64,
    ) {
        let document = Value::Object(
            members
                .into_iter()
                .enumerate()
                .map(|(index, value)| (std::format!("m{index}"), value))
                .collect(),
        );
        let text = serde_json::to_string(&document).unwrap();
        prop_assert_eq!(
            extract_in_chunks(text.as_bytes(), chunk),
            Err(ConfigParseError::NotFound)
        );
    }

    /// Arbitrary bytes never panic, and the verdict does not depend on how
    /// the input is chunked.
    #[test]
    fn arbitrary_input_is_chunking_independent(
        bytes in proptest::collection::vec(any::<u8>(), 0..600),
        chunk in 1_usize..32,
    ) {
        let whole = extract_in_chunks(&bytes, bytes.len().max(1));
        prop_assert_eq!(extract_in_chunks(&bytes, chunk), whole);
        let _ = parse_device_config_json(&bytes);
    }

    /// Mutating a valid response (flipping, dropping or inserting a byte)
    /// never panics and never yields a configuration that fails
    /// validation.
    #[test]
    fn mutated_responses_never_yield_invalid_configs(
        position in any::<prop::sample::Index>(),
        byte in any::<u8>(),
        mode in 0_u8..3,
        chunk in 1_usize..64,
    ) {
        let mut bytes = created_body(BACKEND_CONFIG).into_bytes();
        let at = position.index(bytes.len());
        match mode {
            0 => bytes[at] ^= byte | 1,
            1 => { bytes.remove(at); }
            _ => bytes.insert(at, byte),
        }
        if let Ok(config) = extract_in_chunks(&bytes, chunk) {
            prop_assert!(config.validate().is_ok());
        }
    }

    /// The strict parser agrees with `serde_json` on what a valid backend
    /// configuration is.
    #[test]
    fn parser_matches_the_oracle(config in config_strategy(), pretty in any::<bool>()) {
        let value = config_json(&config);
        let text = if pretty {
            serde_json::to_string_pretty(&value).unwrap()
        } else {
            serde_json::to_string(&value).unwrap()
        };
        match config.validate() {
            Ok(()) => prop_assert_eq!(parse_device_config_json(text.as_bytes()), Ok(config)),
            Err(error) => prop_assert_eq!(
                parse_device_config_json(text.as_bytes()),
                Err(ConfigParseError::Invalid(error))
            ),
        }
    }
}
