# Internet of Dogs collar-backend protocol

This directory is the single source of truth for the wire contract between the
collar firmware (`firmware/`, Rust) and the backend (`backend/`, Elixir). It
holds this specification and the golden test vectors in
[`vectors/`](vectors/).

Protocol version: the one on `main`. There is no version negotiation yet; a
change to this contract changes the vectors, and both test suites must pass
against the new vectors in the same pull request.

## 1. Authority and enforcement

- The vectors in `vectors/*.json` are authoritative. This README explains
  them; where the two disagree, the vectors win and this README is the bug.
- Both implementations read the **same files** in their test suites, so
  neither side can change a constant, bound, threshold, field format, or
  status mapping alone without failing CI:

  | Suite | Command | CI job | Test files |
  | --- | --- | --- | --- |
  | Firmware | `cargo test --workspace` (run by `firmware/scripts/check-host.sh`) | `firmware-host` | `firmware/crates/tracker-core/tests/protocol_vectors.rs`, `firmware/crates/sim7080g/tests/protocol_vectors.rs` |
  | Backend | `mix test` (the `test` stage of `backend/Dockerfile`, built from the repository root) | `backend-unit` | `backend/test/internet_of_dogs/protocol_vectors_test.exs` |

- Requests flow one way: the firmware **encodes** each request vector and
  must produce the expected bytes exactly; the backend **decodes and
  validates** the same bytes and must obtain the listed values. Responses
  flow the other way: the backend must agree that each response's `config`
  is what it emits (byte for byte where marked canonical), and the firmware
  must extract and parse it to the listed `DeviceConfig`.
- Both test suites fail closed: a missing, unreadable, or structurally
  different vector file fails the suite.
- What the vectors do **not** prove: behavior against a live database
  (deduplication, geofences, transactions) is covered by `backend-e2e` and
  `host-sim e2e`, not here; the at-least-once delivery argument is not
  model-checked (ROADMAP V5).

## 2. Endpoints and collar authentication

| Method and path | Caller | Body | Success |
| --- | --- | --- | --- |
| `POST /api/v1/telemetry` | collar | one point plus `device_id` and an optional `cell` (sections 3.1, 3.3) | `201` (section 4) |
| `POST /api/v1/telemetry/batch` | collar | `{"device_id", "points"}` and an optional `cell` (sections 3.2, 3.3) | `201` (section 4) |
| `GET /api/v1/devices/:id/config` | dashboard | none | `200`, a `DeviceConfig` object (section 6) |
| `PATCH /api/v1/devices/:id/config` | dashboard | partial `DeviceConfig` | `200`, the new `DeviceConfig`, `config_version` bumped |

The collar never calls the two config endpoints: it receives its
configuration piggybacked on every telemetry answer (section 4). The
dashboard endpoints need an owner session.

Requests must send `Content-Type: application/json` (`415` otherwise) and a
body within the server's limit (`413` otherwise; the backend's limit is
8,000,000 bytes, far above the firmware's 960 B).

Collar authentication applies to both telemetry endpoints:

- The token is sent as `Authorization: Bearer <token>` (scheme
  case-insensitive, token trimmed) or, when there is no bearer token, as
  `X-Device-Token: <token>`. The firmware sends the bearer form.
- Tokens are `ptk_` followed by 64 lowercase hex characters (32 random
  bytes). The backend stores only their SHA-256 and compares digests in
  constant time.
- The device is looked up **before** the token is checked:

  | Device | Token | Status |
  | --- | --- | --- |
  | does not exist | any | `404` |
  | has a token | missing | `401`, with `WWW-Authenticate: Bearer` |
  | has a token | wrong | `403` |
  | has a token | correct | accepted |
  | has none (registered before collar tokens existed, never rotated) | any | `401`, with `WWW-Authenticate: Bearer` |

