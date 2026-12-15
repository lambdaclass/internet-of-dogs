import gleam/dynamic/decode
import gleam/int
import gleam/json
import gleam/list
import gleam/option.{None, Some}
import gleam/result
import pet_tracker/domain/device_config.{
  type DeviceConfig, ConfigPatch, DeviceConfig, Eco, Live, Normal, PatchRequest,
}
import pet_tracker/domain/uuid

fn device_id() -> uuid.Uuid {
  let assert Ok(id) = uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
  id
}

fn defaults() -> DeviceConfig {
  device_config.default(device_id())
}

fn empty_patch() -> device_config.ConfigPatch {
  ConfigPatch(
    tracking_mode: None,
    normal_interval_s: None,
    live_interval_s: None,
    eco_interval_s: None,
    stationary_max_interval_s: None,
    stationary_radius_m: None,
    gnss_timeout_warm_s: None,
    gnss_timeout_cold_s: None,
    max_batches_per_wake: None,
  )
}

// Defaults --------------------------------------------------------------------

pub fn default_matches_firmware_and_is_valid_test() {
  // tracker-core DeviceConfig::DEFAULT, except that the backend starts at
  // version 1 so the first piggybacked config is newer than the firmware's 0.
  assert defaults()
    == DeviceConfig(
      device_id: device_id(),
      config_version: 1,
      tracking_mode: Normal,
      normal_interval_s: 300,
      live_interval_s: 30,
      eco_interval_s: 900,
      stationary_max_interval_s: 1800,
      stationary_radius_m: 25,
      gnss_timeout_warm_s: 45,
      gnss_timeout_cold_s: 90,
      max_batches_per_wake: 8,
    )
  assert device_config.validate(defaults()) == Ok(defaults())
}

pub fn bounds_match_firmware_test() {
  assert device_config.normal_interval_s_bounds == #(60, 3600)
  assert device_config.live_interval_s_bounds == #(15, 300)
  assert device_config.eco_interval_s_bounds == #(300, 7200)
  assert device_config.stationary_max_interval_s_bounds == #(60, 7200)
  assert device_config.stationary_radius_m_bounds == #(5, 500)
  assert device_config.gnss_timeout_warm_s_bounds == #(10, 300)
  assert device_config.gnss_timeout_cold_s_bounds == #(10, 300)
  assert device_config.max_batches_per_wake_bounds == #(1, 32)
}

// Static bounds -----------------------------------------------------------------

/// Each field with a setter on a base config in which the field's whole
/// static range also satisfies the cross-field rules.
fn bounded_fields() -> List(#(String, #(Int, Int), fn(Int) -> DeviceConfig)) {
  let base = defaults()
  [
    #("normal_interval_s", device_config.normal_interval_s_bounds, fn(value) {
      DeviceConfig(
        ..base,
        live_interval_s: 15,
        eco_interval_s: 7200,
        stationary_max_interval_s: 7200,
        normal_interval_s: value,
      )
    }),
    #("live_interval_s", device_config.live_interval_s_bounds, fn(value) {
      DeviceConfig(..base, live_interval_s: value)
    }),
    #("eco_interval_s", device_config.eco_interval_s_bounds, fn(value) {
      DeviceConfig(..base, eco_interval_s: value)
    }),
    #(
      "stationary_max_interval_s",
      device_config.stationary_max_interval_s_bounds,
      fn(value) {
        DeviceConfig(
          ..base,
          live_interval_s: 15,
          normal_interval_s: 60,
          stationary_max_interval_s: value,
        )
      },
    ),
    #(
      "stationary_radius_m",
      device_config.stationary_radius_m_bounds,
      fn(value) { DeviceConfig(..base, stationary_radius_m: value) },
    ),
    #(
      "gnss_timeout_warm_s",
      device_config.gnss_timeout_warm_s_bounds,
      fn(value) {
        DeviceConfig(
          ..base,
          gnss_timeout_cold_s: 300,
          gnss_timeout_warm_s: value,
        )
      },
    ),
    #(
      "gnss_timeout_cold_s",
      device_config.gnss_timeout_cold_s_bounds,
      fn(value) {
        DeviceConfig(
          ..base,
          gnss_timeout_warm_s: 10,
          gnss_timeout_cold_s: value,
        )
      },
    ),
    #(
      "max_batches_per_wake",
      device_config.max_batches_per_wake_bounds,
      fn(value) { DeviceConfig(..base, max_batches_per_wake: value) },
    ),
  ]
}

