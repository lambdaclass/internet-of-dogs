# Changelog

All notable changes to this project are documented in this file.

The format follows [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/).
No version has been tagged yet. Releases will follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from the first tag
(`v1.0.0`, milestone H3 in [ROADMAP.md](ROADMAP.md)).

Only work merged on `main` appears here. Open PRs and planned milestones are
tracked in [ROADMAP.md](ROADMAP.md), together with the verification gaps that
bound every claim below. Each number below is either measured from the tree or
quoted from the PR that introduced it; the
[verification and size history](#verification-and-size-history) table says
which.

## [Unreleased]

Everything on `main` from `08fe8f9` to `c08073b` (2026-12-11 to 2026-12-15),
plus the V2 protocol entries from [#16] (merged since, as `b18b977`). [#17]
(power budget), [#19] (prototype enclosure, listed below as not yet merged)
and [#18] (M4 firmware) merged after that and are not fully synced here yet.
The V4 verification entries from [#23] land on `main` when that pull request
merges, and so do the V5 entries from [#TBD] (the TLA+ protocol model);
`#TBD` is replaced with that pull request's number once it is opened.

### Added

**Research and docs**

- Root [README.md](README.md): project vision, a responsibility-level
  architecture, open design questions, planned features, a phased roadmap,
  the MIT license statement, and positioning as a project-hosted backend with
  an open-source codebase (`ff741f9`, `2023189`, `eab237b`).
- Single-band (L1) GNSS power research: continuous 1 Hz tracking at about
  6-30 mW for wearable-class receivers versus 65-120 mW for older modules,
  real-world budget factors (A-GNSS, active antennas, buck versus LDO), and
  LiPo battery-life estimates ([#1]).
- [research/hardware-research.md](research/hardware-research.md): collar physical
  constraints; connectivity trade-offs (LTE-M/NB-IoT, LTE Cat-1 bis with the
  Latin America roaming caveat, LoRa/LoRaWAN, BLE/Wi-Fi as a companion radio);
  GNSS architectures; the two-mode duty-cycled power strategy; antenna,
  charging, and enclosure notes; Phase 2 dev-kit paths ([#3]).
- [ROADMAP.md](ROADMAP.md) and this changelog: a per-layer trust model and
  verification matrix, numbered verification gaps, five tracks of milestones
  (V, M, B, F, H) with acceptance criteria, cross-track dependencies, and
  measured-versus-quoted provenance for every number ([#9]).
- [research/COMPARISONS.md](research/COMPARISONS.md): pet-tracker against
  Tractive, Fi, PitPat, Whistle (service ended 2025-08-31), Garmin, and
  AirTag, with every row labelled by its basis (vendor claim, historical,
  datasheet, or target only); a three-year total cost of ownership; where
  commercial trackers win today; and the same-collar head-to-head field-trial
  protocol for H1 and H3. Linked from `hardware-research.md` ([#10]).
- [research/backend-and-database.md](research/backend-and-database.md): the
  workload profile; TimescaleDB + PostGIS compared with ClickHouse, QuestDB,
  InfluxDB v3, and VictoriaMetrics; the Gleam/BEAM runtime evaluation; how the
  `backend/` prototype validates the choice; open scaling and protocol
  questions ([#11]).
- [research/firmware-architecture.md](research/firmware-architecture.md):
  collar firmware constraints; decision records for the `esp-hal` +
  `esp-rtos` / Embassy `#![no_std]` stack, HTTPS (TLS 1.2) + JSON over the
  SIM7080G instead of MQTT, internal SPI NOR flash with `sequential-storage`
  instead of microSD, and the host-first workspace; the verified
  T-SIM7080G-S3 pins, rails, and safety invariants; the wake cycle and
  operating profiles; a field failure-modes matrix; and the verification
  strategy and remaining hardware gates. Summarized in a new "Firmware"
  subsection of the README's "Research" section and linked from
  [ROADMAP.md](ROADMAP.md) and [firmware/README.md](firmware/README.md)
  ([#15]).

**Firmware, Milestone M0** ([#4]; details in [firmware/README.md](firmware/README.md))

- A Rust workspace under `firmware/` for the LILYGO T-SIM7080G-S3 (ESP32-S3,
  SIM7080G, AXP2101). The four portable crates (`tracker-core`, `sim7080g`,
  `axp2101`, `storage`) are `#![no_std]` and allocation-free, with
  `unsafe_code = "forbid"` and the panic-family Clippy lints denied.
- `sim7080g`: an RF-exclusivity typestate (`PoweredOff`, `Idle`, `GnssActive`,
  `CellularActive`). A GNSS-to-cellular handover that skips `Idle` does not
  compile, which a `compile_fail` doctest enforces.
- `axp2101`: a register map; `ControllableRail` has no DC1 (ESP32-S3 core
  rail) variant; validated DC3 and LDO voltage types; a read-only async
  driver.
- `tracker-core`: `TrackingMode`, the `BatteryTier` policy, a validated
  `TelemetryFix` that mirrors `POST /api/v1/telemetry`, and async port traits.
  `storage`: a versioned record header and partition labels shared with
  `partitions.csv`.
- `tools/host-sim`, which exercises all four crates and validates
  [partitions.csv](firmware/boards/lilygo-t-sim7080g-s3/partitions.csv)
  (16 MiB flash, dual 3 MiB OTA app slots).
- Board crate: a pin and power-rail map in `src/board.rs` that is checked at
  compile time, plus an Embassy heartbeat on `esp-hal 1.2.3` and
  `esp-rtos 0.4.0`.
- A Dockerized Xtensa build pinned by digest to
  `espressif/idf-rust:esp32s3_1.95.0.0`, with
  [check-host.sh](firmware/scripts/check-host.sh) and `build-esp32s3.sh`.
- Verified on the host and by cross-compiling only. Not tested on physical
  ESP32-S3 hardware.

**Backend prototype** ([#2]; details in [backend/README.md](backend/README.md))

- A Gleam service on the BEAM (`mist`, `wisp`, `pog`, an OTP supervision tree)
  with PostgreSQL 17, TimescaleDB, and PostGIS
  (`timescale/timescaledb-ha:pg17-all`; [#2] reports `timescaledb 2.32.3` and
  `postgis 3.7.0`). A multi-stage Docker build with a non-root runtime; no
  local Gleam or Erlang needed.
- REST API for devices, circular safe zones (create, list, delete), telemetry
  ingestion, and latest position, history, and alerts.
- Telemetry ingestion in a single transaction: the device row is locked with
  `FOR NO KEY UPDATE`; a duplicate `(device_id, recorded_at)` returns `409`
  without re-evaluating geofences; distances use `ST_DWithin` and
  `ST_Distance` on `geography`; an out-of-order-safe geofence state machine
  emits `exited_safe_zone` and `entered_safe_zone` alerts.
- A supervised OTP PubSub actor that monitors its subscribers, and the
  WebSocket endpoints `/api/v1/ws` and `/api/v1/devices/:id/ws`, with an
  `Origin` check and `ping`/`pong`.
- A live map at `/`: Leaflet 1.9.4 pinned with SRI, OpenStreetMap tiles, a
  strict Content Security Policy, and no `innerHTML`.
- [scripts/simulate_collar.py](backend/scripts/simulate_collar.py), a collar
  simulator using only the Python standard library, with `--verify-ws`
  WebSocket checks.
- Prototype scope, as stated in [#2]: no authentication, CORS, rate limiting,
  or retention policies.

**CI and tooling** ([#5])

- [.github/workflows/ci.yml](.github/workflows/ci.yml) with three jobs that run
  on every PR to `main` and every push to it: `backend-unit` (the Dockerfile
  `test` stage: `gleam format --check`, `--warnings-as-errors`, `gleam test`),
  `backend-e2e` (Compose stack, migration checksum and schema checks,
  `simulate_collar.py --interval 0 --verify-ws`, and an API restart to confirm
  migrations are idempotent), and `firmware-host` (`check-host.sh`).
- A backend migration runner, `backend/src/pet_tracker/db/migrations.gleam`.
  It applies [priv/migrations/](backend/priv/migrations/) at startup, before
  the HTTP server listens, in one transaction under `pg_advisory_xact_lock`,
  and records a SHA-256 checksum per migration in `schema_migrations`. Edited
  or renamed applied migrations make startup fail. 43 new unit tests cover it.

**Firmware, Milestone M1** ([#6]; details in [firmware/README.md](firmware/README.md))

- `tracker-core`:
  - `DeviceConfig` with field bounds, cross-field invariants (live <= normal
    <= eco, normal <= stationary max, warm <= cold timeout), and monotonic
    `config_version` updates.
  - Battery tier hysteresis: Low is entered at <= 20 % and left at >= 25 %;
    Critical is entered at <= 10 % and left at >= 15 %.
  - HTTP status classification and a deterministic exponential backoff with
    +/-15 % jitter (120 s base, 1800 s cap, 3600 s after an auth rejection).
  - Ground distance and stationary duty cycling without `libm`.
  - A 59 B `RtcState` protected by CRC32, with a boot-loop breaker (3 panics
    within 120 s trigger a 900 s sleep).
  - The async `run_wake_cycle` controller over five ports.
- `storage`: compact versioned codecs (19-34 B per fix, 50 B per config); a
  `TelemetryQueue` that drops the oldest fixes when full and reports exact
  eviction counts, and a `ConfigStore`, both on `sequential-storage 8.0.2`;
  `SimNorFlash`, a NOR flash model with 4 KiB sectors, AND-only writes, and
  torn power cuts.
- `host-sim`: a 10-wake fault scenario covering a backend outage, a lost
  acknowledgement, a power cut during a flash write, `409` recovery, a
  malformed-fix drop, critical battery, the boot-loop breaker, and charger
  recovery.
- Board crate: on-target self-tests and one `run_wake_cycle` dry run on
  RAM-backed flash with stub radios (`src/self_test.rs`).
- Verified on the host and by cross-compiling only. Not tested on physical
  ESP32-S3 hardware. The firmware does not yet power the modem, acquire fixes,
  upload telemetry, write the SPI flash, or deep-sleep.

**Backend, Milestone B1** ([#7]; details in [backend/README.md](backend/README.md))

- Migration `003_device_config_auth_and_battery_alerts.sql`: a per-device
  `token_hash`; remote `DeviceConfig` columns (`tracking_mode`, the four
  intervals, `stationary_radius_m`, GNSS timeouts, `max_batches_per_wake`,
  `config_version`) with the `tracker-core` bounds and cross-field rules as
  `CHECK` constraints; `battery_tier` and `battery_tier_updated_at`;
  `low_battery` and `critical_battery` alert types; `alerts.acknowledged_at`.
- `POST /api/v1/telemetry/batch`: 1-100 points in one device-locked
  transaction, evaluated in chronological order. Partial duplicates return
  `201` with `accepted` and `duplicates` counts, all duplicates return `409`,
  and one malformed point rejects the whole batch with `400` naming
  `points[i]`. The body is `{"device_id": ..., "points": [...]}`, which the
  M2 firmware batch encoder did not produce; [#13] aligned it.
- Remote configuration: `GET` and `PATCH /api/v1/devices/:id/config` for the
  Eco, Normal, and Live modes and interval and timeout tuning. Each change
  bumps `config_version` and is broadcast as `config_updated` over
  WebSockets; every telemetry upload response carries the current config.
- Collar authentication: `POST /api/v1/devices` returns a 256-bit `ptk_`
  token once (`Cache-Control: no-store`); only its SHA-256 hash is stored, and
  it is compared in constant time. Collars send it as `Authorization: Bearer`
  or `X-Device-Token` (`401` when missing, `403` when wrong), and
  `POST /api/v1/devices/:id/rotate-token` replaces it. Devices without a
  stored token are accepted without one until rotated. Only the two telemetry
  endpoints check tokens; dashboard REST and WebSocket endpoints have no
  authentication (ROADMAP gap 8, milestone B2).
- Battery alerts with the `tracker-core` hysteresis: `low_battery` (entered
  at <= 20 %, left at >= 25 %) and `critical_battery` (entered at <= 10 %,
  left at >= 15 %).
- `PATCH /api/v1/devices/:id/safe-zones/:zone_id` and
  `POST /api/v1/devices/:id/alerts/:alert_id/ack`, broadcast as
  `safe_zone_updated` and `alert_acknowledged`.
- A 45,360-config test grid checks the backend `DeviceConfig` validator
  against a hand-written Gleam port of `tracker-core`'s
  `DeviceConfig::validate`, so it cannot detect a change on the Rust side
  (ROADMAP gap 2).

**Web app, Milestone F1** ([#7]; details in [backend/README.md](backend/README.md#live-map))

- The live map at `/` became an interactive PWA, split into modules
  (`app.js`, `api.js`, `dom.js`, `format.js`, `zone-editor.js`, `history.js`,
  `notify.js`) with a `manifest.webmanifest`.
- Device management: an Add Device dialog that shows the collar token once,
  with a ready-to-run simulator command; token rotation; deletion.
- An Eco, Normal, and Live mode switcher with advanced interval controls,
  synced over WebSockets.
- A safe-zone editor on the map: place by click or at the map center, drag
  the center, resize with a live radius slider; edit, pause, resume, and
  delete zones.
- History explorer: 1 h, 6 h, 24 h, 7 d, or a custom range; distance,
  duration, and speed; playback at 1x, 4x, or 10x on a timeline scrubber.
- Alerts with geofence and battery badges, `Ack` and `Ack all`; desktop
  notifications and an optional Web Audio chime; a mobile bottom-sheet
  layout.
- The strict CSP and DOM-only rendering are kept: [#7] reports no
  `innerHTML`, `outerHTML`, `insertAdjacentHTML`, `eval`, or inline handlers
  in `priv/static/`, checked by a grep, not by CI.
- Verified by 82 headless Chromium checks at 1440, 1280, and 390 px, run
  locally and reported in [#7]. They are not in CI (ROADMAP F2). There is no
  service worker, so no offline mode and no Web Push.

**Firmware, Milestone M2** ([#8]; details in [firmware/README.md](firmware/README.md))

- `sim7080g`:
  - An async AT/URC engine over `embedded-io-async` 0.7 and a `ModemControl`
    trait: fixed buffers, interleaved URC capture, `>` and `DOWNLOAD` data
    prompts, timeout draining, and line-overflow protection.
  - `recover_to_idle`, which escalates from a soft AT reset to a PWRKEY
    toggle to a hard power cycle.
  - A fixed-point `+CGNSINF` parser (microdegrees; UTC conversion that
    rejects dates before 2026; km/h to m/s; accuracy from HPA or HDOP x 5)
    and `acquire_fix`, which requires two consecutive qualifying fixes.
  - LTE-M/NB-IoT attach: `AT+CPIN?`, `AT+CNMP=38`, `AT+CMNB`, `AT+CEREG?`,
    `AT+CSQ`, `AT+CNCFG`, `AT+CNACT`.
  - HTTPS over TLS 1.2 with SNI through `AT+SH*`: CA certificate upload
    (`AT+CFS*`, `AT+CSSLCFG`), an unconditional `AT+SHDISC`, injection checks
    on URL, path, token, and filename, a redacted `Debug`, and the bearer
    token wiped from the command buffer on drop.
  - An allocation-free JSON encoder for `POST /api/v1/telemetry` within a
    960 B body budget, checked against `serde_json` and by property tests,
    plus `encode_telemetry_batch_json`, which packs up to four full fixes
    into a bare JSON array (not the envelope the B1 batch endpoint expects;
    [#13] switched it to that envelope).
  - `SimModem` (feature `sim`): a fault-injecting modem simulator on a
    virtual clock.
- `axp2101`:
  - A single guarded read-modify-write path: it can only address `Register`
    variants (there is none for DC1's voltage register, `0x82`), refuses to
    change the DC1 enable bit, rejects disabling BLDO1 before any I2C
    traffic, and skips no-op writes.
  - `battery_voltage_mv`, `disable_ts_pin_measure`,
    `enable_battery_voltage_measure`, `set_rail_enabled`, `set_dc3_voltage`,
    `set_ldo_voltage` (BLDO1 locked at 3300 mV), the `init_t_sim7080g_s3`
    bring-up sequence, and `SimPmu`.
- Board crate: a compile-time proof that esp-hal's async UART implements
  `sim7080g::Transport`; on-target self-tests for `+CGNSINF` to JSON, a full
  `Modem` duty cycle over `SimModem`, and AXP2101 bring-up over `SimPmu`. The
  physical PMU is still only read (now including the battery voltage).
- `host-sim`: driver demonstrations (`tools/host-sim/src/drivers.rs`).
- Verified on the host (also inside the pinned Rust 1.95 image, per [#8])
  and by cross-compiling only. Not tested on physical hardware or a cellular
  network. The firmware does not yet power the modem, write PMU registers or
  the SPI flash, upload telemetry, or deep-sleep.

**Firmware, Milestone M3 (code complete, host E2E verified; hardware bring-up pending)** ([#13]; details in [firmware/README.md](firmware/README.md))

- `tracker-core`:
  - `UplinkResponse::fixes_sent`: when a request carries only part of the
    batch, only those fixes are popped.
  - A last-gasp fix on the wake that enters the Critical battery tier, so the
    backend receives a point with `battery_pct <= 10` and raises
    `critical_battery`.
  - Allocation-free `parse_uuid` and `format_uuid`.
- `sim7080g`:
  - An encoder for the `POST /api/v1/telemetry/batch` body
    (`{"device_id", "points"}`) within the 960 B budget: at least 4
    worst-case points, about 5 typical fixes.
  - Chunked response streaming with `AT+SHREAD=<offset>,<len>` (512 B reads,
    at most 16 KiB scanned).
  - An allocation-free streaming `"config"` extractor and strict parser
    (`config_json`). Only the root-level `"config"` is taken, every field is
    required, and the result must pass `DeviceConfig::validate`.
  - `ModemSession` and `ModemSlot`: adapters that implement `PositionSource`
    and `TelemetryUplink` over the `Modem` typestate through a panic-free
    `RefCell::try_borrow_mut`. Two more `compile_fail` doctests (4 in
    `sim7080g` in total) check that the adapters preserve RF exclusivity.
- `tools/host-sim`:
  - A std-only HTTP client (`http_client`, `backend_api`).
  - A 19-wake `e2e` flow, run either against the live Dockerized backend
    (`--backend-url`) or against an in-process mock (`--mock`, run by
    `check-host.sh` and therefore by CI).
- Board crate (`boards/lilygo-t-sim7080g-s3`):
  - `esp-storage` and an MD5-checked `esp-bootloader-esp-idf` partition
    lookup back the real `TelemetryQueue` and `ConfigStore` (`src/flash.rs`).
  - Real `UART1`, PWRKEY, DTR, and `SharedPmu` (`embassy-sync` mutex) wiring
    (`src/modem_hw.rs`).
  - Optional build-time `PET_TRACKER_*` provisioning with token redaction
    (`src/provisioning.rs`).
  - In `src/main.rs`: the real `Axp2101::init_t_sim7080g_s3()`, the M3
    on-target self-tests, and a provisioned wake loop alongside a safe
    unprovisioned bench mode.
- Verified on the host, locally against the Dockerized backend
  (`host-sim e2e --backend-url`), and by a Docker Xtensa cross-compile only.
  Not yet run on physical ESP32-S3 hardware or a cellular network. There is
  no deep sleep and no RTC memory persistence yet (M4).

**Protocol, Milestone V2** ([#16]; details in [protocol/README.md](protocol/README.md))

- [protocol/README.md](protocol/README.md): the single collar-backend wire
  contract: authority and enforcement, endpoints and collar authentication,
  single and batch request formats (number formatting, optional fields,
  clock skew, batch size limits on both sides, all-or-nothing validation,
  ordering, duplicates), upload responses with the piggybacked `"config"`,
  the status to `UploadOutcome` table, `DeviceConfig` bounds and rules,
  battery tiers and alerts, and an index of the vectors.
- Six golden vector files in `protocol/vectors/` (pretty-printed, pure
  ASCII): `telemetry_single.json` (10 firmware-encoded requests, 3
  `null`-equivalent requests, 20 invalid requests), `telemetry_batch.json`
  (7 firmware-encoded batches, 2 `null` batches, 6 invalid batches including
  the pre-M3 bare array), `upload_responses.json` (6 responses, 11 refused
  configs), `device_config.json` (32 static-bound cases, 11 cross-field
  cases, 4 combined valid configs, 6 update cases), `battery_tiers.json` (36
  transitions, 18 charging cases, 3 chatter sequences, 5 backend
  stale-reading decisions), and `status_outcomes.json` (23 status rows, 9
  backend statuses).
- Firmware: `tracker-core/tests/protocol_vectors.rs` (11 tests) and
  `sim7080g/tests/protocol_vectors.rs` (11 tests). The firmware encodes every
  firmware-encoded request vector to the exact expected bytes, reads every
  response and config vector, and checks its bounds, defaults, battery tiers,
  and status table; `serde_json` became a `tracker-core` dev-dependency.
- Backend: `test/pet_tracker/protocol_vectors_test.gleam` (21 tests). The
  backend decodes and validates the firmware's bytes to the same values,
  agrees on every response's `config`, and checks its bounds, defaults,
  battery thresholds and alerts, and the status codes it emits against the
  same files.

**Hardware, dev-kit prototype enclosure** (not yet merged; details in [hardware/enclosure/prototype/README.md](hardware/enclosure/prototype/README.md))

- `hardware/enclosure/prototype/`: a parametric OpenSCAD draft
  (`pet-tracker-case.scad`), a two-part shell for the LILYGO T-SIM7080G-S3
  and an 18650 cell. Its parameters compute to a 117.4 x 39.4 x 45.9 mm
  outer envelope, with USB-C, collar-strap, and GNSS-window cutouts. Also a
  concept render (`concept-render.jpg`) and a README with the parameters,
  OpenSCAD export steps, and the CAD gaps to fix before a first print. The
  enclosure has not been printed or fit-checked on hardware, and the render
  is a concept image, not a printed unit. It is a bulky bench housing that
  comes before H2's custom PCB and IP67 enclosure, not the production
  design. Linked from the new "Prototype enclosure" subsection of
  [README.md](README.md#prototype-enclosure).

**Verification, Milestone V4** ([#23], not yet merged; details in [firmware/README.md](firmware/README.md#deterministic-fault-simulation-host-sim-vopr))

- `host-sim vopr` (`firmware/tools/host-sim/src/vopr/`): a seeded,
  deterministic end-to-end fault simulation in the style of TigerBeetle's
  VOPR.
  - It runs the real `run_wake_cycle`, `TelemetryQueue` and `ConfigStore`
    over `SimNorFlash`, and `ModemSession` over `SimModem`, wake by wake,
    against the real backend or the in-process mock.
  - Every upload is a real HTTP request through a seeded fault-injecting
    TCP reverse proxy. Its actions: drop; `504` after the backend
    committed; injected `500`/`502`/`503`/`429` (`Retry-After: 30`); hold
    and deliver after newer requests; a relay `201` with late delivery
    (stale points for the geofence and battery tiers); late duplicates; and
    a config `PATCH` before or between uploads.
  - The schedule adds `5xx`/`429` storms, coverage outages, power cuts at
    flash operations in all three tear modes, future-dated (malformed)
    fixes, and eviction from a 2-sector queue pre-filled with a backlog.
  - Five fault profiles (`mix`, `storm`, `flash-cuts`, `reorder-config`,
    `eviction-malformed`; `--profile auto` picks `seed % 5`).
  - A fault-free recovery tail must converge within a bound computed from
    the queue length, `max_batches_per_wake` and the malformed fixes still
    queued.
  - An independent oracle checks the backend's history, alerts and
    configuration:
    - exactly-once storage of every durably queued fix that was not evicted
      or dropped as malformed, with no fabricated rows and equal payloads;
    - FIFO eviction, and the `RtcState` drop counters;
    - no 0-to-1 flash bit writes and no queue reformat;
    - a monotonic `config_version` that converges to the backend's;
    - exactly one alert per real zone or battery tier transition.
  - A SHA-256 trace hash with no ids, tokens or wall-clock time, so the same
    seed gives the same hash against the mock and the real backend.
    `--check-determinism` re-runs the first seed; `--concurrency-check`
    races 10 `PATCH` + `POST` pairs.
  - A failure prints the seed, profile, wake, invariant, details, trace
    tail and replay command, and exits 1.
  - xoshiro256** (seeded with SplitMix64) and SHA-256 (checked against the
    NIST vectors) are written in the module: no new dependency, and neither
    `Cargo.lock` changed.
- `BackendApi::get_config` and a `GET /api/v1/devices/:id/config` route in
  the in-process mock backend.
- CI job `vopr-e2e` ([.github/workflows/ci.yml](.github/workflows/ci.yml)):
  - 5 curated seeds (`0x5eed0000` to `0x5eed0004`, one per profile) x 50
    wakes against `backend/docker-compose.yml`;
  - the determinism re-run and the concurrency smoke test;
  - a `psql` check that the database holds exactly the rows and devices
    the run reported, with no duplicate `(device_id, recorded_at)` and no
    future-dated row;
  - seeds and trace hashes in the job summary.
- [.github/workflows/vopr-nightly.yml](.github/workflows/vopr-nightly.yml):
  30 random seeds x 60 wakes daily at 04:00 UTC with the same checks.
  `workflow_dispatch` takes `seeds_count`, `wakes`, and `seed` with
  `profile` to replay one seed.
- Tests: 18 library unit tests in `src/vopr/` and 6 integration tests in
  `tests/vopr_mock.rs` (all five profiles against the mock with every fault
  class exercised, same seed same hash, different seeds different hashes,
  the oracle rejecting injected violations, the concurrency smoke test, and
  the replay command).
- Finding, not fixed: with `max_batches_per_wake = 1`, or in the Critical
  tier, a malformed fix in the oldest batch stalls the telemetry queue,
  because the wake cycle isolates a rejected batch only within one wake
  ([ROADMAP.md](ROADMAP.md) gap 6). VOPR keeps `max_batches_per_wake` in
  2 to 6.

**Verification, Milestone V5** ([#TBD], not yet merged; details in [formal/README.md](formal/README.md))

- [formal/PetTrackerProtocol.tla](formal/PetTrackerProtocol.tla): a TLA+
  model of the collar-backend upload protocol.
  - The collar: a bounded drop-oldest flash queue, wakes with at most one
    GNSS fix, batched flushes limited by `max_batches_per_wake`,
    one-fix-at-a-time isolation after a `400`, the upload backoff, HTTP
    timeouts, failed pops, power loss, and monotonic adoption of the
    piggybacked `config`.
  - A network that loses, duplicates, delays and reorders requests and
    answers.
  - The backend: whole-batch validation, deduplication on
    `(device_id, recorded_at)`, `201` and `409` carrying the current
    `config_version`, one safe zone and the battery tier with their
    stale-point guards, and owner config patches.
- Checked by TLC, with deadlock checking on: 7 invariants (`TypeOK`,
  `NoDuplicateTelemetry`, `NoFabricatedTelemetry`, `NoValidFixDiscarded`,
  `ConfigVersionMonotonic`, `GeofenceAlertIntegrity`,
  `BatteryAlertIntegrity`) and 4 temporal properties
  (`ConfigVersionNeverDecreases`, `SettledIsStable`, and, under the fairness
  assumptions F1-F8, `EventuallyStored` and `ConfigConverges`).
- `formal/PetTrackerProtocol.cfg`: 3 fixes, a 2-fix queue and batches, 2
  requests per wake, 2 messages in flight, `config_version` up to 2, 1
  malformed fix, battery readings 50, 12 and 8 %, every guard enabled.
- `formal/broken/`: 8 variants, each disabling one guard of the real code
  (deduplication, monotonic config adoption, the stale geofence and battery
  guards, keeping the batch on a transient failure, `config` on `409`, batch
  validation, malformed-fix isolation). TLC must reject each one with the
  violation its `EXPECT` line names. A variant that expects a temporal
  violation lists only that property in `PROPERTIES`, and `check.sh`
  enforces it, because TLC v1.7.4 does not name a violated temporal
  property.
- `formal/gaps/gap6_one_request_per_wake.cfg`: [ROADMAP.md](ROADMAP.md) gap
  6 reproduced with every guard enabled: with `MaxRequestsPerWake = 1`, TLC
  must still find a violation of `EventuallyStored`.
- `formal/scripts/check.sh`: runs the main model, the variants and the gap,
  fails unless each result is the expected one, and reports the states
  generated, distinct states, depth and time (`--summary-file` also writes
  them as Markdown).
- `formal/Dockerfile` (Eclipse Temurin 21 JRE and `tla2tools.jar` v1.7.4,
  SHA-256 verified), `formal/.dockerignore` and `formal/.gitignore`.
- CI job `formal-tla` ([.github/workflows/ci.yml](.github/workflows/ci.yml)):
  builds that image and runs it, and appends the summary to the job summary.
- [formal/README.md](formal/README.md): how to run it, the bounds, the
  properties, the fairness assumptions, a table mapping every spec action to
  the firmware and backend code, the variants with their measured counts,
  and the limitations.

### Changed

- Backend schema management: the first-boot init script was replaced by
  versioned migrations applied by the API. Its statements are now
  `001_initial_schema.sql`, unchanged and idempotent, so databases created
  before migrations upgrade without manual steps ([#5]).
- `telemetry`: migration `002` drops `idx_telemetry_device_recorded_desc`,
  which duplicated the `(device_id, recorded_at)` primary key index ([#5]).
- README: the inline research section became a short "Hardware research"
  summary that links to `docs/hardware-research.md` ([#3]).
- `POST /api/v1/telemetry` requires the collar token for devices that have
  one, and its response carries the device's current config ([#7]).
- [scripts/simulate_collar.py](backend/scripts/simulate_collar.py) was
  rewritten around the B1 protocol (`--device-id`, `--device-token`; token
  checks, batch upload, a Live mode switch, battery drain, safe-zone editing,
  alert acknowledgement, token rotation). CI `backend-e2e` still runs it as
  `--interval 0 --verify-ws`, so that job now covers B1 end to end ([#7]).
- Research documents moved from `docs/` to `research/`
  (`hardware-research.md`, `COMPARISONS.md`), leaving no `docs/` directory.
  The README's "Hardware research" section became "Research", with Hardware
  and Backend and database subsections ([#11]).
- `sim7080g`: RF typestate transitions became async and fallible; a failed
  transition returns the transport inside `TransitionError` instead of
  losing it. RF exclusivity is still enforced at compile time ([#8]).
- Firmware roadmap in [firmware/README.md](firmware/README.md#roadmap):
  cellular attach and HTTPS moved from M3 into M2, and `esp-storage` and all
  hardware wiring moved into M3 ([#8]).
- [ROADMAP.md](ROADMAP.md), this changelog, and [README.md](README.md) were
  synced after [#7], [#8], [#10], and [#11] ([#12]).
- `sim7080g::encode_telemetry_batch_json` now emits the B1
  `{"device_id", "points"}` batch envelope instead of a bare JSON array.
  [check-host.sh](firmware/scripts/check-host.sh), which CI `firmware-host`
  runs, now also executes `host-sim e2e --mock` ([#13]).
- README architecture diagram: the MCU-radio arrow is now bidirectional
  (`mcu <--> radio`): the backend also sends configuration updates back
  through the radio to the MCU ([#14]).
- [ROADMAP.md](ROADMAP.md), this changelog, [README.md](README.md), and
  [firmware/README.md](firmware/README.md) were synced after [#13] (M3
  status, trust matrix, gaps, and verification history) ([#15]).
- Backend Docker build: the build context is now the repository root so
  the `test` stage can read `protocol/vectors/`. Run
  `docker build -f backend/Dockerfile --target test .` from the root;
  `backend/docker-compose.yml` uses `context: ..` and CI `backend-unit` uses
  `context: .` with `file: backend/Dockerfile`. A `.dockerignore` allowlist
  keeps the context to the backend sources and the vectors (655.73 kB
  transferred in the V2 verification build) ([#16]).
- `handlers/telemetry.gleam`: the mapping from ingestion errors to
  `401`/`403`/`404`/`500` moved into the public `ingest_error_response`, so
  the protocol tests check the real responses. No behavior change ([#16]).
- [#7]'s 45,360-config grid stays as an auxiliary check; the shared vectors
  are the authoritative parity check ([#16]).
- [check-host.sh](firmware/scripts/check-host.sh), and so CI
  `firmware-host`, also runs `host-sim vopr --mock` with the five curated
  seeds, the determinism re-run and the concurrency smoke test ([#23]).
- `host-sim` `e2e`: `PlanBattery`, `SimClock`, `cgnsinf` and a few
  constants became `pub(crate)` so `vopr` reuses them. No behavior change
  ([#23]).
- [ROADMAP.md](ROADMAP.md): V5 is `Done`, gap 7 is closed, and gap 6 and
  the collar-backend protocol row of the trust model cite the TLA+ model.
  [README.md](README.md) links [formal/](formal/README.md) from the status
  and "Device protocol" paragraphs ([#TBD]).

### Removed

- `backend/db/init/001_schema.sql` and its `docker-compose.yml` mount,
  superseded by `backend/priv/migrations/001_initial_schema.sql` ([#5]).
- `backend/.dockerignore`, replaced by the allowlist
  `backend/Dockerfile.dockerignore` for the repository-root context ([#16]).

### Fixed

- `axp2101`: corrected the TS-pin register doc comment in
  `crates/axp2101/src/rail.rs` ([#6]).
- `tracker-core`: `RtcState::is_boot_looping` now uses the same window test
  as `record_panic`. Before, a clock that restarted below the window start
  (for example after a power loss) counted as inside the window, so a stale
  panic count could keep the boot-loop breaker tripped ([#8]).

### Verification and size history

Rows follow merge order on `main`: [#4] merged before [#2]. [#9] and [#10]
merged between `ce4866b` and `1ea5c7f`, [#11] between `1ea5c7f` and
`dc4e893`, [#12] (`476661b`) between `dc4e893` and `9379c1d`, and [#14]
(`33c9fb2`) and [#15] (`c08073b`) after `9379c1d`. They change documentation
only (no tests, image size, or CI jobs), so they have no rows. [#16] (V2)
has since merged as `b18b977`; rows for that merge and for [#17], [#18] and
[#19] are not added yet. The last row is [#23] (V4), not yet merged.
The V5 row ([#TBD]) is not merged either. V5 changes no firmware or backend
code, so its test and image cells were not re-counted; its TLC counts are
listed below the table.

| Merge commit | PR | Firmware host tests | Property tests | Power-loss crash replays | Xtensa image in `app0` (3,145,728 B) | Backend unit tests | CI jobs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `d71894c` | [#4] M0 | 50 + 2 doctests | 0 | 0 | 119,536 B (3.80 %) | n/a | none |
| `fbffa4d` | [#2] backend prototype | unchanged | unchanged | unchanged | unchanged | 87 | none |
| `b7b8069` | [#5] CI and migrations | unchanged | unchanged | unchanged | unchanged | 130 | 3, green |
| `ce4866b` | [#6] M1 | 171 + 2 doctests | 26 (19 `tracker-core`, 7 `storage`) | 2 x 6,702 | 160,784 B (5.11 %) | 130 | 3, green |
| `1ea5c7f` | [#7] B1 + F1 | unchanged | unchanged | unchanged | unchanged | 208 | 3, green |
| `dc4e893` | [#8] M2 | 290 + 4 doctests | 40 (19 `tracker-core`, 7 `storage`, 13 `sim7080g`, 1 `axp2101`) | 2 x 6,702 | 225,376 B (7.16 %) | 208 | 3, green |
| `9379c1d` | [#13] M3 (code + host E2E) | 353 + 8 doctests | 45 (19 `tracker-core`, 18 `sim7080g`, 7 `storage`, 1 `axp2101`) | 2 x 6,702 | 463,856 B (14.75 %) | 208 | 3, green |
| `feat/protocol-v2` (not merged) | [#16] V2 protocol | 375 + 8 doctests | 45 (unchanged) | 2 x 6,702 | unchanged | 229 | 3, green on `ba1ec46` (before the `c08073b` merge) |
| `feat/vopr-v4` (not merged) | [#23] V4 VOPR | 457 + 8 doctests | 55 (none added) | 2 x 6,702 | unchanged | 229 | 4 plus the nightly workflow; not yet run on GitHub Actions |
| `feat/formal-tla-v5` (not merged) | [#TBD] V5 TLA+ model | not re-counted (no firmware change) | not re-counted | not re-counted | not re-counted | not re-counted (no backend change) | 5 plus the nightly workflow (`formal-tla` added); `formal-tla` not yet run on GitHub Actions |

Deltas: from M0 to M1, firmware gained 121 tests and the image grew by
41,248 B (+1.31 percentage points of `app0`). From M1 to M2, firmware gained
119 tests, 2 doctests, and 14 property tests, and the image grew by
64,592 B (+2.05 percentage points of `app0`). From M2 to M3, firmware gained
63 tests, 4 doctests, and 5 property tests, and the image grew by
238,480 B (+7.59 percentage points of `app0`). From the backend prototype to
migrations, the backend gained 43 tests; B1 added 78 more. V2 ([#16]) adds 22
firmware tests (the two `protocol_vectors.rs` suites) and 21 backend tests.
V4 ([#23]) adds 24 firmware tests (18 `host-sim` library units in
`src/vopr/`, 6 in `tests/vopr_mock.rs`) to the 433 + 8 doctests at its base,
`7e6d565`. V5 ([#TBD]) adds no firmware or backend test; it adds the CI job
`formal-tla`.

Where each number comes from:

- **TLC model checking on the V5 branch ([#TBD]):** measured by running
  `docker build -t pet-tracker-formal formal && docker run --rm
  pet-tracker-formal` locally, with `tla2tools.jar` v1.7.4
  (`TLC2 Version 2.19 of 08 August 2024 (rev: 5a47802)`) on the Eclipse
  Temurin 21 JRE. The whole run took 62.5 s; two re-runs after the
  documentation was updated reproduced every count of states generated and
  distinct states exactly (61.2 s and 60.5 s), and every depth but one (see
  below).
  - Main model `PetTrackerProtocol.cfg`: passed, with 907,502 states
    generated, 189,295 distinct states, state graph depth 31, in 12.2 s.
  - 8/8 broken variants rejected with exactly their expected violation
    (distinct states, depth, time):
    - `drop_on_transient` (`EnableKeepOnTransient`): `EventuallyStored`;
      527,167, 32, 23.6 s;
    - `no_batch_validation` (`EnableBatchValidation`):
      `NoFabricatedTelemetry`; 21, 4, 0.6 s;
    - `no_config_on_409` (`EnableConfigOn409`): `ConfigConverges`;
      227,098, 36, 11.7 s;
    - `no_dedupe` (`EnableDedupe`): `NoDuplicateTelemetry`; 170, 6, 0.6 s;
    - `no_malformed_isolation` (`EnableMalformedIsolation`):
      `NoValidFixDiscarded`; 808, 8, 0.7 s;
    - `no_stale_battery_guard` (`EnableStaleBatteryGuard`):
      `BatteryAlertIntegrity`; 3,009, 10, 0.8 s;
    - `no_stale_geofence_guard` (`EnableStaleGeofenceGuard`):
      `GeofenceAlertIntegrity`; 2,999, 10, 0.8 s;
    - `non_monotonic_config` (`EnableMonotonicConfig`):
      `ConfigVersionMonotonic`; 9,270, 11, 0.9 s.
  - 1/1 known firmware gap reproduced: `gap6_one_request_per_wake`
    (`MaxRequestsPerWake = 1`, every guard enabled) still violates
    `EventuallyStored`; 156,276, 24, 10.0 s.

  The states generated and the distinct states are deterministic: liveness
  is checked once on the complete state graph, and the variants that stop
  at an invariant violation run with one worker. The depth of a complete
  exploration with several workers is not: `no_config_on_409` reported 36
  in five runs (one of them with a single worker, which gives the shortest
  paths) and 37 in both re-runs, because a worker can reach a state first
  by a longer path. The times vary too.
- **Firmware tests on the V4 branch ([#23]):** measured by running
  `./firmware/scripts/check-host.sh`: 465 passed (457 tests plus 8
  doctests), 0 failed, 0 ignored. By crate: `tracker-core` 150, `sim7080g`
  159, `storage` 41, `axp2101` 42, `host-sim` 65 (34 library units, 18 of
  them in `src/vopr/`, plus 10 + 2 + 8 + 5 + 6 integration tests); the
  doctests are 7 in `sim7080g` and 1 in `axp2101`. The VOPR suites are the
  only new tests, so the base `7e6d565` has 433 + 8 (derived, not re-run
  separately; it matches [firmware/README.md](firmware/README.md) at that
  commit). The whole script took 21 s with a warm build cache, and
  `tests/vopr_mock.rs` 0.39 s. The host toolchain was rustc 1.99.1.
- **VOPR against the live Compose backend ([#23]):** measured locally (macOS,
  Docker Compose v5.8.1, debug build) against an isolated Compose project
  (`-p pet-tracker-v4`, API on port 18084):
  - The CI command (5 curated seeds x 50 wakes, determinism re-run,
    concurrency smoke test): all passed, in 1.3 s of suite time on the first
    run and 1.4 s when the CI job's steps were replayed on a fresh stack.
    The trace hashes were identical to the mock backend's:
    - `0x5eed0000` (storm):
      `aaad290bbf1f995befe65a05b16aeee46cf80231acfdb6548887ab49b29a6466`
    - `0x5eed0001` (flash-cuts):
      `6ab0c879c545b9efe233dffb954823ee4fcf3126336c7f199d70629c411d55fd`
    - `0x5eed0002` (reorder-config):
      `049fb7e2900c1e2ec40181f5cc0db31ce3d6c89af78c3cdf5783a604628620eb`
    - `0x5eed0003` (eviction-malformed):
      `671579ce3ce8ef5cd8fe2784445fd4bab2feef5e69a962eab7f00cbc841e7f99`
    - `0x5eed0004` (mix):
      `090c05d984f63d71897ade5c5d9d3542826e4fd2c111d635b215ff0309ef07c5`

    `psql` then found 383 telemetry rows (383 reported), 7 devices, no
    duplicate `(device_id, recorded_at)`, no future-dated row, and 97 alerts.
  - The nightly job's steps on a fresh stack (30 random seeds x 60 wakes):
    all passed in 8.1 s. `psql` found 2,096 rows (2,096 reported), 32
    devices, no duplicates, no future-dated row, and 517 alerts. Across the
    30 seeds:
    - the proxy handled 1,428 requests: 950 forwarded, 60 dropped, 89
      `504` after commit, 117 injected statuses, 50 held, 30 relayed, 67
      late duplicates, and 65 patches before forwarding (8 of them between
      batches), with 147 late releases;
    - 123 queue and 54 config power cuts hit (tears Before/Midway/After
      66/54/57), with 177 brown-outs;
    - 408 fixes were evicted and 49 malformed fixes dropped;
    - the backend saw 31 stale geofence points, 31 stale battery points,
      and 360 duplicates.
  - Also passing: 5 random seeds x 60 wakes (1.2 s), a 30-seed run
    (7.5 s), and a replay of `0x5eed0003` x 60 wakes through the nightly
    workflow's `seed` input (307 rows, as reported). After the first three
    runs on one stack, the database held 2,991 rows: 2,969 from VOPR runs
    and 22 from the two concurrency smoke tests, over 44 devices, with no
    duplicates.
- **VOPR mock sweeps ([#23]):** 400 random seeds x 60 wakes in a release
  build, all passed (5.7 s of simulation; 3.5 min of wall time on macOS,
  where every request's TCP connection left a socket in `TIME_WAIT`). After
  the last code change, 100 random seeds x 60 wakes passed in 1.4 s, using
  at most 70 % of any run's convergence bound.
- **Firmware tests on the V2 branch ([#16]):** measured by running
  `./firmware/scripts/check-host.sh` (which runs
  `cargo test --workspace --locked`): 383 passed (375 tests plus 8 doctests),
  0 failed, 0 ignored. By crate: `tracker-core` 114, `sim7080g` 159,
  `storage` 41, `axp2101` 30, `host-sim` 31; the doctests are 7 in
  `sim7080g` (4 of them `compile_fail`) and 1 in `axp2101`. The host
  toolchain was rustc 1.99.1.
- **Firmware tests at `9379c1d`:** measured for this changelog by running
  `cargo test --workspace --locked` on the host (rustc 1.99.1): 361 passed
  (353 tests plus 8 doctests), 0 failed, 0 ignored. By crate: `tracker-core`
  103, `sim7080g` 148, `storage` 41, `axp2101` 30, `host-sim` 31. The
  doctests are 7 in `sim7080g` (4 of them `compile_fail`) and 1 in
  `axp2101`. This matches the "353 unit/integration tests + 8 doctests"
  reported in [#13].
- **Firmware tests at `dc4e893`:** measured for this changelog by running
  `cargo test --workspace --locked` on the host: 294 passed (290 tests plus 4
  doctests), 0 failed, 0 ignored. By crate: `tracker-core` 96, `sim7080g`
  105, `storage` 41, `axp2101` 30, `host-sim` 18. The doctests are 3 in
  `sim7080g` (2 of them `compile_fail`) and 1 in `axp2101`. This matches the
  "290 unit/integration tests + 4 doctests" reported in [#8]. The host
  toolchain was rustc 1.99.1.
- **Firmware tests at `ce4866b`:** measured for this changelog by running
  `cargo test --workspace --locked` on the host: 173 passed (171 tests plus 2
  doctests), 0 failed. This matches the "173 tests" reported in [#6]. The
  host toolchain was rustc 1.99.1; CI uses the latest stable release (see
  ROADMAP gap 4).
- **Firmware tests at `d71894c`:** the tree has 50 `#[test]` functions,
  matching the "50 unit/integration tests + 2 doctests" reported in [#4]. Not
  re-run.
- **Property tests:** the number of test functions inside `proptest!` blocks
  in the tree at each commit: 26 at `ce4866b`, 40 at `dc4e893` (matching the
  "40 `proptest` suites" reported in [#8]), and 45 at `9379c1d` (19
  `tracker-core`, 18 `sim7080g`, 7 `storage`, 1 `axp2101`). V2 ([#16]) adds
  none. They run as part of the measured totals above.
- **Power-loss replays:** `storage/tests/power_loss.rs` runs a 690-operation
  workload and cuts power at each of its 2,234 flash writes and erases, in
  three tear modes (6,702 replays). It does this once with 1-byte and once with
  4-byte read granularity. None of [#8], [#13], and [#16] touches `storage`,
  so the figure is unchanged at `dc4e893`, `9379c1d`, and on the V2 branch.
- **Backend tests:** the number of `gleeunit` test functions in the tree at
  each commit, matching the passing counts reported in [#2] (87), [#5]
  (130), and [#7] (208). Not re-run for this changelog. Neither [#8] nor
  [#13] touches `backend/`, so `dc4e893` and `9379c1d` have the same 208.
- **Backend tests at `9379c1d` and on the V2 branch ([#16]):** measured. At
  `9379c1d`, `gleam test` in the pinned Gleam image (source bind-mounted)
  reported 208 passed, no failures. On the V2 branch,
  `docker build -f backend/Dockerfile --target test .` reported 229 passed,
  no failures.
- **V2 single-side drift check ([#16]):** done by hand, then reverted.
  Changing the maximum `stationary_radius_m` from 500 to 400 only in
  `tracker-core` failed 3 tests, all in the new `protocol_vectors.rs` suites
  (no older firmware test noticed). The same change only in
  `device_config.gleam` failed 3 backend tests: 2 in
  `protocol_vectors_test.gleam` and the older hand-written
  `bounds_match_firmware_test`. Not in CI until V3.
- **Live host-to-backend E2E:** quoted from [#13], not reproduced for this
  changelog. [#13] ran `host-sim e2e --backend-url http://localhost:8080`
  locally against Docker Compose:
  - 19 wakes, with responses `201` x10, `409` x1, and `403` x1 followed by
    recovery;
  - 16/16 durably queued fixes reconciled through `GET /history`;
  - `exited_safe_zone`, `low_battery`, and `critical_battery` verified
    through `GET /alerts`.

  This run is not in CI. CI `firmware-host` runs `host-sim e2e --mock`
  instead.
- **CI jobs:** all three jobs (`backend-unit`, `backend-e2e`,
  `firmware-host`) are green on `b7b8069`, `ce4866b`, `1ea5c7f`, `dc4e893`,
  and `9379c1d`. The `vopr-e2e` job and `vopr-nightly.yml` from [#23] have not
  run on GitHub Actions at the time of writing. Their `run` steps were taken
  from the YAML and executed locally against the isolated Compose project,
  with only the project name and port rewritten. The nightly's input
  validation and its failure summary (on a synthetic failing log) were
  checked the same way. The `formal-tla` job from [#TBD] has not run on
  GitHub Actions either: its image was built and run locally with
  `docker build` and `docker run`, not through the workflow. Of the
  docs-only merges, `2a0f9ec` ([#9]), `4756254` ([#11]),
  and `476661b` ([#12]) are green. The run for `2f072d2` ([#10]) was
  cancelled while still pending, superseded under the workflow's
  `concurrency` group by the run for `1ea5c7f`, which is green and contains
  the same files. On [#16], all three jobs passed on `ba1ec46`, the V2 commit
  before `main` (`c08073b`, with the docs-only [#14] and [#15]) was merged
  into the branch; the merge commit has not run in CI at the time of writing.
- **Xtensa image sizes:** quoted from [#4], [#6], [#8], and [#13] (463,856 B,
  14.75 % of `app0`), which ran `espflash save-image` in local Docker builds
  with the pinned toolchain. Not reproduced for this changelog. V2 ([#16])
  adds only host tests and a `tracker-core` dev-dependency, none of which is
  linked into the image, so its row says "unchanged" without a new
  measurement. CI does not build the Xtensa image yet (ROADMAP gap 3,
  milestone V1).
- **Browser checks:** the 82 headless Chromium checks for F1 are quoted from
  [#7], which ran them locally. Not reproduced for this changelog, and not in
  CI (ROADMAP milestone F2).
- **Not verified at any commit:**
  - physical ESP32-S3 hardware;
  - a live cellular network;
  - field power or TTFF measurements;
  - firmware-encoded requests against the real backend and database in CI
    (they ran only locally, in [#13], through `host-sim e2e --backend-url`;
    V2's shared vectors check decoding and validation, not a running
    backend; V4's `vopr-e2e` job from [#23] adds this check but has not run
    in CI yet);
  - owner authentication: there is none, and since [#7] collar tokens cover
    only the two telemetry endpoints.

[Unreleased]: https://github.com/lambdaclass/pet-tracker/commits/main
[#1]: https://github.com/lambdaclass/pet-tracker/pull/1
[#2]: https://github.com/lambdaclass/pet-tracker/pull/2
[#3]: https://github.com/lambdaclass/pet-tracker/pull/3
[#4]: https://github.com/lambdaclass/pet-tracker/pull/4
[#5]: https://github.com/lambdaclass/pet-tracker/pull/5
[#6]: https://github.com/lambdaclass/pet-tracker/pull/6
[#7]: https://github.com/lambdaclass/pet-tracker/pull/7
[#8]: https://github.com/lambdaclass/pet-tracker/pull/8
[#9]: https://github.com/lambdaclass/pet-tracker/pull/9
[#10]: https://github.com/lambdaclass/pet-tracker/pull/10
[#11]: https://github.com/lambdaclass/pet-tracker/pull/11
[#12]: https://github.com/lambdaclass/pet-tracker/pull/12
[#13]: https://github.com/lambdaclass/pet-tracker/pull/13
[#14]: https://github.com/lambdaclass/pet-tracker/pull/14
[#15]: https://github.com/lambdaclass/pet-tracker/pull/15
[#16]: https://github.com/lambdaclass/pet-tracker/pull/16
[#17]: https://github.com/lambdaclass/pet-tracker/pull/17
[#18]: https://github.com/lambdaclass/pet-tracker/pull/18
[#19]: https://github.com/lambdaclass/pet-tracker/pull/19
[#23]: https://github.com/lambdaclass/pet-tracker/pull/23