Uploads are rate limited per token (or per device, for a request without
one): over the limit the answer is `429` with `Retry-After` in seconds. The
limit is far above what a collar sends
([backend/README.md](../backend/README.md#rate-limits)).

## 3. Telemetry requests

### 3.1 Single telemetry request

`POST /api/v1/telemetry`. One JSON object. The firmware writes the keys in
this order, without whitespace:

| Key | JSON type | Required | Firmware source | Backend rule |
| --- | --- | --- | --- | --- |
| `device_id` | string | yes | `format_uuid`, canonical lowercase `8-4-4-4-12` | must parse as a UUID (either case) |
| `recorded_at` | string | backend: no; firmware: always sent | `YYYY-MM-DDTHH:MM:SSZ` (UTC, whole seconds) | RFC 3339 with `Z` or a numeric offset; at most `max_clock_skew_minutes` = 5 ahead of the server clock (exactly 5 min ahead is accepted) |
| `latitude` | number | yes | microdegrees, exactly 6 decimals | `-90 <= latitude <= 90` |
| `longitude` | number | yes | microdegrees, exactly 6 decimals | `-180 <= longitude <= 180` |
| `altitude_m` | number | no | metres, at most 2 decimals | any finite number |
| `accuracy_m` | number | no | metres, at most 2 decimals | `>= 0` |
| `speed_mps` | number | no | m/s, at most 2 decimals | `>= 0` |
| `battery_pct` | integer | no | `BatteryPercent` | `0..=100` |
| `signal_rssi` | integer | no | dBm, `i16` | `-32768..=32767` (PostgreSQL `SMALLINT`) |
| `cell` | object | no | the serving cell of the attach, last in the object | section 3.3 |

Formatting rules (the firmware's, checked byte for byte by the vectors):

- **Coordinates** have exactly 6 decimals: `-34.603700`, `0.000000` (never
  `-0.000000`), `-180.000000`.
- **Measurements** are rounded to 2 decimals, half away from zero, then
  trailing zeros are trimmed but one decimal is always kept: `25.5`, `4.0`,
  `1.25`, `-0.07`, `2.345 -> 2.35`. A value that rounds to zero is written
  `0.0`, never `-0.0`. A measurement whose magnitude is `>= 10^7` is omitted
  rather than sent, so one corrupt reading cannot wedge the queue.
- **Optional fields**: the firmware omits every absent optional field and
  never writes `null`. The backend accepts an absent field and an explicit
  `null` identically. A `recorded_at` that is absent or `null` means "stamp
  with the server clock".
- **Integers** must be JSON integers: `battery_pct: 50.5` is rejected at
  decode time. Numbers may use integer or decimal notation for the float
  fields (`150` and `150.0` are equal).

Rejections are `400`, either while decoding (wrong JSON type, missing
required field) or while validating (range, UUID, timestamp). The vectors
record which stage rejects each invalid request.

### 3.2 Batch telemetry request

`POST /api/v1/telemetry/batch`. The device is named once, in an envelope:

```text
{"device_id":"<uuid>","points":[{"recorded_at":...,"latitude":...},...]}
{"device_id":"<uuid>","points":[...],"cell":{"rat":...,"mcc":...,...}}
```

- Each element of `points` has the per-point fields of section 3.1, without
  `device_id` and `cell`, with the same formatting rules. A batch carries at
  most one `cell`, in the envelope after `points` (section 3.3); a `cell`
  inside a point is an unknown key and is ignored.
- A bare JSON array (the shape the firmware's batch encoder produced before
  PR #13) is not a batch body and is rejected with `400`.
- **Size, backend:** `1..=100` points (`telemetry_batch.max_points`). An
  empty `points` array is `400`; the firmware refuses to encode one
  (`ModemError::InvalidArgument("fixes")`).
- **Size, firmware:** a body is at most `SAFE_BATCH_BODY_BYTES` = 960 B. The
  envelope costs `BATCH_ENVELOPE_LEN` = 64 B. A point is between 79 B (no
  optional field, single-digit coordinates) and 195 B (every field at its
  widest), so a body without a `cell` always fits `GUARANTEED_BATCH_FIXES` = 4
  points and at most `MAX_BATCH_FIXES` = 11 (section 3.3 for a body with one). The encoder packs as many queued fixes as fit,
  oldest first, and reports the count; the collar pops exactly the fixes the
  backend acknowledged.
- **All or nothing:** the whole batch is validated before anything is
  stored. One invalid point rejects the batch with `400` and an error naming
  its zero-based index (`points[1]: ...`); the firmware then isolates the bad
  fix by re-sending one fix at a time and drops it.
- **Order:** points are evaluated oldest first. The backend stamps points
  without `recorded_at` with its clock, 1 us apart in request order, and sorts
  stably by `recorded_at`, so points with equal timestamps keep their input
  order.
- **Duplicates:** a point whose `(device_id, recorded_at)` the backend
  already holds is skipped individually and counted in `duplicates`; the
  rest are stored. Within one batch, the first of several points with the
  same `recorded_at` wins.

### 3.3 Serving cell and neighbors (`cell`)

Both requests may carry one top-level `cell` object: the LTE cell the collar
was attached to when it uploaded, and the neighbor cells the modem reported.
It describes the **upload**, not a fix. The firmware writes the keys in this
order:

| Key | JSON type | Required | Bounds |
| --- | --- | --- | --- |
| `rat` | string | yes | `"lte_cat_m"`, `"nb_iot"`, `"lte"`, `"gsm"` (lowercase, exact) |
| `mcc` | integer | yes | `0..=999` |
| `mnc` | integer | yes | `0..=999` |
| `tac` | integer | yes | `0..=65535` |
| `cell_id` | integer | yes | `0..=268435455` (28-bit E-UTRAN cell identity) |
| `pci` | integer | no | `0..=503` |
| `earfcn` | integer | no | `0..=262143` |
| `rsrp` | integer | no | `-156..=-40` (dBm) |
| `rsrq` | integer | no | `-34..=3` (dB) |
| `rssi` | integer | no | `-120..=-20` (dBm) |
| `sinr` | integer | no | `-30..=40` (dB) |
| `neighbors` | array | no | `0..=6` objects, below |

Each element of `neighbors`:

| Key | JSON type | Required | Bounds |
| --- | --- | --- | --- |
| `earfcn` | integer | yes | `0..=262143` |
| `pci` | integer | yes | `0..=503` |
| `rsrp`, `rsrq`, `rssi`, `sinr` | integer | no | as for the serving cell |

- **Absent and `null`** are the same to the backend, for `cell`, for every
  optional field and for `neighbors` (where `[]` is the same too). The
  firmware never writes `null`: it omits `cell` when it has none, every
  optional field it does not know, and `neighbors` when it is empty.
- **Integers only.** `tac` and `cell_id` are decimal JSON integers, whatever
  base the modem prints them in. `mnc` is a number too, so a leading zero is
  lost: `07` is `7`.
- **Rejections** are `400` like any other invalid request, with an error that
  starts with `cell: ` when validation fails (`cell: neighbors[1]: ...` for a
  neighbor, zero-based). A bad `cell` rejects the whole request, and the
  firmware answers a `400` by dropping fixes, so the firmware's encoder checks
  these bounds itself: an optional value out of range is left out, and a cell
  whose identity is out of range is not sent.
- **Budget, firmware:** `cell` shares the 960 B of `SAFE_BATCH_BODY_BYTES`.
  Its bytes are reserved before the fixes are packed, so a batch with a `cell`
  may carry fewer fixes than one without. At least one fix always comes first:
  if the oldest fix would not fit next to the cell, trailing neighbors are
  dropped, and `cell` is omitted only if the fix does not fit next to the
  serving cell alone. In a 960 B body this never happens: the widest `cell` is
  601 B (`firmware_max_cell_json_len`) and leaves room for the widest fix.
- **Private.** The backend stores the cell with the newest point the request
  stored (nothing is stored when every point is a duplicate). A cell identity
  is a coarse location, so it is never part of an upload response (section 4
  is unchanged), a community endpoint, a WebSocket frame, a webhook or a push
  notification. Only the device's owner
  (`GET /api/v1/devices/:id/cells`) and an admin
  (`GET /api/v1/admin/devices/:id/cells` and `GET /api/v1/admin/cells`) can
  read it.
- **Compatibility:** a backend that predates `cell` ignores it as an unknown
  key and stores the points.

## 4. Upload responses and the piggybacked config

Every telemetry answer that acknowledges the upload carries the device's
current configuration as a **top-level `"config"` member, last in the
object**. Shapes (top-level keys in emission order):

| Endpoint | Status | Top-level keys |
| --- | --- | --- |
| single | `201` | `telemetry`, `geofence_status`, `alerts_triggered`, `config` |
| single | `409` (duplicate) | `error`, `config` |
| batch | `201` | `accepted`, `duplicates`, `telemetry`, `geofence_status`, `alerts_triggered`, `config` |
| batch | `409` (every point a duplicate) | `error`, `accepted` (`0`), `duplicates`, `config` |

- No response mentions the request's `cell` (section 3.3): the shapes are the
  same with and without one.
- `telemetry` echoes the stored row(s) (oldest first for batches),
  `geofence_status` is the newest stored point's zone status, and
  `alerts_triggered` lists every alert the upload raised.
- Because the echoed rows and alerts come **before** `"config"`, a batch
  answer is routinely several KiB. The firmware reads it in chunks
  (`AT+SHREAD`, at most `MAX_RESPONSE_SCAN_BYTES` = 16 KiB) through
  `ConfigExtractor`, a streaming JSON scanner that only takes the root
  object's `"config"` member. Text that merely looks like a config member
  (inside a string such as a zone name, or deeper in the document) is never
  taken.
- The `"config"` object is `device_config.to_json` (section 6): all 11
  fields, compact. The firmware parses it strictly (every field required
  exactly once, integer types and ranges checked, the result must pass
  `DeviceConfig::validate`) but **ignores unknown keys inside `"config"`**,
  so the backend may add fields without breaking deployed collars. The
  backend's decoder ignores them too.
- The firmware reads a body only for `2xx` and `409`; other answers carry no
  config. A config that cannot be extracted or parsed (missing, `null`, an
  array, duplicated, truncated, malformed, or invalid) is not applied and is
  recorded in `SessionStats::last_config_error`; the upload outcome itself is
  unaffected.

## 5. Status classification

The firmware maps every HTTP status to a `tracker_core::UploadOutcome`
(`UploadOutcome::from_http_status`), which decides what happens to the queued
fixes. This table is the one in `firmware/README.md` ("Wake cycle");
`vectors/status_outcomes.json` checks every row.

| Status | `UploadOutcome` | Acknowledges (pop the fixes)? | Firmware action |
| --- | --- | --- | --- |
| `200..=299` | `Accepted` | yes | pop, reset the backoff |
| `409` | `DuplicateAccepted` | yes | same as `Accepted` (idempotent re-upload after a lost acknowledgement) |
| `400`, `413`, `415`, `422` | `MalformedRejected` | no | isolate the bad fix one at a time, drop and count it; no backoff |
| `401`, `403`, `404`, `410` | `AuthOrDeviceRejected` | no | keep the data, back off 1 h (+/-15 %) |
| anything else, or no status (transport failure) | `TransientFailure` | no | keep the data, exponential backoff |

Statuses the backend emits on the telemetry endpoints:

| Backend result | Status | Firmware outcome |
| --- | --- | --- |
| stored | `201` | `Accepted` |
| every point a duplicate | `409` | `DuplicateAccepted` |
| malformed JSON, decode or validation error | `400` | `MalformedRejected` |
| body too large | `413` | `MalformedRejected` |
| wrong `Content-Type` | `415` | `MalformedRejected` |
| missing token, or a device that has none | `401` | `AuthOrDeviceRejected` |
| wrong token | `403` | `AuthOrDeviceRejected` |
| unknown device | `404` | `AuthOrDeviceRejected` |
| too many uploads this minute | `429` | `TransientFailure` |
| unexpected database failure | `500` | `TransientFailure` |

## 6. DeviceConfig

The backend-tunable part of the firmware's behavior. JSON fields, in the
backend's emission order:

| Field | JSON type | Default | Inclusive bounds | Cross-field rule |
| --- | --- | --- | --- | --- |
| `device_id` | string (UUID) | firmware: all zeros (unprovisioned) | | must equal the collar's own id to be applied |
| `config_version` | integer | firmware `0`, backend `1` | `u32` | an update must be strictly newer |
| `tracking_mode` | string | `"normal"` | `"normal"`, `"live"`, `"eco"` (lowercase, exact) | |
| `normal_interval_s` | integer | 300 | 60..=3600 | `live <= normal <= eco`, `normal <= stationary_max` |
| `live_interval_s` | integer | 30 | 15..=300 | `live <= normal` |
| `eco_interval_s` | integer | 900 | 300..=7200 | `normal <= eco` |
| `stationary_max_interval_s` | integer | 1800 | 60..=7200 | `normal <= stationary_max` |
| `stationary_radius_m` | integer | 25 | 5..=500 | |
| `gnss_timeout_warm_s` | integer | 75 | 10..=300 | `warm <= cold` |
| `gnss_timeout_cold_s` | integer | 90 | 10..=300 | `warm <= cold` |
| `max_batches_per_wake` | integer | 8 | 1..=32 | |

- The backend starts every device at `config_version` 1, so the first
  configuration a freshly provisioned collar (still at its default 0)
  receives is newer and is applied.
- The `gnss_timeout_warm_s` default was 45 until the first field walk
  ([docs/hardware-field-walk.md](../docs/hardware-field-walk.md)): after a
  deep sleep with the modem supply (`DC3`) off, the SIM7080G took about 33
  to 48 s to a fix, so 45 s cost whole wakes. It is 75 since. Devices the
  backend created earlier keep their stored value (migration `011` changes
  only the column default) until an owner patches it.
- A configuration is valid when every static bound and every cross-field
  rule holds. The firmware folds the cross-field rules into each field's
  lower bound (`DeviceConfig::validate`); the backend reports them
  separately for clearer API errors (`device_config.validate`). Both accept
  exactly the same set, which the vectors check at every bound and rule edge.
- The collar applies a received configuration only if it is valid **and**
  addressed to its own `device_id` **and** its `config_version` is strictly
  greater than the running one (`DeviceConfig::check_update`). An echo of
  the running version is ignored; other rejections are counted.
- Battery protection on the collar may run a more conservative mode than
  `tracking_mode` (Low turns Live into Normal; Critical forces Eco).

## 7. Battery tiers and battery alerts

Both sides derive a power-saving tier from `battery_pct` with the same
thresholds and hysteresis:

| Constant | Value | Meaning |
| --- | --- | --- |
| `critical_battery_pct` | 10 | at or below: `critical` |
| `low_battery_pct` | 20 | at or below: `low` |
| `critical_exit_pct` | 15 | `critical -> low` at or above |
| `low_exit_pct` | 25 | `low` or `critical` -> `normal` at or above |

- Getting worse is immediate and uses the entry thresholds; getting better
  requires crossing an exit threshold. From `normal`: `<= 10` is `critical`,
  `<= 20` is `low`. From `low`: `<= 10` is `critical`, `>= 25` is `normal`.
  From `critical`: `>= 25` is `normal`, `>= 15` is `low`.
- **Collar only:** while charging, the tier is always `normal`. The
  charging flag is not on the wire, so the backend never applies this rule;
  a charging collar leaves the low tiers on the backend once its reported
  charge crosses the exit threshold.
- **Backend alerts:** only worsening transitions raise an alert:
  `normal -> low` raises `low_battery`; `normal -> critical` and
  `low -> critical` raise `critical_battery`. Staying in a tier or
  recovering raises nothing, so a reading that wobbles around a threshold
  raises one alert per real entry.
- **Stale readings:** a point recorded before the point that last set the
  backend's tier (late, out-of-order delivery) leaves the tier alone and
  raises nothing; a point recorded at the same instant still counts. A point
  without `battery_pct` leaves the tier alone.
- The collar takes one last-gasp fix on the wake that enters `critical`, so
  the backend receives a point with `battery_pct <= 10` and can raise
  `critical_battery`.

## 8. Vector index

All files are pretty-printed JSON (2-space indent, pure ASCII). Strings that
hold JSON documents (`expected_json`, `request_json`, `response_json`) keep
exact bytes, key order, and escapes.

| File | Contents | Firmware checks (`cargo test`) | Backend checks (`mix test`) |
| --- | --- | --- | --- |
| [`telemetry_single.json`](vectors/telemetry_single.json) | constants; firmware-encoded single requests; `null`-equivalent requests; invalid requests; the same three groups with a `cell` | `SAFE_BATCH_BODY_BYTES`; `encode_telemetry_json` output equals `expected_json` byte for byte; the firmware cannot even construct the out-of-range fixes; the `cell` bounds; `encode_telemetry_json_with_cell` for the `cell_*` cases | `max_clock_skew_minutes`, range constants through `validate`; decodes and validates every `expected_json` to `expected_decoded`; `null` equals absent; every invalid request rejected at the recorded stage; the `cell` bounds, decoded cells, `null` cells and invalid cells |
| [`telemetry_batch.json`](vectors/telemetry_batch.json) | constants; firmware-encoded batches (1 point, 4 widest, 11 minimal, 12 minimal packed to 11, out of order, partial and only duplicates); `null` batches; invalid batches (including the bare array); batches with a `cell` (serving only, with neighbors, minimal, sharing the budget, widest), `null` and invalid cells | batch constants; the `cell` bounds and `firmware_max_cell_json_len`; `encode_telemetry_batch_json` returns `(expected_json.len(), expected_packed)` and the exact bytes, and so does `encode_telemetry_batch_json_with_cell` for the `cell_*` cases; empty input rejected | `max_points` (1, 100 accepted; 0, 101 rejected); decodes and validates every `expected_json` to `expected_decoded_points`; chronological order; `null` batches; every invalid batch rejected; the `cell` bounds, decoded cells, `null` cells and every invalid cell (with its error prefix) |
| [`upload_responses.json`](vectors/upload_responses.json) | `201`/`409` single and batch responses (one with a decoy `"config":{}` inside strings and a body over 1 KiB, one with an unknown config key); responses whose config must be refused | `ConfigExtractor` yields `expected_config` fed whole, in 7-byte and 1-byte chunks; outcome of `http_status`; every invalid response yields the exact `ConfigParseError` (whole, 5-byte and 1-byte chunks) | `config` decodes to `expected_config` and validates; canonical configs are byte-identical to `to_json` and last; top-level keys match the shape; invalid configs rejected by `decode` or `validate` |
| [`device_config.json`](vectors/device_config.json) | bounds; defaults; tracking modes; 32 static-bound cases (`min`, `max`, `min - 1`, `max + 1` of 8 fields) and every cross-field rule at equality and violated; update cases | `bounds::*`, `DeviceConfig::DEFAULT`, `validate()`, `check_update()`; `parse_device_config_json` for every case and mode | the 8 field bounds (`bounds`), `default`, mode helpers, `decode` + `validate` for every case, `to_json` round trip; the update rule against `validate` |
| [`battery_tiers.json`](vectors/battery_tiers.json) | thresholds; every transition from each tier at 0, 9, 10, 11, 14, 15, 19, 20, 21, 24, 25, 100; charging; chatter sequences; backend stale-reading decisions | the 4 constants; `classify_battery_tier_with_hysteresis` (and `classify_battery_tier` from `normal`) for transitions, charging and sequences | the 4 constants; `next_tier` and `decide` (tier and alert) for transitions and sequences; `decide` for the stale-reading cases |
| [`status_outcomes.json`](vectors/status_outcomes.json) | every row of the status table; every status the backend emits | `UploadOutcome::from_http_status` and `is_ack` for every row and every backend status | every backend status is a table row; the real response helpers (`Responses`, `JsonBody`) and `TelemetryController.ingest_error_response` produce `201`, `400`, `401` (with `WWW-Authenticate: Bearer`), `403`, `404`, `409`, `413`, `415`, `500` |

### Changing the protocol

1. Edit the vectors (and this README) first.
2. Make both implementations pass: `./firmware/scripts/check-host.sh` and
   `docker build -f backend/Dockerfile --target test .` from the repository
   root.
3. Keep old collars in mind: deployed firmware ignores unknown `config` keys
   but rejects a `config` that lacks a field or fails validation.