pub fn static_bounds_are_inclusive_test() {
  list.each(bounded_fields(), fn(entry) {
    let #(_field, #(min, max), set) = entry
    assert device_config.validate(set(min)) == Ok(set(min))
    assert device_config.validate(set(max)) == Ok(set(max))
  })
}

pub fn static_bounds_reject_out_of_range_test() {
  list.each(bounded_fields(), fn(entry) {
    let #(field, #(min, max), set) = entry
    let message =
      field
      <> " must be between "
      <> int.to_string(min)
      <> " and "
      <> int.to_string(max)
    assert device_config.validate(set(min - 1)) == Error(message)
    assert device_config.validate(set(max + 1)) == Error(message)
  })
}

// Cross-field rules -------------------------------------------------------------

pub fn live_must_not_exceed_normal_test() {
  assert device_config.validate(
      DeviceConfig(..defaults(), live_interval_s: 120, normal_interval_s: 90),
    )
    == Error(
      "live_interval_s must be less than or equal to normal_interval_s (120 > 90)",
    )
}

pub fn normal_must_not_exceed_eco_test() {
  assert device_config.validate(
      DeviceConfig(..defaults(), normal_interval_s: 1200, eco_interval_s: 600),
    )
    == Error(
      "normal_interval_s must be less than or equal to eco_interval_s (1200 > 600)",
    )
}

pub fn normal_must_not_exceed_stationary_max_test() {
  assert device_config.validate(
      DeviceConfig(..defaults(), stationary_max_interval_s: 299),
    )
    == Error(
      "normal_interval_s must be less than or equal to stationary_max_interval_s (300 > 299)",
    )
}

pub fn warm_timeout_must_not_exceed_cold_test() {
  assert device_config.validate(
      DeviceConfig(
        ..defaults(),
        gnss_timeout_warm_s: 120,
        gnss_timeout_cold_s: 60,
      ),
    )
    == Error(
      "gnss_timeout_warm_s must be less than or equal to gnss_timeout_cold_s (120 > 60)",
    )
}

pub fn equal_values_are_allowed_everywhere_test() {
  let config =
    DeviceConfig(
      ..defaults(),
      live_interval_s: 300,
      normal_interval_s: 300,
      eco_interval_s: 300,
      stationary_max_interval_s: 300,
      gnss_timeout_warm_s: 90,
      gnss_timeout_cold_s: 90,
    )
  assert device_config.validate(config) == Ok(config)
}

/// A hand-written port of `DeviceConfig::validate` from
/// `firmware/crates/tracker-core/src/config.rs`, which folds the cross-field
/// rules into each field's lower bound.
///
/// This port and the grid below are an auxiliary check only: they cannot see
/// a change on the Rust side. The authoritative cross-language parity check
/// is `protocol/vectors/device_config.json`, which both
/// `test/pet_tracker/protocol_vectors_test.gleam` and the firmware's
/// `cargo test` read.
fn firmware_accepts(config: DeviceConfig) -> Bool {
  let check = fn(value, min, max) { value >= min && value <= max }
  check(config.live_interval_s, 15, 300)
  && check(config.normal_interval_s, int.max(60, config.live_interval_s), 3600)
  && check(config.eco_interval_s, int.max(300, config.normal_interval_s), 7200)
  && check(
    config.stationary_max_interval_s,
    int.max(60, config.normal_interval_s),
    7200,
  )
  && check(config.stationary_radius_m, 5, 500)
  && check(config.gnss_timeout_warm_s, 10, 300)
  && check(
    config.gnss_timeout_cold_s,
    int.max(10, config.gnss_timeout_warm_s),
    300,
  )
  && check(config.max_batches_per_wake, 1, 32)
}

