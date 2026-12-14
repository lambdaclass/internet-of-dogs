//// Remote collar configuration: the backend-tunable part of the firmware's
//// behaviour, mirroring `DeviceConfig` in
//// `firmware/crates/tracker-core/src/config.rs`.
////
//// The backend stores one configuration per device. The dashboard edits it
//// with `PATCH /api/v1/devices/:id/config`, and every telemetry upload
//// response piggybacks the current version, so a collar picks up changes on
//// its next upload. Each accepted change bumps `config_version`; the collar
//// only applies a version strictly newer than the one it already runs.

import gleam/dynamic/decode.{type Decoder}
import gleam/int
import gleam/json.{type Json}
import gleam/option.{type Option, None, Some}
import gleam/result
import pet_tracker/domain/uuid.{type Uuid}
import pet_tracker/domain/validation

/// User-selected tracking mode. Battery protection on the collar may run a
/// more conservative mode than the one requested.
pub type TrackingMode {
  /// Duty-cycled tracking: periodic fixes and batched uploads.
  Normal
  /// Lost-pet mode: fix and report as often as the hardware allows.
  Live
  /// Maximum battery life: sparse fixes and infrequent uploads.
  Eco
}

pub type DeviceConfig {
  DeviceConfig(
    device_id: Uuid,
    /// Monotonic version, bumped by every accepted change.
    config_version: Int,
    tracking_mode: TrackingMode,
    /// Wake interval in `Normal` mode, seconds.
    normal_interval_s: Int,
    /// Wake interval in `Live` mode, seconds.
    live_interval_s: Int,
    /// Wake interval in `Eco` mode, seconds.
    eco_interval_s: Int,
    /// Ceiling of the stationary stretch of the `Normal` interval, seconds.
    stationary_max_interval_s: Int,
    /// A fix within this distance of the stationary anchor counts as "not
    /// moved", metres.
    stationary_radius_m: Int,
    /// GNSS timeout when a previous fix exists (warm/hot start), seconds.
    gnss_timeout_warm_s: Int,
    /// GNSS timeout without a previous fix (cold start), seconds.
    gnss_timeout_cold_s: Int,
    /// Upload requests the collar may make per wake.
    max_batches_per_wake: Int,
  )
}

// Bounds ----------------------------------------------------------------------
//
// Inclusive `#(min, max)` bounds, identical to `tracker-core::config::bounds`
// and to the CHECK constraints of migration 003.

pub const normal_interval_s_bounds = #(60, 3600)

pub const live_interval_s_bounds = #(15, 300)

pub const eco_interval_s_bounds = #(300, 7200)

pub const stationary_max_interval_s_bounds = #(60, 7200)

pub const stationary_radius_m_bounds = #(5, 500)

pub const gnss_timeout_warm_s_bounds = #(10, 300)

pub const gnss_timeout_cold_s_bounds = #(10, 300)

pub const max_batches_per_wake_bounds = #(1, 32)

/// The fields `PATCH /api/v1/devices/:id/config` may change.
pub const editable_fields = [
  "tracking_mode", "normal_interval_s", "live_interval_s", "eco_interval_s",
  "stationary_max_interval_s", "stationary_radius_m", "gnss_timeout_warm_s",
  "gnss_timeout_cold_s", "max_batches_per_wake",
]

/// Fields of the `DeviceConfig` JSON that a patch may echo back but never
/// changes.
pub const read_only_fields = ["device_id", "config_version"]

