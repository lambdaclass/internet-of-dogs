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

Everything on `main` from `08fe8f9` to `9dcf0b4` (2026-12-11 to 2026-12-15).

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
- [research/power-budget.md](research/power-budget.md): a first-order energy
  model that follows `run_wake_cycle` phase by phase and compares the dev kit
  with three candidate boards; battery sizing; the peak-current, voltage-sag,
  and brownout budget; sensitivity analysis and monthly cellular data volume;
  and a bridge table (section 7) that maps each estimate to the M4 or H1
  bench measurement that replaces it. It contains no hardware measurement.
  Linked from [README.md](README.md),
  [research/hardware-research.md](research/hardware-research.md), and
  [ROADMAP.md](ROADMAP.md) ([#17]).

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
  endpoints check tokens; dashboard REST and WebSocket endpoints had no
  authentication until owner sessions arrived in [#20] (ROADMAP gap 8,
  milestone B2).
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
  in `priv/static/`, checked by a grep, not by CI. (CI has rejected the
  three HTML sinks since [#21].)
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
  Not yet run on physical ESP32-S3 hardware or a cellular network. Deep
  sleep and RTC memory persistence came later, in M4 ([#18]).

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

**Hardware, dev-kit prototype enclosure** ([#19]; details in [hardware/enclosure/prototype/README.md](hardware/enclosure/prototype/README.md))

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

**Firmware, Milestone M4 (software half; hardware validation pending)** ([#18]; details in [firmware/README.md](firmware/README.md#deep-sleep-panics-and-wake-sources-m4))

- `tracker-core`:
  - `boot.rs`: `SleepMeta` (18 B, magic `PTSM`, CRC32: the planned sleep,
    the RTC timer at sleep entry, and the `panic_recorded` and
    `deep_sleep_entered` flags) and `RtcState::apply_boot`. It decodes both
    RTC images and falls back to the defaults on a torn or missing one. After
    a deep-sleep wake it reconciles the monotonic clock with the RTC timer:
    an early wake subtracts the difference, a late wake adds it, both
    saturating. It counts a watchdog or brown-out reset that no panic
    announced, but not one that follows an announced panic.
  - `RtcState::record_panic_at_uptime` and `panic_location_code`, an FNV-1a
    hash of file and line (codes below `0x0100` are reserved).
- `axp2101`: `irq.rs`, with `IrqMask::SLEEP_WAKE_DEFAULTS` (`VBUS_INSERT`,
  `VBUS_REMOVE`, `PKEY_SHORT`), `set_irq_enable` through the guarded
  read-modify-write path, and a write-1-to-clear `clear_irq_status` that
  writes back only the pending bits. `SimPmu` models the interrupt
  registers.
- Board crate (`boards/lilygo-t-sim7080g-s3`):
  - `src/main.rs`: one `run_wake_cycle` per boot, then deep sleep for
    `next_sleep_s`. The boot-loop breaker runs before the PMU, the flash, or
    the modem is touched.
  - `src/rtc_mem.rs`: `RtcState` (59 B) and `SleepMeta` (18 B) in 80 B of
    `.rtc_slow.persistent`, as `[AtomicU8; N]` statics, with no `unsafe`.
  - `src/sleep.rs`: `inspect_boot`; `enter_boot_loop_sleep` (900 s, timer
    only); `enter_deep_sleep`, which arms the timer plus GPIO0 (button),
    GPIO6 (AXP2101 IRQ), and GPIO3 (modem RI), each GPIO only if it reads
    high (the anti-wake-storm guard), after clearing the PMU interrupts and
    isolating the modem pins.
  - `src/panic.rs`: a custom panic handler that replaces `esp-backtrace`'s.
    It records the location code in RTC memory before any output, then
    resets; three panics within 120 s trip the 900 s boot-loop sleep.
  - M4 on-target self-tests in `src/self_test.rs`, and the
    `bench-deep-sleep` and `bench-panic-test` features for unprovisioned
    builds.
- `host-sim`: a 14-boot deep-sleep timeline over simulated RTC memory
  (`deep_sleep`). It covers an early button wake during an upload backoff, a
  crash loop that trips the breaker and recovers after the 900 s cooldown,
  an unannounced watchdog reset, and a power loss. The binary prints it and
  `tests/deep_sleep.rs` (10 tests) asserts it, so CI `firmware-host` runs
  both.
- Verified on the host and by a Docker Xtensa cross-compile only. Not yet
  run on physical ESP32-S3 hardware: RTC memory retention across deep sleep,
  the wake sources, the boot-loop sleep after real panics, and sleep current
  are all unverified.

**Backend, owner authentication, tenant isolation, and community pet map API** ([#20], [#21]; details in [backend/README.md](backend/README.md))

- Migration `004_owners_sessions_and_community_map.sql`: `owners` (unique,
  trimmed, lowercased email), `owner_sessions` (the SHA-256 of each session
  token), `devices.owner_id`, the `map_visibility` (`community`, `private`,
  `lost_only`) and `approximate_location` sharing settings, and the device's
  last fix (`last_lat`, `last_lng`, `last_location`, `last_recorded_at`),
  kept by ingestion and backfilled from telemetry. Devices created before
  `004` have no owner: their collars still upload, but no owner can list or
  reach them, and there is no claim flow other than SQL.
- Owner accounts: `POST /api/v1/auth/register`, `login`, and `logout`, and
  `GET /api/v1/auth/me`. Passwords are stored as PBKDF2-HMAC-SHA256 with
  600,000 iterations and a 16-byte salt, in PHC format, through OTP
  `crypto:pbkdf2_hmac/5` (`pet_tracker_crypto_ffi.erl`, no third-party
  NIFs). A login with an unknown email still costs a full derivation, so
  timing does not reveal which emails have accounts.
- Sessions: a `pts_` token (32 random bytes; only its SHA-256 is stored;
  7-day expiry), returned in the body and as an HttpOnly, `SameSite=Lax`
  `pt_session` cookie (`Secure` with `COOKIE_SECURE`). Requests send
  `Authorization: Bearer pts_...` or the cookie. A cookie-authenticated
  write whose `Origin` does not match its `Host` gets `403`, and so does a
  WebSocket upgrade with a mismatched `Origin`.
- Configuration: `APP_ENV`, `DEMO_MODE`, and `COOKIE_SECURE`. With
  `APP_ENV=production`, the API refuses to start if `SECRET_KEY_BASE` is
  unset, shorter than 32 characters, or the development value. [#20] and
  [backend/README.md](backend/README.md#configuration) say it also refuses
  `DEMO_MODE=true`, but `config.check_production` does not check it
  (ROADMAP gap 8).
- Tenant isolation: every dashboard REST route and both WebSocket routes
  require an owner session (`401` otherwise; collar `ptk_` tokens are not
  accepted). Another owner's device answers like a missing one (`404`),
  `GET /api/v1/devices` lists only the caller's devices, and `pubsub.gleam`
  filters WebSocket subscribers by owner.
- `GET /api/v1/community/pets`: other owners' visible pets, with ten public
  fields only. A pet that is not lost and has `approximate_location` is
  reported at a deterministic position within about 150 m: the center of
  its 150 m grid cell plus an offset of at most 40 m derived from
  `HMAC-SHA256(SECRET_KEY_BASE, ...)`, stable for 15 minutes. A lost pet
  (`tracking_mode: "live"`) is reported at its exact position with
  `is_lost: true`. Bounding-box and radius filters apply to the reported
  positions, never the real ones. The `community_pet_updated` and
  `community_pet_removed` WebSocket events keep other owners' maps current.
- `PATCH /api/v1/devices/:id/sharing` changes `map_visibility` and
  `approximate_location` and publishes `device_updated` to the owner.
- `GET /api/v1/auth/demo-accounts` ([#21]): with `DEMO_MODE=true`, the
  `@demo.local` owners and their pet counts, never passwords; otherwise
  `404` without touching the database.
- [scripts/simulate_community.py](backend/scripts/simulate_community.py)
  ([#21]): seeds 5 demo owners with 10 pets in Buenos Aires and keeps them
  reporting, with a recurring Lost Pet story. `--verify` runs 8 ticks and
  checks, as every owner: only their own devices, the visibility rules, the
  ~150 m approximation, the Lost Pet transition, no private fields, and
  `demo-accounts`.

**Web app, sign-in and community pet map** ([#21]; details in [backend/README.md](backend/README.md#live-map))

- New modules `auth.js` (the sign-in and register screen, the session check
  with `GET /api/v1/auth/me` before any WebSocket opens, and logout) and
  `community.js` (the community layer).
- An account bar with the owner's display name and **Sign out**. With
  `DEMO_MODE=true`, the sign-in screen offers one-click demo logins and the
  bar adds a **Switch user** picker. A `401` from any request returns the
  page to sign-in, and signing out or switching user closes the WebSocket
  and clears every device, zone, alert, and community pet before the next
  owner's data loads.
- Community layer: an approximate pet is a teal pin inside a dashed ~150 m
  halo, drawn below the safe zones; an exact pet is a solid teal pin; a lost
  pet is a pulsing red pin at its exact position and raises a "Lost pet
  alert" toast. The map has **Community** and **Lost only** toggles with
  counts, the sidebar lists the same pets with lost ones first, and popups
  are read-only.
- Inspector: **Community map sharing** controls (`Community`, `Lost only`,
  `Private`, and **Approximate location (~150 m)**), saved with
  `PATCH /api/v1/devices/:id/sharing` and updated live from other tabs.
- Rendering stays DOM-only under the unchanged CSP, and CI now rejects HTML
  string sinks in `priv/static/` (see Changed).
- Root [README.md](README.md#try-the-live-simulation): a "Try the live
  simulation" guide for the community simulator.
- Verified by 22 headless browser assertions (0 JavaScript, console, or CSP
  errors), run locally and reported in [#21]. They are not in CI (ROADMAP
  F2).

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
- README, [research/hardware-research.md](research/hardware-research.md), and
  [ROADMAP.md](ROADMAP.md) link to the new power budget ([#17]).
- Every dashboard REST route and both WebSocket routes now require an owner
  session; before, they were open (ROADMAP gap 8). A new device belongs to
  the owner who registered it ([#20]).
- Telemetry ingestion also updates the device's last position inside the
  same transaction and publishes `community_pet_updated` to other owners
  when the pet is on the community map ([#20]).
- [scripts/simulate_collar.py](backend/scripts/simulate_collar.py) registers
  or logs in an owner (`--owner-email`, `--owner-password`). With
  `--verify-ws` it also checks owner registration and login, `401` on REST
  and on the WebSocket handshake, a cross-origin cookie logout refused with
  `403`, a second owner getting `404` on every endpoint and the WebSocket of
  the first owner's device, and the community map rules. CI `backend-e2e`
  runs it as a fixed owner, checks the `004` schema, checks that
  unauthenticated `GET /api/v1/devices`, `/api/v1/community/pets`, and
  `/api/v1/auth/me` return `401` (and `/api/v1/devices` again after the API
  restart), and logs in after the restart to read the devices back ([#20]).
- CI `backend-unit` fails if any file in `backend/priv/static/` contains
  `innerHTML`, `outerHTML`, or `insertAdjacentHTML`. CI `backend-e2e` also
  checks that `GET /api/v1/auth/demo-accounts` returns `404` without
  `DEMO_MODE` and runs `simulate_community.py --interval 0 --verify` ([#21]).
- Root [README.md](README.md): a new "Try the live simulation" section, and
  the status line and architecture table now list owner sign-in and the
  community pet map ([#21]).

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
`dc4e893`, [#12] (`476661b`) between `dc4e893` and `9379c1d`, [#14]
(`33c9fb2`) and [#15] (`c08073b`) between `9379c1d` and `b18b977`, and [#17]
(`c3b55e1`) and [#19] (`301354a`) between `b18b977` and `7e6d565`, in that
order. They change only documentation (and, in [#19], CAD files and an
image), with no tests, image size, or CI jobs, so they have no rows. All
three CI jobs are green on `c3b55e1` and `301354a`.

| Merge commit | PR | Firmware host tests | Property tests | Power-loss crash replays | Xtensa image in `app0` (3,145,728 B) | Backend unit tests | CI jobs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `d71894c` | [#4] M0 | 50 + 2 doctests | 0 | 0 | 119,536 B (3.80 %) | n/a | none |
| `fbffa4d` | [#2] backend prototype | unchanged | unchanged | unchanged | unchanged | 87 | none |
| `b7b8069` | [#5] CI and migrations | unchanged | unchanged | unchanged | unchanged | 130 | 3, green |
| `ce4866b` | [#6] M1 | 171 + 2 doctests | 26 (19 `tracker-core`, 7 `storage`) | 2 x 6,702 | 160,784 B (5.11 %) | 130 | 3, green |
| `1ea5c7f` | [#7] B1 + F1 | unchanged | unchanged | unchanged | unchanged | 208 | 3, green |
| `dc4e893` | [#8] M2 | 290 + 4 doctests | 40 (19 `tracker-core`, 7 `storage`, 13 `sim7080g`, 1 `axp2101`) | 2 x 6,702 | 225,376 B (7.16 %) | 208 | 3, green |
| `9379c1d` | [#13] M3 (code + host E2E) | 353 + 8 doctests | 45 (19 `tracker-core`, 18 `sim7080g`, 7 `storage`, 1 `axp2101`) | 2 x 6,702 | 463,856 B (14.75 %) | 208 | 3, green |
| `b18b977` | [#16] V2 protocol | 375 + 8 doctests | 45 (unchanged) | 2 x 6,702 | unchanged | 229 | 3, green |
| `7e6d565` | [#18] M4 (software half) | 433 + 8 doctests | 55 (29 `tracker-core`, 18 `sim7080g`, 7 `storage`, 1 `axp2101`) | 2 x 6,702 | 498,272 B (15.84 %) | 229 | 3, green |
| `47cf946` | [#20] owner auth + community API | unchanged | unchanged | unchanged | unchanged | 298 | 3, green |
| `9dcf0b4` | [#21] community map UI + simulator | unchanged | unchanged | unchanged | unchanged | 301 | 3, green |

Deltas: from M0 to M1, firmware gained 121 tests and the image grew by
41,248 B (+1.31 percentage points of `app0`). From M1 to M2, firmware gained
119 tests, 2 doctests, and 14 property tests, and the image grew by
64,592 B (+2.05 percentage points of `app0`). From M2 to M3, firmware gained
63 tests, 4 doctests, and 5 property tests, and the image grew by
238,480 B (+7.58 percentage points of `app0`). V2 ([#16]) added 22 firmware
tests (the two `protocol_vectors.rs` suites) and 21 backend tests. From V2
to M4 ([#18]), firmware gained 58 tests (36 in `tracker-core`, 12 in
`axp2101`, 10 in `host-sim`), no doctests, and 10 property tests (all in
`tracker-core`), and the image grew by 34,416 B (+1.09 percentage points of
`app0`) over the M3 image, which V2 left unchanged. From the backend
prototype to migrations, the backend gained 43 tests; B1 added 78 more, V2
21, owner auth and the community API ([#20]) 69, and the community map UI
and demo accounts ([#21]) 3. Percentage-point deltas are computed from the
byte counts, not from the rounded percentages.

Where each number comes from:

- **Firmware tests at `7e6d565` ([#18]):** measured for this changelog by
  running `cargo test --workspace --locked` on the host (rustc 1.99.1) at
  `9dcf0b4`, whose `firmware/` and `protocol/` trees are identical to
  `7e6d565`: 441 passed (433 tests plus 8 doctests), 0 failed, 0 ignored. By
  crate: `tracker-core` 150, `sim7080g` 159, `storage` 41, `axp2101` 42,
  `host-sim` 41; the doctests are 7 in `sim7080g` (4 of them
  `compile_fail`) and 1 in `axp2101`. [#18] reports "411 unit/integration
  tests + 8 doctests", also with the pinned Rust 1.95 image. That count was
  taken on its branch before main was merged into it (`640cdd2`, based on
  `c08073b`), so it lacks V2's 22 `protocol_vectors.rs` tests: 411 + 22 =
  433. Running `host-sim` at `9dcf0b4` prints the deep-sleep timeline as
  "14 boots over simulated RTC memory (59 B RtcState + 18 B SleepMeta)".
- **Firmware tests at `b18b977` ([#16]):** measured on the V2 branch before
  it merged, by running `./firmware/scripts/check-host.sh` (which runs
  `cargo test --workspace --locked`): 383 passed (375 tests plus 8 doctests),
  0 failed, 0 ignored. By crate: `tracker-core` 114, `sim7080g` 159,
  `storage` 41, `axp2101` 30, `host-sim` 31; the doctests are 7 in
  `sim7080g` (4 of them `compile_fail`) and 1 in `axp2101`. The host
  toolchain was rustc 1.99.1. Between the V2 commit (`ba1ec46`) and
  `b18b977`, only documentation changed (`firmware/README.md` among the
  code directories), so the counts hold at the merge commit.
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
  "40 `proptest` suites" reported in [#8]), 45 at `9379c1d` (19
  `tracker-core`, 18 `sim7080g`, 7 `storage`, 1 `axp2101`), and 55 at
  `7e6d565` (29 `tracker-core`, 18 `sim7080g`, 7 `storage`, 1 `axp2101`;
  matching the "55 `proptest` suites" reported in [#18]). V2 ([#16]) adds
  none. They run as part of the measured totals above.
- **Power-loss replays:** `storage/tests/power_loss.rs` runs a 690-operation
  workload and cuts power at each of its 2,234 flash writes and erases, in
  three tear modes (6,702 replays). It does this once with 1-byte and once with
  4-byte read granularity. None of [#8], [#13], [#16], and [#18] touches
  `storage`, so the figure is unchanged at `dc4e893`, `9379c1d`, `b18b977`,
  and `7e6d565`.
- **Backend tests:** the number of `gleeunit` test functions in the tree at
  each commit, matching the passing counts reported in [#2] (87), [#5]
  (130), and [#7] (208). Not re-run for this changelog. Neither [#8] nor
  [#13] touches `backend/`, so `dc4e893` and `9379c1d` have the same 208.
  Neither does [#18], so `7e6d565` has the same 229 as `b18b977`.
- **Backend tests at `9379c1d`, `b18b977` ([#16]), `47cf946` ([#20]), and
  `9dcf0b4` ([#21]):** at `9379c1d`, `gleam test` in the pinned Gleam image
  (source bind-mounted) reported 208 passed, no failures (measured). On the
  V2 branch, `docker build -f backend/Dockerfile --target test .` reported
  229 passed, no failures (measured; the merge into `b18b977` changed no
  backend file). At `47cf946`, 298 is the number of test functions in the
  tree, matching the "298 unit/protocol tests passed" reported in [#20]; not
  re-run at that commit. At `9dcf0b4`, the same Docker `test` stage (built
  with `--no-cache` for this changelog) reported 301 passed, no failures
  (measured), which matches [#21]'s "301 passed".
- **Production startup guard ([#20]):** checked for this changelog by
  reading `config.check_production` at `9dcf0b4` and running one throwaway
  `gleeunit` test against it in a scratch copy of the tree (not committed).
  With `APP_ENV=production`, a 32-character `SECRET_KEY_BASE`, and
  `DEMO_MODE=true`, the check returns `Ok(Nil)`, so the API starts. [#20],
  [#21], and [backend/README.md](backend/README.md#configuration) say
  production refuses `DEMO_MODE=true` (ROADMAP gap 8).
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
  and `9379c1d`. Of the docs-only merges, `2a0f9ec` ([#9]), `4756254` ([#11]),
  and `476661b` ([#12]) are green. The run for `2f072d2` ([#10]) was
  cancelled while still pending, superseded under the workflow's
  `concurrency` group by the run for `1ea5c7f`, which is green and contains
  the same files. All three jobs are also green on `b18b977` ([#16]),
  `c3b55e1` ([#17]), `301354a` ([#19]), `7e6d565` ([#18]), `47cf946` ([#20]),
  and `9dcf0b4` ([#21]), checked for this changelog through the GitHub
  check-runs API.
- **Xtensa image sizes:** quoted from [#4], [#6], [#8], [#13] (463,856 B,
  14.75 % of `app0`), and [#18] (498,272 B, 15.84 % of `app0`, with 80 B of
  `.rtc_slow.persistent`), which ran `espflash save-image` in local Docker
  builds with the pinned toolchain. Not reproduced for this changelog. [#18]
  measured its branch before main was merged into it; that merge brought in
  V2's host tests and `tracker-core` dev-dependency and documentation, none
  of which is linked into the image. V2 ([#16]) itself adds only those, so
  its row says "unchanged" without a new measurement, and [#20] and [#21]
  touch no firmware. CI does not build the Xtensa image yet (ROADMAP gap 3,
  milestone V1).
- **Browser checks:** the 82 headless Chromium checks for F1 are quoted from
  [#7], and the 22 headless browser assertions for the sign-in and community
  map UI (0 JavaScript, console, or CSP errors) from [#21]. Both ran
  locally. Not reproduced for this changelog, and not in CI (ROADMAP
  milestone F2).
- **Not verified at any commit:**
  - physical ESP32-S3 hardware, including everything M4 needs from it
    (RTC memory retention across deep sleep, the wake sources, the
    boot-loop sleep after real panics, and sleep current);
  - a live cellular network;
  - field power or TTFF measurements;
  - firmware-encoded requests against the real backend and database in CI
    (they ran only locally, in [#13], through `host-sim e2e --backend-url`;
    V2's shared vectors check decoding and validation, not a running
    backend);
  - automated browser tests in CI;
  - rate limiting (no endpoint returns `429`), an explicit CORS allowlist,
    and a cutoff for token-less legacy collars, which still upload without
    a collar token until it is rotated (ROADMAP gap 8, milestone B2).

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
[#20]: https://github.com/lambdaclass/pet-tracker/pull/20
[#21]: https://github.com/lambdaclass/pet-tracker/pull/21