pub fn accepts_exactly_what_the_firmware_accepts_test() {
  // 45,360 configurations: every static bound +/- 1, plus values on both
  // sides of each other. Auxiliary to the shared protocol vectors (see
  // `firmware_accepts`).
  let lives = [14, 15, 90, 120, 300, 301]
  let normals = [59, 60, 90, 120, 300, 3600, 3601]
  let ecos = [299, 300, 1200, 7200, 7201]
  let stationaries = [59, 60, 299, 300, 1200, 7201]
  let timeouts = [9, 10, 60, 120, 300, 301]
  let configs = {
    use live <- list.flat_map(lives)
    use normal <- list.flat_map(normals)
    use eco <- list.flat_map(ecos)
    use stationary <- list.flat_map(stationaries)
    use warm <- list.flat_map(timeouts)
    use cold <- list.map(timeouts)
    DeviceConfig(
      ..defaults(),
      live_interval_s: live,
      normal_interval_s: normal,
      eco_interval_s: eco,
      stationary_max_interval_s: stationary,
      gnss_timeout_warm_s: warm,
      gnss_timeout_cold_s: cold,
    )
  }
  let mismatches =
    list.filter(configs, fn(config) {
      result.is_ok(device_config.validate(config)) != firmware_accepts(config)
    })
  assert mismatches == []
  // The grid exercises both outcomes.
  assert list.any(configs, firmware_accepts)
  assert !list.all(configs, firmware_accepts)
}

// Patches -----------------------------------------------------------------------

pub fn patch_decoder_partial_test() {
  assert json.parse(
      "{\"tracking_mode\": \"live\", \"live_interval_s\": 20}",
      device_config.patch_decoder(),
    )
    == Ok(PatchRequest(
      fields: ["live_interval_s", "tracking_mode"],
      tracking_mode: Some("live"),
      normal_interval_s: None,
      live_interval_s: Some(20),
      eco_interval_s: None,
      stationary_max_interval_s: None,
      stationary_radius_m: None,
      gnss_timeout_warm_s: None,
      gnss_timeout_cold_s: None,
      max_batches_per_wake: None,
    ))
}

pub fn patch_decoder_rejects_wrong_types_test() {
  let assert Error(json.UnableToDecode([
    decode.DecodeError(
      expected: "Int",
      found: "String",
      path: ["normal_interval_s"],
    ),
    ..
  ])) =
    json.parse(
      "{\"normal_interval_s\": \"300\"}",
      device_config.patch_decoder(),
    )
  let assert Error(json.UnableToDecode([
    decode.DecodeError(
      expected: "Int",
      found: "Float",
      path: ["max_batches_per_wake"],
    ),
    ..
  ])) =
    json.parse("{\"max_batches_per_wake\": 4.5}", device_config.patch_decoder())
  let assert Error(json.UnableToDecode([
    decode.DecodeError(
      expected: "String",
      found: "Int",
      path: ["tracking_mode"],
    ),
    ..
  ])) = json.parse("{\"tracking_mode\": 1}", device_config.patch_decoder())
}

pub fn patch_decoder_rejects_null_test() {
  let assert Error(json.UnableToDecode([
    decode.DecodeError(found: "Nil", path: ["live_interval_s"], ..),
    ..
  ])) = json.parse("{\"live_interval_s\": null}", device_config.patch_decoder())
}

pub fn patch_decoder_requires_an_object_test() {
  let assert Error(json.UnableToDecode([decode.DecodeError(path: [], ..), ..])) =
    json.parse("[1, 2]", device_config.patch_decoder())
}

fn parse_patch(body: String) -> Result(device_config.ConfigPatch, String) {
  let assert Ok(request) = json.parse(body, device_config.patch_decoder())
  device_config.validate_patch(request)
}

pub fn validate_patch_parses_tracking_mode_test() {
  assert parse_patch("{\"tracking_mode\": \"eco\"}")
    == Ok(ConfigPatch(..empty_patch(), tracking_mode: Some(Eco)))
  assert parse_patch("{\"tracking_mode\": \"LIVE\"}")
    == Error("tracking_mode must be one of: normal, live, eco")
  assert parse_patch("{\"tracking_mode\": \"\"}")
    == Error("tracking_mode must be one of: normal, live, eco")
}

pub fn validate_patch_rejects_unknown_fields_test() {
  assert parse_patch("{\"tracking_mode\": \"live\", \"interval\": 5}")
    == Error(
      "Unknown field: interval (allowed: tracking_mode, normal_interval_s, live_interval_s, eco_interval_s, stationary_max_interval_s, stationary_radius_m, gnss_timeout_warm_s, gnss_timeout_cold_s, max_batches_per_wake)",
    )
}