/// Factory defaults, matching `DeviceConfig::DEFAULT` in tracker-core and the
/// column defaults of migration 003. The backend starts at version 1, so the
/// first configuration a collar receives is newer than its unprovisioned
/// version 0.
pub fn default(device_id: Uuid) -> DeviceConfig {
  DeviceConfig(
    device_id:,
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
}

// Validation ------------------------------------------------------------------

/// Check every static bound, then the cross-field rules:
///
/// - `live_interval_s <= normal_interval_s <= eco_interval_s`
/// - `normal_interval_s <= stationary_max_interval_s`
/// - `gnss_timeout_warm_s <= gnss_timeout_cold_s`
///
/// This accepts exactly the configurations `DeviceConfig::validate` in
/// tracker-core accepts. The firmware folds the cross-field rules into the
/// bounds; here they are reported separately so API clients get a clearer
/// message. Only the first violation is reported.
pub fn validate(config: DeviceConfig) -> Result(DeviceConfig, String) {
  use _ <- result.try(in_bounds(
    config.normal_interval_s,
    "normal_interval_s",
    normal_interval_s_bounds,
  ))
  use _ <- result.try(in_bounds(
    config.live_interval_s,
    "live_interval_s",
    live_interval_s_bounds,
  ))
  use _ <- result.try(in_bounds(
    config.eco_interval_s,
    "eco_interval_s",
    eco_interval_s_bounds,
  ))
  use _ <- result.try(in_bounds(
    config.stationary_max_interval_s,
    "stationary_max_interval_s",
    stationary_max_interval_s_bounds,
  ))
  use _ <- result.try(in_bounds(
    config.stationary_radius_m,
    "stationary_radius_m",
    stationary_radius_m_bounds,
  ))
  use _ <- result.try(in_bounds(
    config.gnss_timeout_warm_s,
    "gnss_timeout_warm_s",
    gnss_timeout_warm_s_bounds,
  ))
  use _ <- result.try(in_bounds(
    config.gnss_timeout_cold_s,
    "gnss_timeout_cold_s",
    gnss_timeout_cold_s_bounds,
  ))
  use _ <- result.try(in_bounds(
    config.max_batches_per_wake,
    "max_batches_per_wake",
    max_batches_per_wake_bounds,
  ))
  use _ <- result.try(
    at_most(#("live_interval_s", config.live_interval_s), #(
      "normal_interval_s",
      config.normal_interval_s,
    )),
  )
  use _ <- result.try(
    at_most(#("normal_interval_s", config.normal_interval_s), #(
      "eco_interval_s",
      config.eco_interval_s,
    )),
  )
  use _ <- result.try(
    at_most(#("normal_interval_s", config.normal_interval_s), #(
      "stationary_max_interval_s",
      config.stationary_max_interval_s,
    )),
  )
  use _ <- result.try(
    at_most(#("gnss_timeout_warm_s", config.gnss_timeout_warm_s), #(
      "gnss_timeout_cold_s",
      config.gnss_timeout_cold_s,
    )),
  )
  Ok(config)
}

fn in_bounds(
  value: Int,
  field: String,
  bounds: #(Int, Int),
) -> Result(Int, String) {
  validation.int_in_range(value, field, bounds.0, bounds.1)
}

fn at_most(lower: #(String, Int), upper: #(String, Int)) -> Result(Nil, String) {
  case lower.1 <= upper.1 {
    True -> Ok(Nil)
    False ->
      Error(
        lower.0
        <> " must be less than or equal to "
        <> upper.0
        <> " ("
        <> int.to_string(lower.1)
        <> " > "
        <> int.to_string(upper.1)
        <> ")",
      )
  }
}

// Partial updates -------------------------------------------------------------

/// The raw body of a `PATCH /api/v1/devices/:id/config` request. `fields`
/// lists every key of the JSON object, so unknown keys can be rejected.
pub type PatchRequest {
  PatchRequest(
    fields: List(String),
    tracking_mode: Option(String),
    normal_interval_s: Option(Int),
    live_interval_s: Option(Int),
    eco_interval_s: Option(Int),
    stationary_max_interval_s: Option(Int),
    stationary_radius_m: Option(Int),
    gnss_timeout_warm_s: Option(Int),
    gnss_timeout_cold_s: Option(Int),
    max_batches_per_wake: Option(Int),
  )
}

/// A validated partial update: `None` keeps the current value.
pub type ConfigPatch {
  ConfigPatch(
    tracking_mode: Option(TrackingMode),
    normal_interval_s: Option(Int),
    live_interval_s: Option(Int),
    eco_interval_s: Option(Int),
    stationary_max_interval_s: Option(Int),
    stationary_radius_m: Option(Int),
    gnss_timeout_warm_s: Option(Int),
    gnss_timeout_cold_s: Option(Int),
    max_batches_per_wake: Option(Int),
  )
}

/// Decode a patch body. A field that is present must have the right type;
/// `null` is rejected because no configuration field is nullable.
pub fn patch_decoder() -> Decoder(PatchRequest) {
  use fields <- decode.then(validation.object_keys())
  use tracking_mode <- validation.present_field("tracking_mode", decode.string)
  use normal_interval_s <- validation.present_field(
    "normal_interval_s",
    decode.int,
  )
  use live_interval_s <- validation.present_field("live_interval_s", decode.int)
  use eco_interval_s <- validation.present_field("eco_interval_s", decode.int)
  use stationary_max_interval_s <- validation.present_field(
    "stationary_max_interval_s",
    decode.int,
  )
  use stationary_radius_m <- validation.present_field(
    "stationary_radius_m",
    decode.int,
  )
  use gnss_timeout_warm_s <- validation.present_field(
    "gnss_timeout_warm_s",
    decode.int,
  )
  use gnss_timeout_cold_s <- validation.present_field(
    "gnss_timeout_cold_s",
    decode.int,
  )
  use max_batches_per_wake <- validation.present_field(
    "max_batches_per_wake",
    decode.int,
  )
  decode.success(PatchRequest(
    fields:,
    tracking_mode:,
    normal_interval_s:,
    live_interval_s:,
    eco_interval_s:,
    stationary_max_interval_s:,
    stationary_radius_m:,
    gnss_timeout_warm_s:,
    gnss_timeout_cold_s:,
    max_batches_per_wake:,
  ))
}

/// Reject unknown keys and empty patches, and parse `tracking_mode`.
/// Read-only `DeviceConfig` fields (`device_id`, `config_version`) are
/// ignored, so a client may send back a configuration it fetched earlier.
pub fn validate_patch(request: PatchRequest) -> Result(ConfigPatch, String) {
  use _ <- result.try(validation.check_patch_fields(
    request.fields,
    editable: editable_fields,
    read_only: read_only_fields,
  ))
  use tracking_mode <- result.try(case request.tracking_mode {
    None -> Ok(None)
    Some(raw) -> mode_from_string(raw) |> result.map(Some)
  })
  Ok(ConfigPatch(
    tracking_mode:,
    normal_interval_s: request.normal_interval_s,
    live_interval_s: request.live_interval_s,
    eco_interval_s: request.eco_interval_s,
    stationary_max_interval_s: request.stationary_max_interval_s,
    stationary_radius_m: request.stationary_radius_m,
    gnss_timeout_warm_s: request.gnss_timeout_warm_s,
    gnss_timeout_cold_s: request.gnss_timeout_cold_s,
    max_batches_per_wake: request.max_batches_per_wake,
  ))
}

/// Merge a patch onto the current configuration and validate the result.
/// The version is left alone: the database bumps it when it stores the
/// result.
pub fn apply_patch(
  current: DeviceConfig,
  patch: ConfigPatch,
) -> Result(DeviceConfig, String) {
  DeviceConfig(
    ..current,
    tracking_mode: option.unwrap(patch.tracking_mode, current.tracking_mode),
    normal_interval_s: option.unwrap(
      patch.normal_interval_s,
      current.normal_interval_s,
    ),
    live_interval_s: option.unwrap(
      patch.live_interval_s,
      current.live_interval_s,
    ),
    eco_interval_s: option.unwrap(patch.eco_interval_s, current.eco_interval_s),
    stationary_max_interval_s: option.unwrap(
      patch.stationary_max_interval_s,
      current.stationary_max_interval_s,
    ),
    stationary_radius_m: option.unwrap(
      patch.stationary_radius_m,
      current.stationary_radius_m,
    ),
    gnss_timeout_warm_s: option.unwrap(
      patch.gnss_timeout_warm_s,
      current.gnss_timeout_warm_s,
    ),
    gnss_timeout_cold_s: option.unwrap(
      patch.gnss_timeout_cold_s,
      current.gnss_timeout_cold_s,
    ),
    max_batches_per_wake: option.unwrap(
      patch.max_batches_per_wake,
      current.max_batches_per_wake,
    ),
  )
  |> validate
}