pub fn validate_patch_requires_an_editable_field_test() {
  let expected =
    Error(
      "Request body must include at least one of: tracking_mode, normal_interval_s, live_interval_s, eco_interval_s, stationary_max_interval_s, stationary_radius_m, gnss_timeout_warm_s, gnss_timeout_cold_s, max_batches_per_wake",
    )
  assert parse_patch("{}") == expected
  // Read-only fields alone change nothing.
  assert parse_patch("{\"config_version\": 7}") == expected
}

pub fn validate_patch_ignores_read_only_fields_test() {
  // A client may send back the whole configuration it fetched.
  let body =
    json.to_string(device_config.to_json(
      DeviceConfig(..defaults(), tracking_mode: Live, config_version: 42),
    ))
  let assert Ok(patch) = parse_patch(body)
  assert patch.tracking_mode == Some(Live)
  assert patch.normal_interval_s == Some(300)
  let assert Ok(merged) = device_config.apply_patch(defaults(), patch)
  // The version in the body is ignored: the database bumps it.
  assert merged.config_version == 1
  assert merged.tracking_mode == Live
}

pub fn apply_patch_merges_onto_current_test() {
  let current =
    DeviceConfig(..defaults(), config_version: 5, normal_interval_s: 600)
  let assert Ok(merged) =
    device_config.apply_patch(
      current,
      ConfigPatch(..empty_patch(), tracking_mode: Some(Live)),
    )
  assert merged == DeviceConfig(..current, tracking_mode: Live)

  let assert Ok(merged) =
    device_config.apply_patch(
      current,
      ConfigPatch(
        ..empty_patch(),
        live_interval_s: Some(60),
        max_batches_per_wake: Some(32),
      ),
    )
  assert merged
    == DeviceConfig(..current, live_interval_s: 60, max_batches_per_wake: 32)
}

pub fn apply_patch_validates_the_merged_result_test() {
  // Valid on its own, but not against the stored normal interval (300).
  assert device_config.apply_patch(
      defaults(),
      ConfigPatch(..empty_patch(), stationary_max_interval_s: Some(200)),
    )
    == Error(
      "normal_interval_s must be less than or equal to stationary_max_interval_s (300 > 200)",
    )
  assert device_config.apply_patch(
      defaults(),
      ConfigPatch(
        ..empty_patch(),
        live_interval_s: Some(300),
        normal_interval_s: Some(120),
      ),
    )
    == Error(
      "live_interval_s must be less than or equal to normal_interval_s (300 > 120)",
    )
  assert device_config.apply_patch(
      defaults(),
      ConfigPatch(..empty_patch(), eco_interval_s: Some(200)),
    )
    == Error("eco_interval_s must be between 300 and 7200")
  // Moving both ends of a rule together is fine.
  let assert Ok(_) =
    device_config.apply_patch(
      defaults(),
      ConfigPatch(
        ..empty_patch(),
        live_interval_s: Some(300),
        normal_interval_s: Some(300),
      ),
    )
}

// JSON --------------------------------------------------------------------------

pub fn to_json_shape_test() {
  assert json.to_string(device_config.to_json(defaults()))
    == "{\"device_id\":\"0f8fad5b-d9cb-469f-a165-70867728950e\",\"config_version\":1,\"tracking_mode\":\"normal\",\"normal_interval_s\":300,\"live_interval_s\":30,\"eco_interval_s\":900,\"stationary_max_interval_s\":1800,\"stationary_radius_m\":25,\"gnss_timeout_warm_s\":45,\"gnss_timeout_cold_s\":90,\"max_batches_per_wake\":8}"
}

pub fn json_round_trip_test() {
  [Normal, Live, Eco]
  |> list.each(fn(mode) {
    let config =
      DeviceConfig(
        ..defaults(),
        tracking_mode: mode,
        config_version: 9,
        stationary_radius_m: 50,
      )
    assert json.parse(
        json.to_string(device_config.to_json(config)),
        device_config.decoder(),
      )
      == Ok(config)
  })
}

pub fn mode_strings_test() {
  assert list.map([Normal, Live, Eco], device_config.mode_to_string)
    == ["normal", "live", "eco"]
  assert device_config.mode_from_string("live") == Ok(Live)
  let assert Error(_) = device_config.mode_from_string("lost")
  let assert Error(_) = json.parse("\"lost\"", device_config.mode_decoder())
}