// Encoding --------------------------------------------------------------------

/// The value stored in `devices.tracking_mode` and sent over the API.
pub fn mode_to_string(mode: TrackingMode) -> String {
  case mode {
    Normal -> "normal"
    Live -> "live"
    Eco -> "eco"
  }
}

pub fn mode_from_string(value: String) -> Result(TrackingMode, String) {
  case value {
    "normal" -> Ok(Normal)
    "live" -> Ok(Live)
    "eco" -> Ok(Eco)
    _ -> Error("tracking_mode must be one of: normal, live, eco")
  }
}

pub fn to_json(config: DeviceConfig) -> Json {
  json.object([
    #("device_id", uuid.to_json(config.device_id)),
    #("config_version", json.int(config.config_version)),
    #("tracking_mode", json.string(mode_to_string(config.tracking_mode))),
    #("normal_interval_s", json.int(config.normal_interval_s)),
    #("live_interval_s", json.int(config.live_interval_s)),
    #("eco_interval_s", json.int(config.eco_interval_s)),
    #("stationary_max_interval_s", json.int(config.stationary_max_interval_s)),
    #("stationary_radius_m", json.int(config.stationary_radius_m)),
    #("gnss_timeout_warm_s", json.int(config.gnss_timeout_warm_s)),
    #("gnss_timeout_cold_s", json.int(config.gnss_timeout_cold_s)),
    #("max_batches_per_wake", json.int(config.max_batches_per_wake)),
  ])
}

/// Decode the `DeviceConfig` JSON produced by `to_json`.
pub fn decoder() -> Decoder(DeviceConfig) {
  use device_id <- decode.field("device_id", uuid.decoder())
  use config_version <- decode.field("config_version", decode.int)
  use tracking_mode <- decode.field("tracking_mode", mode_decoder())
  use normal_interval_s <- decode.field("normal_interval_s", decode.int)
  use live_interval_s <- decode.field("live_interval_s", decode.int)
  use eco_interval_s <- decode.field("eco_interval_s", decode.int)
  use stationary_max_interval_s <- decode.field(
    "stationary_max_interval_s",
    decode.int,
  )
  use stationary_radius_m <- decode.field("stationary_radius_m", decode.int)
  use gnss_timeout_warm_s <- decode.field("gnss_timeout_warm_s", decode.int)
  use gnss_timeout_cold_s <- decode.field("gnss_timeout_cold_s", decode.int)
  use max_batches_per_wake <- decode.field("max_batches_per_wake", decode.int)
  decode.success(DeviceConfig(
    device_id:,
    config_version:,
    tracking_mode:,
    normal_interval_s:,
    live_interval_s:,
    eco_interval_s:,
    stationary_max_interval_s:,
    stationary_radius_m:,
    gnss_timeout_warm_s:,
    gnss_timeout_cold_s:,
    max_batches_per_wake:,
  ))
}

/// Decode a tracking mode string, as stored in the database or sent in JSON.
pub fn mode_decoder() -> Decoder(TrackingMode) {
  use raw <- decode.then(decode.string)
  case mode_from_string(raw) {
    Ok(mode) -> decode.success(mode)
    Error(_) -> decode.failure(Normal, "TrackingMode")
  }
}
