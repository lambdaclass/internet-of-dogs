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

Everything on `main` from `08fe8f9` to `5524664` (2026-12-11 to 2026-12-18),
plus the backend's reimplementation in Elixir ([#47], [#49], [#51], and the
cutover that removed the sources it replaced), the platform admin portal ([#53]
and its `/admin` console follow-up), and Sign in with Google and Apple
([#55] and its sign-in UI and password-removal follow-ups), which have no
rows in the [verification and size history](#verification-and-size-history)
table yet.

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
- [research/COMPARISONS.md](research/COMPARISONS.md): Internet of Dogs against
  Tractive, Fi, PitPat, Whistle (service ended 2025-08-31), Garmin, and
  AirTag, with every row labelled by its basis (vendor claim, historical,
  datasheet, or target only); a three-year total cost of ownership; where
  commercial trackers win today; and the same-collar head-to-head field-trial
  protocol for H1 and H3. Linked from `hardware-research.md` ([#10]).
- [research/backend-and-database.md](research/backend-and-database.md): the
  workload profile; TimescaleDB + PostGIS compared with ClickHouse, QuestDB,
  InfluxDB v3, and VictoriaMetrics; the BEAM runtime evaluation; how the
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
- [research/location-privacy.md](research/location-privacy.md): an audit of
  how the community pet map, as implemented on `main` at `6edd88a`, exposes
  owners' home locations, and a proposed defense. It sets out a threat model
  and privacy objectives, and reports six attack vectors (V1-V6): one rated
  Critical (the SQL prefilter runs on the real position and is cut by
  `LIMIT` before the handler filters the projected points, which the
  document says turns `limit=1` into a membership oracle on the exact
  stored fix), three High, one Medium, and one Low now but High as a design
  trap. It then surveys
  location-privacy designs and proposes four layers (an owner-scoped home
  privacy zone, Lost mode decoupled from Live, an owner-keyed secret-origin
  hexagonal grid, and a materialized community projection), with a phased
  rollout and an adversarial test plan. Nothing it proposed was implemented
  when it merged; its phase P0 landed in [#34] (see "Backend and web app,
  location privacy phase P0" below), and [#36] recorded that in the
  document, with the confirmed product decisions for P1 and P2 ([#31]).
- [research/deterministic-fault-simulation.md](research/deterministic-fault-simulation.md):
  the design rationale for V4's `host-sim vopr`: why it drives the real
  firmware and the real backend through a fault proxy, with an oracle
  independent of the mock backend; how its trace hash stays bit-for-bit
  reproducible against a live database (a fixed logical epoch, a canonical
  trace, and SplitMix64, xoshiro256** and SHA-256 written in the module);
  how forced evictions, malformed fixes and the oracle's own mutation tests
  keep it from passing vacuously; the CI seed budget; and how V4 sits
  between the V2 vectors and the V5 model. Timings and hashes are quoted
  from this changelog. Linked from [README.md](README.md),
  [ROADMAP.md](ROADMAP.md), and [firmware/README.md](firmware/README.md)
  ([#33]).
- [docs/hardware-bringup-boot-log.md](docs/hardware-bringup-boot-log.md):
  the first boot log from a physical LILYGO T-SIM7080G-S3 (ESP32-S3
  revision `v0.2`, 16 MB flash, AXP2101 chip id `0x4a`), from the
  unprovisioned bench build of `ec0a009` without cargo features, with the
  toolchain, `espflash` versions, `app0` fit, and image hashes. Capture 1 is
  a full boot after a console `reboot` on USB-C power: both watchdogs armed,
  `RtcState` restored across the software reset, the real SPI flash
  partitions mounted, every M1-M6 on-target self-test passing (over
  `SimModem`, `SimPmu`, and RAM flash), the real AXP2101 brought up, and the
  wake-cycle dry run. Capture 2 shows a Samsung 18650 at 3498 mV charging
  from USB ([#37]).
- [docs/hardware-bench-tests.md](docs/hardware-bench-tests.md): verbatim
  captures of three bench feature builds of `ec0a009` on the same board.
  `bench-wdt-test`: an induced hang reset by the `TIMG0` MWDT
  (`TG0WDT_SYS_RST`, classified `CoreMwdt0`), `RtcState` restored, and the
  reset counted as `0x0002`. `bench-panic-test`: 120 s of bench mode past
  the 45 s phase watchdog, then three button panics within 120 s recorded
  as `0x371b` and the 900 s boot-loop sleep entered (stack high-water mark
  192 B). `bench-deep-sleep`: seven consecutive wakes, six from 5 s deep
  sleeps, with `RtcState` kept, timer wakes and one early `GPIO0` wake
  reconciled against the RTC timer, and a stack high-water mark of
  42,192 B. It lists what the runs did not show ([#38]).
- [docs/live-demo.md](docs/live-demo.md): a walkthrough of the community
  map demo: prerequisites and commands, the simulator's flags, the 5 demo
  owners and 10 pets, a six-step guided tour (sign-in and **Switch user**,
  tenant isolation and the P0 privacy rules, **Report Lost** and **Mark as
  Found**, circle and polygon safe zones, history and live alerts, and a
  single collar), pre-demo checks with `simulate_community.py --verify` and
  `privacy_probe.py --verify`, reset steps, and troubleshooting. Linked from
  [README.md](README.md#try-the-live-simulation) ([#40]).
- [research/jepa-behavior-intelligence.md](research/jepa-behavior-intelligence.md):
  an exploratory proposal for temporal JEPA models over windowed IMU and
  GNSS data (activity representation, personal routines, and behavior
  change detection), after the MVP, compared against conventional
  baselines, trained and run on the backend only, and framed as behavior
  change, not veterinary diagnosis. It is not a milestone. Linked from
  [README.md](README.md), [ROADMAP.md](ROADMAP.md),
  [research/hardware-research.md](research/hardware-research.md),
  [research/firmware-architecture.md](research/firmware-architecture.md),
  and [research/backend-and-database.md](research/backend-and-database.md)
  ([#42]).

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

- A service on the BEAM (an OTP supervision tree)
  with PostgreSQL 17, TimescaleDB, and PostGIS
  (`timescale/timescaledb-ha:pg17-all`; [#2] reports `timescaledb 2.32.3` and
  `postgis 3.7.0`). A multi-stage Docker build with a non-root runtime; no
  local toolchain needed.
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
  `test` stage: the format check, warnings as errors, and the unit tests),
  `backend-e2e` (Compose stack, migration checksum and schema checks,
  `simulate_collar.py --interval 0 --verify-ws`, and an API restart to confirm
  migrations are idempotent), and `firmware-host` (`check-host.sh`).
- A backend migration runner, now `backend/lib/internet_of_dogs/db/migrations.ex`.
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
  against a hand-written backend copy of `tracker-core`'s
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
    `set_ldo_voltage` (BLDO1 locked at 3300 mV; 1800 mV since [#39], see
    Fixed), the `init_t_sim7080g_s3`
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
  - Optional build-time `INTERNET_OF_DOGS_*` provisioning with token redaction
    (`src/provisioning.rs`).
  - In `src/main.rs`: the real `Axp2101::init_t_sim7080g_s3()`, the M3
    on-target self-tests, and a provisioned wake loop alongside a safe
    unprovisioned bench mode.
- Verified on the host, locally against the Dockerized backend
  (`host-sim e2e --backend-url`), and by a Docker Xtensa cross-compile only.
  Not yet run on physical ESP32-S3 hardware or a cellular network. Deep
  sleep and RTC memory persistence came later, in M4 ([#18]). Since [#37]
  and [#39], this firmware has booted on one physical board and its modem
  has registered on a live network, but through a diagnostic's own AT
  loop, not this code's `ModemSession` path (see "Verification and size
  history").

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
- Backend: the protocol vector tests (21 at the time; now
  `test/internet_of_dogs/protocol_vectors_test.exs`). The
  backend decodes and validates the firmware's bytes to the same values,
  agrees on every response's `config`, and checks its bounds, defaults,
  battery thresholds and alerts, and the status codes it emits against the
  same files.

**Hardware, dev-kit prototype enclosure** ([#19]; details in [hardware/enclosure/prototype/README.md](hardware/enclosure/prototype/README.md))

- `hardware/enclosure/prototype/`: a parametric OpenSCAD draft
  (`internet-of-dogs-case.scad`), a two-part shell for the LILYGO T-SIM7080G-S3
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
  are all unverified. Since [#38], one bench board has kept `RtcState`
  across six deep sleeps, woken on the timer and on `GPIO0`, and entered
  the boot-loop sleep after three real panics; the `GPIO6` and `GPIO3`
  wakes, the 1,000-wake soak, and sleep current are still unverified.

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
  `crypto:pbkdf2_hmac/5` (no third-party NIFs). A login with an unknown
  email still costs a full derivation, so timing does not reveal which
  emails have accounts.
- Sessions: a `pts_` token (32 random bytes; only its SHA-256 is stored;
  7-day expiry), returned in the body and as an HttpOnly, `SameSite=Lax`
  `pt_session` cookie (`Secure` with `COOKIE_SECURE`). Requests send
  `Authorization: Bearer pts_...` or the cookie. A cookie-authenticated
  write whose `Origin` does not match its `Host` gets `403`, and so does a
  WebSocket upgrade with a mismatched `Origin`.
- Configuration: `APP_ENV`, `DEMO_MODE`, and `COOKIE_SECURE`. With
  `APP_ENV=production`, the API refuses to start if `SECRET_KEY_BASE` is
  unset, shorter than 32 characters, or the development value. [#20] and
  [backend/README.md](backend/README.md#configuration) said it also refused
  `DEMO_MODE=true`, but `config.check_production` did not check it until
  [#25] added that check (see Fixed).
- Tenant isolation: every dashboard REST route and both WebSocket routes
  require an owner session (`401` otherwise; collar `ptk_` tokens are not
  accepted). Another owner's device answers like a missing one (`404`),
  `GET /api/v1/devices` lists only the caller's devices, and the pub/sub module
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
  [#34] replaced the fuzzing, the link between Lost and `live`, and the
  `owner_display_name` field (see Changed).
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

**Verification, Milestone V4** ([#23]; details in [firmware/README.md](firmware/README.md#deterministic-fault-simulation-host-sim-vopr))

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
  - seeds and trace hashes in the job summary;
  - on `main`, red with `401` on `5f8f646` and `a73fef9`, green since [#26]
    gave `host-sim` an owner session (see Fixed).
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

**Firmware, Milestone M5 (software half; hardware validation pending)** ([#22]; details in [firmware/README.md](firmware/README.md#provisioning))

- Runtime provisioning: `storage::provisioning::ProvisioningData` (device
  id, `ptk_` token, backend URL, an APN of at most 63 characters, and the
  CA certificate name) in the `config` partition. `Debug` and `Display`
  print the token as `<redacted, 68 chars>`, and a token-like value is
  refused in every other field.
- `storage`: a `no_std` SHA-256 (checked against the NIST vectors); the CA
  certificate stored in up to 8 chunks of 384 B (3,072 B) with a metadata
  record committed last, and a sync marker for the copy in the modem;
  `tests/config_power_loss.rs`, which cuts power at every flash operation of
  a multi-record `config` workload (2 x 906 crash replays).
- `storage::console::ProvisioningConsole`: a line-oriented `no_std` console
  (`help`, `status`, `set-device`, `set-token`, `set-url`, `set-apn`,
  `set-ca-name`, `begin-ca`, `discard`, `save`, `wipe confirm`, `reboot`)
  that never echoes the token. The board serves it over USB-Serial-JTAG
  (`src/console_io.rs`): always in unprovisioned bench mode, and on a
  provisioned collar for 60 s after a button wake on USB power.
- `sim7080g`: `ModemSession::provision_ca_cert` brings the modem to `Idle`
  through the typestate, uploads and converts the CA certificate
  (`AT+CFS*`, `AT+CSSLCFG`), and recovers the modem on failure. The board
  (`src/ca_sync.rs`) runs it before the wake cycle only when the stored
  certificate's name or SHA-256 differs from the last upload, and skips it
  on a critical battery.
- `host-sim provision` and `inspect-config`: a verified 64 KiB `config`
  image for `espflash write-bin 0x610000`. `tests/provisioning.rs` (6 tests)
  checks that no output contains the token or any 16-character window of
  it.
- Board crate: three M5 on-target self-tests (`config_provisioning`,
  `console_flow`, `session_ca_provision`).
- Verified on the host and by a Docker Xtensa cross-compile only. Not yet
  run on physical ESP32-S3 hardware or a cellular network: console
  provisioning over USB, the CA upload into a real SIM7080G, and mode
  switching against a live backend are all unverified. Since [#39], bench
  builds on one board have read their provisioning record from the `config`
  partition; those three items are still unverified.

**Firmware, Milestone M6 (software half; hardware bring-up and 72 h soak pending)** ([#27]; details in [firmware/README.md](firmware/README.md#watchdogs-brown-out-and-ota-m6))

- `storage::ota`: a dual-slot OTA engine in the ESP-IDF layout (`app0`,
  `app1`, and the 8 KiB `otadata` partition), generic over any NOR flash.
  - `OtaSlot`, `OtaImageState` (`New`, `PendingVerify`, `Valid`, `Invalid`,
    `Aborted`, `Undefined`), and `OtaSelectEntry`, the 32 B
    `esp_ota_select_entry_t`. `otadata_crc32` is ESP-IDF's CRC-32 of the
    `ota_seq` bytes, with an initial value of 0 (so not the IEEE CRC-32),
    checked against esp-bootloader-esp-idf 0.6.0's vectors. As in the
    bootloader, the valid, bootable copy with the highest `ota_seq` is
    active, and the second copy wins a tie.
  - `OtaDataStore`: `inspect`; `check_update_allowed`, which refuses an
    update while the running slot is still `New` or `PendingVerify`,
    because the other slot then holds the image a rollback boots;
    `select_next_slot`, which activates a slot by rewriting only the
    inactive copy; `confirm_boot`, `mark_current_valid`, and
    `mark_current_invalid_and_rollback`, which refuses a rollback that is
    not certain to boot the other slot; and `simulate_bootloader_boot`, a
    host model of the ESP-IDF v5 bootloader with rollback enabled, writes
    included, which only the tests and `host-sim` call.
  - `OtaWriter`: refuses to target the running slot before any flash
    access, checks the `0xE9` image magic, erases each sector right before
    its first write, and verifies the SHA-256 on the stream and again on a
    full read-back from flash. Any failure leaves `otadata` untouched.
  - `tests/ota_power_loss.rs`: a power cut at every flash write and erase
    of seven `otadata` operations (two activations, a confirmation, two
    forced rollbacks, and the bootloader's own `New` to `PendingVerify` and
    `PendingVerify` to `Aborted` writes), in all three tear modes, once with
    1-byte and once with 4-byte reads (2 x 42 crash replays). After every
    cut, the simulated bootloader must boot a slot that holds a complete,
    verified image. The file also cuts power during an image write.
- `sim7080g`: HTTPS `GET` downloads.
  - `Modem<T, C, CellularActive>::http_get_with` sends
    `AT+SHREQ="<path>",1` (`HttpMethod::Get`, defined since M0 but unused
    until now; `HttpMethod::as_str` is new) and streams the body in 512 B
    `AT+SHREAD` blocks into a new `DownloadSink`, which may `.await`
    between two blocks. A body above the caller's `max_bytes` is refused
    from its announced length before any of it is read; there is no 16 KiB
    scan cap; `AT+SHDISC` is sent before the request and before returning,
    success or not. Every `BodySink` is also a `DownloadSink`.
  - `ModemSession::http_get_stream` takes the modem from any state through
    `Idle` to `CellularActive` and back to `Idle` whether the download
    worked or not, keeping RF exclusivity, and recovers it if the detach
    fails.
  - `SimModem` serves `GET` with a configurable status and body (`SimBody`:
    fixed bytes, or a generated ESP app image of any length) and can drop
    the PDP context mid-download or corrupt one byte of the body.
- Board crate (`boards/lilygo-t-sim7080g-s3`):
  - `src/watchdog.rs`: a two-layer hardware watchdog, armed on every boot
    before the boot is inspected. The phase watchdog (`TIMG0` MWDT, 45 s,
    `ResetSystem`) is fed at every progress boundary. The wake ceiling (the
    RTC watchdog, 300 s, `ResetCore`) is configured after `enable()`, which
    would otherwise select a reset that loses RTC slow memory, and only
    `AttendedWatchdogs`, lent to bench mode and the USB maintenance window,
    can feed it, so a provisioned wake cannot. Both are disabled before deep
    sleep and before an intentional software reset.
  - `src/flash.rs`: the `otadata`, `app0`, and `app1` partitions, matched on
    their raw type and subtype; the booted slot, from `booted_partition()`;
    and a guard that refuses the app partitions while
    `esp_storage::flash_encryption()` reports encryption on, because the OTA
    writer only writes plaintext.
  - `src/ota.rs`: `OtaBootGate`, which forces a full boot while the running
    image is `PendingVerify` or `New`, then marks it `Valid` if every
    self-test passed, the PMU came up, and the stores mounted, or `Invalid`
    followed by `software_reset` into the previous slot; and
    `apply_ota_from_modem`, which downloads into the inactive slot,
    verifies the image, and activates it. No production path calls it yet.
  - `src/stack.rs`: `StackMonitor`, a sampling stack high-water monitor
    without `unsafe`, logged before every sleep.
  - The `bench-wdt-test` and `bench-ota-rollback-test` features, and two
    M6 on-target self-tests (`ota_lifecycle`, `session_http_get`).
- `host-sim`: `tests/ota.rs` (7 tests). A cellular OTA download over
  `SimModem` into the inactive slot, checked by the read-back SHA-256,
  activated, and confirmed from `PendingVerify` to `Valid` by the boot
  gate, with a second update refused while the first is unconfirmed; a
  failed boot gate rolled back; an image that hangs before its gate rolled
  back after the watchdog reset; six bad downloads (a byte corrupted in
  transit, a wrong expected SHA-256, a body that is not an ESP image, one
  larger than the slot, a PDP drop mid-download, and a `404`) that leave
  `otadata` untouched; a bit flipped in flash caught by the read-back; and
  `RtcState`, the queue, and the config surviving watchdog and brown-out
  resets, including a brown-out torn into a queue write in every tear mode.
  The `deep_sleep` model gains `SimChip::brownout` for it.
- [firmware/README.md](firmware/README.md#watchdogs-brown-out-and-ota-m6):
  the watchdogs, brown-out handling, OTA and its boot gate, the stack
  monitor, and the streaming `GET`; a table of one wake's timeouts against
  the 300 s ceiling; the two bench features; and a production flash
  encryption guide with its eFuse warnings.
- Verified on the host and by a Docker Xtensa cross-compile only. Not yet
  run on physical ESP32-S3 hardware: a watchdog or brown-out reset, an OTA
  update or rollback, and the stack high-water marks are all unverified.
  Since [#38], one bench board has shown an MWDT reset of an induced hang
  and two bench-path stack high-water marks; a brown-out reset, the 300 s
  RWDT ceiling firing, an OTA update or rollback, and stack marks from
  provisioned wakes are still unverified. Rolling back an image that hangs or panics before its boot gate needs a
  bootloader built with `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`, which
  ESP-IDF leaves off by default; whether the one espflash bundles has it is
  unconfirmed. The backend has no firmware endpoint yet, and flash
  encryption stays off until the OTA writer, `otadata`, and the `config`
  store use encrypted `esp-storage` reads and writes.

**Verification, Milestone V5** ([#28], merged as `03568b5`; details in [formal/README.md](formal/README.md))

- [formal/InternetOfDogsProtocol.tla](formal/InternetOfDogsProtocol.tla): a TLA+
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
- `formal/InternetOfDogsProtocol.cfg`: 3 fixes, a 2-fix queue and batches, 2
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
  Its first GitHub Actions run, on `03568b5`, is green.
- [formal/README.md](formal/README.md): how to run it, the bounds, the
  properties, the fairness assumptions, a table mapping every spec action to
  the firmware and backend code, the variants with their measured counts,
  and the limitations.

**Backend and web app, Milestone B3 (polygon safe zones and external alert delivery)** ([#29], [#32]; details in [backend/README.md](backend/README.md#alert-delivery-web-push-mobile-push-and-webhooks))

- Migration `005_polygon_safe_zones.sql` ([#29]): `safe_zones.shape`
  (`circle`, the default, or `polygon`), `boundary GEOGRAPHY(POLYGON, 4326)`
  with the partial GiST index `idx_safe_zones_boundary_gist`, nullable
  circle columns, and `safe_zones_shape_fields_check`, which requires
  exactly the circle columns for a circle and exactly `boundary` for a
  polygon. Existing circles migrate in place.
- Polygon safe zones ([#29]): `POST` and `PATCH` on
  `/api/v1/devices/:id/safe-zones` accept `"shape": "polygon"` with a
  closed ring of `{lat, lng}` vertices; circle payloads are unchanged.
  `domain/polygon` validates the ring (closed, 4 to 256 entries,
  coordinates in range, no repeated vertex, no crossing, touching or
  folding edges, non-zero area, less than 180 degrees of longitude, a ring
  across the antimeridian unwrapped first), then PostGIS checks
  `ST_IsValid` and an area below half the Earth and stores the ring
  counter-clockwise; either failure returns `400`. On `PATCH`, the other
  shape's fields or a `shape` change return `400`, and new vertices or a
  change of `active` reset the zone's geofence state.
- Geofencing on polygons ([#29]): `ST_Covers` and `ST_Distance` on the
  geography, through the same out-of-order-safe `safe_zone_states` and
  `geofence.decide` state machine as circles; an exit alert gives the
  distance outside the boundary.
- Web app ([#29]): `polygon.js`, a DOM-free ES module with the server's ring
  rules, and a **Circle | Polygon** selector in the safe-zone editor (locked
  while editing a zone): vertices placed by click, dragged, inserted at edge
  midpoints, and removed by right-click; **Undo point**, **Clear points**,
  and **Close shape**; live red feedback for an invalid ring; `L.polygon`
  rendering. Rendering stays DOM-only under the unchanged CSP. Verified by
  31 fixtures against `polygon.js` and 14 headless browser checks (Brave
  over CDP), run locally and reported in [#29]; neither is checked in or in
  CI (ROADMAP F2).
- Tests ([#29]): the new `polygon_test`, more cases in
  `safe_zone_test`, and a 240-trial seeded property test in
  `geofence_test`: random point sequences, with out-of-order and
  duplicate timestamps, over concave L and U rings near Buenos Aires and
  across the antimeridian near Fiji, each in both orientations, must raise
  exactly the alerts of a reference model. It runs over the pure
  `polygon.contains`, not PostGIS.
- Migration `006_alert_deliveries_push_and_webhooks.sql` ([#32]):
  `push_subscriptions` (unique per owner and endpoint), `webhooks` (name,
  URL, secret, `active`), and `alert_deliveries`, one row per alert,
  channel, and target (`UNIQUE (alert_id, channel, target_id)`), with the
  alert id as `idempotency_key`, `status` (`pending`, `delivered`,
  `dead_letter`), the attempt count, `max_attempts`, the next attempt time,
  and the last status code and error.
- Transactional outbox ([#32]): the ingestion transaction that stores an
  alert also inserts a `pending` delivery for each of the owner's push
  subscriptions and active webhooks; the telemetry handler wakes the
  delivery worker after the commit. All four alert types are delivered.
- The delivery worker ([#32]), a supervised OTP actor: it leases up to
  16 due deliveries at a time (`FOR UPDATE SKIP LOCKED`, a 60 s lease) and
  sends them with OTP `httpc` (10 s timeout, redirects never followed,
  peers verified against the system CA store). A `2xx` is `delivered`;
  `408`, `425`, `429`, `5xx`, or a transport error is retried after
  `DELIVERY_RETRY_BASE_MS x 2^(attempts - 1)`, at least `Retry-After`, at
  most 5 minutes; after `DELIVERY_MAX_ATTEMPTS` attempts, or on any other
  `3xx` or `4xx`, the delivery is `dead_letter`; a Web Push `404` or `410`
  also deletes the subscription.
- Web Push ([#32]): RFC 8292 VAPID (an ES256 JWT with a raw `R || S`
  signature, `aud` the endpoint's origin, 12 h expiry) and RFC 8291
  `aes128gcm` encryption with a fresh P-256 key and salt per message,
  checked against the RFC 8291 Appendix A vector, all through OTP `crypto`
  (no third-party NIF). `Topic` is
  the alert id without dashes. Without VAPID keys, the API generates a pair
  at every start outside production and disables Web Push with
  `APP_ENV=production`.
- Webhooks ([#32]): every attempt carries `X-Internet-Of-Dogs-Timestamp`,
  `X-Internet-Of-Dogs-Delivery-Id` and `Idempotency-Key` (both the alert
  id), and `X-Internet-Of-Dogs-Signature: sha256=<hex HMAC-SHA256 of
  "<timestamp>.<body>">`
  keyed with the webhook's `whsec_` secret, which is returned only on
  creation and on rotation, with `Cache-Control: no-store`.
- Owner routes ([#32]; `401` without a session, `404` across owners):
  `GET /api/v1/push/vapid-public-key`; `GET` and `POST
  /api/v1/push/subscriptions`, `DELETE /api/v1/push/subscriptions/:id`;
  `GET` and `POST /api/v1/webhooks`, `PATCH` and `DELETE
  /api/v1/webhooks/:id`, `POST /api/v1/webhooks/:id/rotate-secret`; and
  `GET /api/v1/deliveries` (filters `alert_id`, `status`, `limit`).
- Configuration ([#32]): `VAPID_PUBLIC_KEY`, `VAPID_PRIVATE_KEY`,
  `VAPID_SUBJECT`, `DELIVERY_RETRY_BASE_MS` (default 2000),
  `DELIVERY_MAX_ATTEMPTS` (5), `DELIVERY_POLL_MS` (1000), and
  `ALLOW_INSECURE_DELIVERY_URLS`, which allows `http://` delivery URLs and
  is on by default outside `APP_ENV=production`. A delivery URL must be
  absolute, at most 2048 characters, with a host and no credentials or
  fragment; it is not checked against private, loopback, or link-local
  addresses (ROADMAP B3).
- [scripts/verify_deliveries.py](backend/scripts/verify_deliveries.py)
  ([#32]): a standard-library fake receiver and five scenarios: webhook
  retries (`500`, `429`, `200`) with valid signatures; Web Push retries
  (`503`, `201`) with a verified VAPID JWT and a well-formed `aes128gcm`
  body; each alert processed exactly once; a dead letter after the last
  attempt; a `410 Gone` subscription deleted; and tenant isolation of the
  new routes.
- Tests ([#32]): the new `vapid_test`, `web_push_test`, `webhook_test`,
  `push_subscription_test`, and `delivery_test`, which drives retries, a
  lost response, dead letters, and `410` removal against the in-memory
  `fake_receiver`; more `config_test` cases; and the 10 new routes in
  `router_test`.

**Backend and web app, location privacy phase P0** ([#34]; details in [backend/README.md](backend/README.md#sharing-and-the-community-map) and [research/location-privacy.md](research/location-privacy.md))

- Migration `007_community_privacy_hardening.sql`: `owners.community_handle`
  (`NULL`, or 1 to 40 trimmed characters); `devices.map_visibility`
  defaulting to `lost_only`; an explicit lost report (`is_lost`,
  `lost_since`, `lost_expires_at`, kept consistent by `devices_lost_state`);
  and the materialized public projection (`community_lat`, `community_lng`,
  `community_location`, `community_recorded_at`, `community_is_lost`,
  `community_is_approximate`, `community_radius_m`), with range checks and
  three `CHECK` constraints: `devices_community_projection_consistent`
  (all set or all empty), `devices_private_never_published`, and
  `devices_lost_only_guard` (a `lost_only` device is published only while
  lost). The partial GiST index `idx_devices_published_location_gist` on
  `community_location` replaces `idx_devices_community_location_gist` on
  the real `last_location`.
- A materialized community read path: every write that can change what
  other owners see (an upload that advances the last fix, a sharing
  change, a lost report, a found) recomputes the projection in its
  transaction, and `GET /api/v1/community/pets` selects, filters, orders,
  and limits only the `community_*` columns, with exact spatial predicates
  and no post-filter. The SQL `LIMIT` oracle on the real position (V1 in
  the research document) is closed by construction.
- Lost reports: `POST /api/v1/devices/:id/lost` (optional
  `{"ttl_hours": N}`, `N` in 1 to 168, default 24) reports a pet lost,
  switches the collar to `live`, and publishes its exact position unless it
  is `private`; a second report renews it. `DELETE /api/v1/devices/:id/lost`
  marks it found and returns a pet still in `live` to `normal`. A report
  stops counting at `lost_expires_at`.
- Approximate positions are static anchors: one per owner and ~150 m cell,
  derived with the domain-separated key
  `HMAC-SHA256(SECRET_KEY_BASE, "community-location-v1")`, within 150 m of
  the fix and with no time bucket, so repeated reports from one cell all
  show the same point.
- Change-only community updates: ingestion leaves `community_recorded_at`
  unchanged and sends no WebSocket frame when a pet that is not lost stays
  in the same projected cell.
- `PATCH /api/v1/auth/me` sets or clears the owner's community handle. A
  community pet carries a nullable `owner_handle` instead of
  `owner_display_name`, and changing the handle re-publishes the owner's
  pets.
- Web app: in the inspector, **Report Lost** (with a confirmation) and
  **Mark as Found**, separate from the private `Live` tracking mode; an
  optional **Community handle** form in the account bar; and another
  owner's pet labeled by its name alone when `owner_handle` is `null`.
  Rendering stays DOM-only.
- [scripts/privacy_probe.py](backend/scripts/privacy_probe.py) `--verify`: a
  victim, a Sybil, and an attacker account run five adversarial checks from
  the research document: T1a, community responses byte-identical whatever
  the victim's real fix; T1b, a `limit=1` binary search over boxes and
  circles that converges only to the published anchor; T5, `live` tracking
  that publishes nothing; T6, new devices `lost_only`; and T7, one frame
  for a pet resting in one cell. [#34] reports that it caught each of 5
  deliberately broken server builds (a real-location filter, ordering by
  the real timestamp, Live coupled to Lost, a `community` default, and a
  frame per upload); those builds are not in the repository or in CI.
- Tests: `community_test` rewritten around the anchors (keyed by owner,
  different per cell, within 150 m, repeated fixes converging to one
  anchor), change detection, lost reports and their expiry, and Live
  decoupled from Lost, with new cases in `device_test`, `owner_test`,
  `pubsub_test`, `router_test`, and `migrations_test`: 409 backend tests,
  4 more than before.

**Firmware, hardware bring-up diagnostics** ([#39], [#41]; details in [firmware/README.md](firmware/README.md#bench-features-unprovisioned-builds) and [docs/hardware-modem-diagnostic.md](docs/hardware-modem-diagnostic.md))

- `axp2101` ([#39]): read-only `Axp2101::read_register` and
  `read_bringup_registers`, which fill a `BringupReadback` (`readback.rs`)
  with one plain read of each of the eight registers that
  `init_t_sim7080g_s3` configures, with no write path and no way to name
  DC1's voltage register. Pure decoders give each rail's state and voltage
  and the TS and battery ADC channels, and `baseline_checks` and
  `matches_baseline` compare them with the expected bring-up state.
  `real_t_sim7080g_s3_readback_matches_the_baseline` pins the eight bytes
  read from the real PMU.
- Board crate ([#39]): the `bench-modem-test` feature
  (`src/modem_diag.rs`), one live diagnostic per boot before bench mode:
  the PMU readback; SIM7080G power-on through PWRKEY; `AT+CPIN?`,
  `AT+CEREG?`, `AT+CSQ`, `AT+CPSI?`, `AT+COPS?`, and a PDP context
  (`AT+CNACT`) with the provisioned APN; cellular RF off (`AT+CFUN=0`,
  checked with `AT+CFUN?`), then BLDO2 and the GNSS engine, polled with
  `+CGNSINF` every 2 s; a graceful `AT+CPOWD=1`; and a second readback.
  It logs millisecond timings, redacts identifiers of 14 or more digits,
  and drives the modem with its own AT loop, not `ModemSession`. [#41] adds
  the parsed HPA (`hpa=`) to its GNSS summary.
- [docs/hardware-modem-diagnostic.md](docs/hardware-modem-diagnostic.md):
  two redacted runs on the board of [#37] and [#38], with a consumer
  Movistar Argentina SIM.
  - Run 1 ([#39]; indoors, 2026-12-18T03:47Z, a build of [#39]'s branch
    before the BLDO1 fix): BLDO1 read 1800 mV (see Fixed) and every other
    value matched. The SIM7080G (`SIMCOM_SIM7080`, revision
    `1951B17SIM7080`) booted 2,183 ms after the PWRKEY pulse, registered
    Home on LTE Cat-M1 (`722-07`, band 28, `-51 dBm`) in 36.6 s, activated
    a PDP context in 369 ms, started GNSS with cellular RF off (0
    satellites indoors in 120 s), and powered down gracefully. A table
    compares the measured AT timings with the driver's budgets and
    `SimModem`'s defaults.
  - Run 2 ([#41]; outdoors, 2026-12-18T14:08Z, `a575dc1`):
    `bring-up baseline PASS (DC1 never written)` before and after the
    modem session, registration in 1,726 ms, a PDP context in 442 ms, and
    the first real GNSS fix 28.0 s (28,035 ms) after `AT+CGNSPWR=1`, with 6
    satellites in view and HPA 35.8 m, then 22.3 m and 15.9 m. It also
    showed the 18-field `+CGNSINF` layout (see Fixed).
- Verified by hand on one board, not in CI: these runs exercised no
  `ModemSession`, no data over the PDP context, and no HTTP/TLS upload.

**Backend, reimplementation in Elixir and Phoenix** ([#47], [#49], [#51], and the cutover; details in [backend/README.md](backend/README.md#implementation-notes))

- The backend is now Elixir 1.20 on Erlang/OTP 28.5: Phoenix 1.8 (router
  and controllers only; no LiveView, HTML views, asset pipeline, or Node) on
  Bandit, Ecto SQL with Postgrex (explicit parameterised SQL, no Ecto
  schemas or Ecto migrations), `Phoenix.PubSub` and `WebSockAdapter` for
  live updates, and Jason. Web Push (RFC 8291/8292) and HMAC-SHA256
  webhooks use only OTP's `:crypto`, `:public_key`, `:ssl`, and `:httpc`.
  It ships as a `mix release` in a 38.8 MB `alpine:3.25.1` runtime image
  (measured on the cutover tree; [#47] quotes 38.2 MB).
- Same wire protocol, JSON bytes, status codes, error messages, SQL,
  migrations, and environment variables as the implementation it replaced,
  so existing databases and accounts keep working: the migration runner
  keeps the `schema_migrations` table, advisory lock key, checksums, and
  log lines. Each step was diffed against a running stack of that
  implementation: [#49] quotes 179 HTTP requests and 46 WebSocket frames
  with 0 differences, and [#51] 217 API responses, 15 `alert_deliveries`
  rows, and 19 delivery requests with 0 differences.
- In steps: [#47] the Mix project, Docker and Compose, configuration,
  migrations, domain modules, `GET /health`, the live map, and telemetry
  ingestion (259 tests, quoted); [#49] owner auth and sessions, the
  dashboard API, the community map, and WebSockets (423 tests, quoted);
  [#51] Web Push subscriptions, webhooks, the delivery log, and the
  `DeliveryWorker` (516 tests, quoted). Until the cutover the project lived in
  `backend_elixir/`, with its own `elixir-unit` and `elixir-e2e` CI jobs.
- Cutover: `backend/` is the Elixir project (`mix.exs`, `config/`, `lib/`,
  ExUnit `test/`), with `priv/migrations/`, `priv/static/`, `scripts/`, and
  `docker-compose.yml` unchanged. 516 backend unit tests (measured: `docker
  build -f backend/Dockerfile --target test .`, 0 failures, 0 warnings),
  against the 409 of the suite it replaced. On the cutover tree, every
  `backend-e2e` check (schema, `401`/`404`, `simulate_collar.py --verify-ws`,
  `simulate_community.py --verify`, `privacy_probe.py --verify`,
  `verify_deliveries.py`, restart idempotency) and `vopr-e2e` (5 seeds x 50
  wakes, determinism and concurrency checks; 383 telemetry rows, 383
  distinct, 7 devices, 0 future-dated) passed locally against the Compose
  stack.

**Backend and web app, platform admin portal** ([#53] and its `/admin` console follow-up; details in [backend/README.md](backend/README.md#platform-admin) and [docs/live-demo.md](docs/live-demo.md#showing-the-platform-admin-console-admin))

- Platform admins: migration `008_admin_roles_and_audit` adds `owners.role`
  (`owner` or `admin`) and the `admin_audit_logs` table. Accounts listed in
  `ADMIN_EMAILS` (comma-separated, validated at startup) become admins when
  they register, and existing ones are promoted when the API starts
  (logged). Nothing demotes automatically, and the API refuses to demote the
  last admin (`409`). The owner JSON and the demo account list carry `role`
  ([#53]).
- Admin API ([#53]): 11 routes under `/api/v1/admin/*`. They give a
  platform overview, owner and device listings with search, filters, paging
  and details, the delivery log, and the audit log. Each device has an
  operational status (`online`, `stale`, `offline`, `never_seen`) from the
  age of its last fix against the collar's expected cadence. Four support
  actions are audited in the same transaction as the change: changing a
  role, revoking all of an owner's sessions, clearing a lost report (with
  the owner's own rules and live updates), and retrying a dead-lettered
  delivery. Every route needs an admin session (`401`, `403`, cross-origin
  writes refused), every response is `cache-control: no-store`, and no
  response carries a password hash, token, webhook secret, or push key.
- Admin console (follow-up): `GET /admin` serves a zero-build page
  (`admin.html`, `admin.css`, `admin.js`, `admin-api.js`) with the live
  map's Content Security Policy, SRI-pinned Leaflet 1.9.4, and no HTML
  string sinks. It has a sign-in gate (a one-click demo admin with
  `DEMO_MODE`, a `403` card for other owners), six KPIs, a Fleet Map of
  every collar by status with lost pets highlighted, Members, Pets &
  Collars, Deliveries and Audit Log tabs with search, filters and paging, a
  details panel whose support actions ask for confirmation, and
  auto-refresh. A platform admin's live map has an **Admin** link, and the
  demo account list shows admins first with an Admin badge.
- Scripts: `scripts/verify_admin.py` ([#53], extended in the follow-up to
  `GET`/`HEAD /admin` and the console assets) checks access control, the
  bootstrap, the reads, the support actions, and the audit trail end to
  end. `scripts/simulate_community.py --with-admin` seeds the demo admin
  `admin@demo.local` (the stack must list it in `ADMIN_EMAILS`).
- 563 backend unit tests (measured on the follow-up tree: `docker build -f
  backend/Dockerfile --target test .`, 0 failures, 0 warnings; [#53]
  quotes 561). On that tree, `simulate_collar.py --verify-ws`,
  `simulate_community.py --verify` (also with `--with-admin`),
  `privacy_probe.py --verify`, `verify_deliveries.py`, and
  `verify_admin.py` passed locally against the Compose stack.

**Backend and web app, Sign in with Google and Apple** ([#55] and its sign-in UI and password-removal follow-ups; details in [docs/oauth-setup.md](docs/oauth-setup.md) and [backend/README.md](backend/README.md#sign-in-with-google-and-apple))

- OpenID Connect sign-in ([#55]): `GET /api/v1/auth/providers`,
  `GET /api/v1/auth/oauth/:provider/start` and the Google (`GET`) and Apple
  (`form_post`) callbacks, with PKCE, a single-use 10-minute `state`, a
  nonce, the `pt_oauth_tx` double-submit cookie, RS256 id_token checks
  against cached and rate-limited JWK Sets, and a fresh ES256 client secret
  for every Apple token request. Migration `009_oauth_identities` makes
  `owners.password_hash` nullable and adds `owner_identities` and
  `oauth_transactions`. The first sign-in creates a passwordless account
  (an admin when its email is in `ADMIN_EMAILS`); a provider-verified email
  links a second provider to the same account; Apple Private Relay
  addresses never become display names. New settings: `PUBLIC_BASE_URL`,
  `GOOGLE_*`, `APPLE_*`, the test-only `GOOGLE_OIDC_BASE_URL` /
  `APPLE_OIDC_BASE_URL`, and `DEV_AUTH_ENABLED`.
- Sign-in UI (follow-up): `/` and `/admin` offer **Continue with Google**
  and **Continue with Apple** (and, with `DEMO_MODE`, one-click demo
  logins through the passwordless `POST /api/v1/auth/demo-login`) instead
  of the password forms, and show a fixed message for each
  `?auth_error=` code.
- Password removal (follow-up): Google and Apple are the only sign-in.
  `POST /api/v1/auth/register` and `POST /api/v1/auth/login` are removed
  (`404`). `POST /api/v1/auth/dev-session` (only with
  `DEV_AUTH_ENABLED=true`, `404` otherwise and always in production)
  creates or signs in to a passwordless account for local scripts and the
  VOPR; it ignores a `role` in the body and refuses a cross-origin
  `Origin`. With `APP_ENV=production` the API now also refuses to start
  without a Google or Apple provider
  (`At least one OAuth provider (Google or Apple) must be configured when APP_ENV=production`),
  and `PUBLIC_BASE_URL` must always be `https://`. The six `scripts/*.py`
  and `host-sim` (`e2e` and `vopr`, live and mock backends) sign in through
  `dev-session`; `simulate_collar.py --owner-password`,
  `verify_admin.py --admin-password` and the `demo-pet-tracker` demo
  password are gone. New guide: [docs/oauth-setup.md](docs/oauth-setup.md)
  (Google Cloud and Apple Developer setup, settings, production checks,
  troubleshooting).

**Backend, Milestone B2 hardening** (details in [backend/README.md](backend/README.md#rate-limits))

- Rate limits, `429` with `Retry-After`: `TELEMETRY_UPLOADS_PER_MINUTE`
  (default 1200) per collar token on both upload routes, or per named device
  for a request without a token; `AUTH_REQUESTS_PER_MINUTE` (default 300) per
  client address on the sign-in routes and per owner on `/api/v1/auth/me`.
  `protocol/vectors/status_outcomes.json` lists `429` among the statuses of
  the upload routes; the firmware already treated it as transient.
- `CORS_ALLOWED_ORIGINS`: an explicit CORS allowlist, empty by default and
  without wildcards. The same-origin checks on cookie writes, public writes
  and WebSocket handshakes are unchanged.
- The route authentication tests classify every route of the router's table as
  public, a collar upload or an owner route, and check each class.

### Changed

- **Breaking for collars registered before migration `003`:** a device without
  a stored collar token can no longer upload. Both telemetry routes answer
  `401` with `WWW-Authenticate: Bearer` until its token is rotated, with no
  grace period. [backend/README.md](backend/README.md#token-less-legacy-collars)
  has the query that lists the affected devices and how to recover them.
- The project and repository were renamed from `pet-tracker` to
  `internet-of-dogs` (GitHub redirects the old URLs). The code follows:
  the Elixir application, release, and modules (`:internet_of_dogs`,
  `InternetOfDogs`, `InternetOfDogsWeb`, `/app/bin/internet_of_dogs`); the
  Compose project and database defaults (`internet-of-dogs`,
  `internet_of_dogs` / `internet_of_dogs_dev`); the webhook headers
  (`X-Internet-Of-Dogs-*`) and `User-Agent`
  (`internet-of-dogs-webhooks/1.0`); the default `VAPID_SUBJECT`; the web
  app and admin console titles and manifest (`Internet of Dogs`); the
  firmware's build-time variables (`INTERNET_OF_DOGS_*`), boot banner, and
  console greeting; and the TLA+ module (`InternetOfDogsProtocol`). Token
  and cookie prefixes (`ptk_`, `pts_`, `pt_session`, `whsec_`), the flash
  magic bytes (`PT`, `PTSM`, `PTRT`), and the SQL migrations are unchanged,
  so existing tokens, sessions, flash records, and migration checksums stay
  valid. Webhook receivers must read the new headers, and a stack created
  before the rename needs its old Compose project name and credentials
  ([backend/README.md](backend/README.md#upgrading-a-stack-created-before-the-rename)).
- CI `backend-e2e` starts the stack with `DEV_AUTH_ENABLED=true` for the
  simulators and checks that `POST /api/v1/auth/register` and `/login`
  answer `404`. It runs `scripts/verify_oauth.py` against its fake OpenID
  provider with `DEV_AUTH_ENABLED=false` (so `dev-session` must be `404`)
  and again with `DEMO_MODE=true DEV_AUTH_ENABLED=true`, and checks that
  `APP_ENV=production` refuses to start without a provider, with
  `DEMO_MODE`, `DEV_AUTH_ENABLED`, an OIDC endpoint override, or an
  `http://` `PUBLIC_BASE_URL`. `vopr-e2e` starts its stack with
  `DEV_AUTH_ENABLED=true` (the password-removal follow-up of [#55]).
- CI `backend-e2e` starts the stack with `ADMIN_EMAILS=ci-admin@example.com`,
  checks the migration `008` schema, expects `401` from an unauthenticated
  `GET /api/v1/admin/overview`, runs `scripts/verify_admin.py`, and restarts
  the API twice to check that `ADMIN_EMAILS` promotes an existing account
  at startup and never demotes it ([#53]).
- CI `backend-unit` builds the Elixir test stage (`mix format
  --check-formatted`, `mix compile --warnings-as-errors`, `mix test
  --warnings-as-errors`) with its own cache scope, and `backend-e2e` and
  `vopr-e2e` run against the Elixir stack; the temporary `elixir-unit` and
  `elixir-e2e` jobs are gone, leaving the five jobs (the Elixir cutover).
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
- The telemetry handler: the mapping from ingestion errors to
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
- [check-host.sh](firmware/scripts/check-host.sh), and so CI
  `firmware-host`, also runs `host-sim vopr --mock` with the five curated
  seeds, the determinism re-run and the concurrency smoke test ([#23]).
- `host-sim` `e2e`: `PlanBattery`, `SimClock`, `cgnsinf` and a few
  constants became `pub(crate)` so `vopr` reuses them. No behavior change
  ([#23]).
- `tracker-core::run_wake_cycle`: when a wake adopts a downlinked config,
  `next_sleep_s` follows the new config (its intervals, and its tracking
  mode after battery protection), so a switch to Live takes effect within
  one old interval instead of up to two. `WakeSummary::mode` still reports
  the mode the wake ran under ([#22]).
- Board crate: provisioning is read from the `config` partition first; the
  build-time `INTERNET_OF_DOGS_*` variables became a fallback, used only when
  flash holds no usable record. `storage::ConfigStore` now holds several
  keyed records in that partition: the device config, provisioning, and
  the CA certificate chunks, metadata, and sync marker ([#22]).
- [ROADMAP.md](ROADMAP.md) and this changelog were synced through `4aaaf5d`
  ([#16] through [#23], [#25], and [#26]) ([#24]).
- `storage::console::ProvisioningConsole`: `with_firmware_info` adds a
  firmware line to `status`, which the board fills with its version, the
  running OTA slot, and the `otadata` state; the console only prints it
  ([#27]).
- Board crate: `PartitionFlash` feeds the phase watchdog after every ROM
  flash operation, and `BoardModemControl` in every delay and every 5 s
  while a modem command waits on its deadline. `run_self_tests` returns
  whether every self-test passed, so `OtaBootGate` can fail closed into a
  rollback. A panic handler that hangs before its reset is now reset by
  the phase watchdog within 45 s; before, no watchdog ran ([#27]).
- [firmware/README.md](firmware/README.md): the status, the test table, the
  bench features, the image sizes, and the roadmap now cover M6 ([#27]).
- [ROADMAP.md](ROADMAP.md): V5 is `Done`, gap 7 is closed, and gap 6 and
  the collar-backend protocol row of the trust model cite the TLA+ model.
  [README.md](README.md) links [formal/](formal/README.md) from the status
  and "Device protocol" paragraphs ([#28]).
- [ROADMAP.md](ROADMAP.md) and this changelog were synced through `6edd88a`
  ([#27]) ([#30]).
- Safe zones: `center_lat`, `center_lng`, `radius_m`, and `center` became
  nullable (null for a polygon), every safe-zone response carries `shape`,
  and the geofence query evaluates either shape ([#29]).
- [scripts/simulate_collar.py](backend/scripts/simulate_collar.py)
  `--verify-ws` also checks polygon safe zones on a second device: 13
  invalid rings refused with `400`, a concave L and a ring across the
  antimeridian near Fiji, each in both orientations, stored
  counter-clockwise and evaluated by PostGIS (exit, a late out-of-order
  point, re-entry), and the polygon `PATCH` rules. CI `backend-e2e` checks
  migration `005`, the nullable circle columns,
  `safe_zones_shape_fields_check`, and `idx_safe_zones_boundary_gist`
  ([#29]).
- Telemetry ingestion inserts the deliveries of every new alert in its
  transaction, and the telemetry handler wakes the delivery worker after
  the commit ([#32]).
- CI `backend-e2e` starts the stack with `DELIVERY_RETRY_BASE_MS=150`,
  `DELIVERY_POLL_MS=100`, and `DELIVERY_MAX_ATTEMPTS=3`, checks migration
  `006` (its three tables, four indexes, and the unique key), and runs
  `verify_deliveries.py` against a receiver on the runner.
  [backend/docker-compose.yml](backend/docker-compose.yml) passes the
  delivery variables to the API and maps `host.docker.internal` to the
  host gateway ([#32]).
- [README.md](README.md), [ROADMAP.md](ROADMAP.md), and
  [firmware/README.md](firmware/README.md) link to the new V4 design
  rationale ([#33]).
- Community map behavior ([#34]): sharing is opt-in. A new device is
  `lost_only` unless its creation request says otherwise, and migration
  `007` moved every existing `community` device to `lost_only`. Lost is no
  longer `tracking_mode`: `PATCH /api/v1/devices/:id/config` to `live` is
  now private high-frequency tracking and changes nothing on the community
  map, where before a `live` pet was shown to other owners at its exact
  position as lost. An approximate pet no longer moves every 15 minutes,
  `GET /api/v1/community/pets` returns `owner_handle` instead of
  `owner_display_name`, and `idx_devices_published_location_gist` replaces
  `idx_devices_community_location_gist`.
- [scripts/simulate_collar.py](backend/scripts/simulate_collar.py)
  `--verify-ws` checks the P0 rules (a new device hidden until its owner
  opts in, a lost report publishing the exact position and its renewal,
  found, `private` never published, and the lost routes isolated across
  owners), and
  [scripts/simulate_community.py](backend/scripts/simulate_community.py)
  reports pets lost and found through the new routes; its `--verify` now
  runs 17 ticks and also checks the community WebSocket frames. CI
  `backend-e2e` checks migration `007` (applied, the `lost_only` default,
  `community_handle`, the ten new `devices` columns, the dropped and the
  new GiST index) and runs `privacy_probe.py --verify` after the community
  simulator ([#34]).
- Root [README.md](README.md): the status line, the live simulation guide,
  and the backend architecture row describe P0, and a new "Location
  privacy" subsection of "Research" summarizes it;
  [backend/README.md](backend/README.md) documents sharing, lost reports,
  the materialized projection, the community handle, and the privacy probe
  ([#34]).
- [ROADMAP.md](ROADMAP.md) and this changelog were synced through `7627491`
  ([#33]): B3 is `Done (#29, #32)`, and the rest of F2 is recorded as paused
  ([#35]).
- [ROADMAP.md](ROADMAP.md) records P0 and adds milestone B5 for location
  privacy P1 and P2, both paused, with their scope and adversarial tests;
  [research/location-privacy.md](research/location-privacy.md) updates its
  status, migration numbers, phase table, verification status, and the
  confirmed product decisions ([#36]).
- [ROADMAP.md](ROADMAP.md): M3's board bring-up criterion is satisfied by
  the first boot log, which the trust model and gap 1 also cite ([#37]).
- [ROADMAP.md](ROADMAP.md): M4's panic-capture criterion is satisfied by
  the bench feature runs, and M4, M6, the trust model, and gap 1 record what
  they showed on hardware and what they did not ([#38]).
- [firmware/README.md](firmware/README.md),
  [research/firmware-architecture.md](research/firmware-architecture.md),
  and [research/power-budget.md](research/power-budget.md) give BLDO1 as
  1800 mV, read back from a real board (see Fixed), and
  [firmware/README.md](firmware/README.md) documents `bench-modem-test` and
  the readback API. [ROADMAP.md](ROADMAP.md): M3's PMU register readback
  criterion is satisfied, and M3, the trust model, and gap 1 record the
  modem evidence ([#39]).
- Root [README.md](README.md) links [docs/live-demo.md](docs/live-demo.md)
  ([#40]).
- `bench-modem-test` prints the parsed HPA (`hpa=`) next to HDOP.
  [firmware/README.md](firmware/README.md) describes both `+CGNSINF`
  layouts and the satellite gate's fallback, and
  [ROADMAP.md](ROADMAP.md) records the outdoor run and the first real GNSS
  fix under M3 ([#41]).
- [ROADMAP.md](ROADMAP.md) lists the JEPA proposal with the design
  documents, and notes under H2 that the rev 1 motion sensor choice bears on
  it without adding a criterion ([#42]).
- Root [README.md](README.md) refreshed through [#42]: a status line with
  five bullets (firmware M0-M6 and the bench bring-up, backend and web app,
  verification, research and CAD, and what is still pending), the
  architecture table, a new "Hardware bring-up progress" section that links
  the three hardware logs and says what has not run on silicon, a new
  "Repository layout" table, the firmware and backend research summaries,
  and "Planned features" replaced by a "Features" table with a status per
  feature ([#43]).

### Removed

- Password sign-in: `POST /api/v1/auth/register`, `POST /api/v1/auth/login`,
  `PetTracker.Domain.Password` (PBKDF2-HMAC-SHA256) and its tests, and the
  local demo password. Existing `owners.password_hash` values are left in
  place, unused; those accounts sign in with Google or Apple through their
  verified email (the password-removal follow-up of [#55]).
- The backend's first implementation (`backend/src/`, its build manifests,
  and its `backend/test/`), and `backend_elixir/`,
  whose project moved into `backend/` (the Elixir cutover).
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
- `host-sim vopr`: removed a `#[must_use]` on `vopr::cli::main`, which
  already returns a `#[must_use]` `ExitCode`. Rust 1.100's
  `clippy::double_must_use` rejected it, so CI `firmware-host` failed on
  `5f8f646`. [#22]'s merge of `main` removed it, so `firmware-host` is green
  from `a73fef9`, and [#26] made the same change ([#22], [#26]).
- `host-sim` `e2e` and `vopr` sign in as an owner: each invocation registers
  one throwaway owner and sends its `pts_` session on `/api/v1/devices/*`,
  including the proxy's config `PATCH` and the concurrency smoke test, while
  collar uploads still send only the `ptk_` token. Since [#20] the backend
  answered `401` without a session, so CI `vopr-e2e` failed on `5f8f646` and
  `a73fef9`. The in-process mock backend now enforces owner sessions the same
  way (`401` without one or with a collar token, `404` across owners). The
  session token is redacted from errors and logs and kept out of the trace
  hash. 7 new tests ([#26]).
- Backend: with `APP_ENV=production`, `config.check_production` now also
  refuses `DEMO_MODE=true`
  (`DEMO_MODE must not be enabled when APP_ENV=production`), as [#20] and
  [backend/README.md](backend/README.md#configuration) already described.
  Before, such an instance started and listed every `@demo.local` account at
  `GET /api/v1/auth/demo-accounts`. `config_test` gains
  `production_refuses_demo_mode_test` and
  `other_environments_allow_demo_mode_test` ([#25]).
- `axp2101`: BLDO1, the level-shifter rail, is pinned at 1800 mV (`0x0D`,
  `LdoVoltageMv::LEVEL_SHIFTER`) instead of 3300 mV, in the voltage guard,
  in the readback baseline, and in `SimPmu`'s reset value; any other
  voltage, 3300 mV included, returns `RailError::Protected(Bldo1)` before
  any I2C traffic. The first register readback from a real LILYGO
  T-SIM7080G-S3 read `0x96 = 0x0d` (1800 mV, the SIM7080G's 1.8 V I/O
  side). `init_t_sim7080g_s3` never wrote that register, so the board was
  not misconfigured, but the crate and its simulator modelled a voltage the
  silicon does not have. 11 new `axp2101` tests, with the readback ([#39]).
- `sim7080g`: `parse_cgnsinf` picks the `+CGNSINF` layout by field count.
  It read only the 21-field full layout (HPA in field 19), but a real
  SIM7080G (`1951B17SIM7080`) sends the 18-field compact one, with field 15
  reserved and HPA in field 16, so on hardware the parser never saw HPA,
  scored every fix as `HDOP x 5`, and skipped the satellite gate. Now an
  18-field line gives HPA from field 16, a line of 20 or more fields from
  field 19, and a 16-, 17-, or 19-field line no HPA, so a satellite count is
  never read as an accuracy. `GnssCriteria::evaluate` counts satellites in
  view when satellites used is absent, so the `>= 4` gate runs on real
  output. 11 unit tests and 1 property test replay the captured outdoor
  lines (with synthetic coordinates): the first fix, HPA 35.8 m, is
  rejected with `PoorAccuracy`, and `acquire_fix` returns the 15.9 m one
  ([#41]).

### Verification and size history

Rows follow merge order on `main`: [#4] merged before [#2]. [#9] and [#10]
merged between `ce4866b` and `1ea5c7f`, [#11] between `1ea5c7f` and
`dc4e893`, [#12] (`476661b`) between `dc4e893` and `9379c1d`, [#14]
(`33c9fb2`) and [#15] (`c08073b`) between `9379c1d` and `b18b977`, [#17]
(`c3b55e1`) and [#19] (`301354a`) between `b18b977` and `7e6d565`, in that
order, [#24] (`cf0e034`) between `4aaaf5d` and `6edd88a`, [#30]
(`0f9bf2d`) and [#31] (`35048d7`) between `6edd88a` and `03568b5`, in that
order, [#33] (`7627491`) between `b9a42f6` and `e1baadb`, [#35]
(`ec0a009`), [#36] (`ac84791`), [#37] (`65ceba9`), and [#38] (`1ce51b9`)
between `e1baadb` and `a575dc1`, [#40] (`2ededdb`) between `a575dc1` and
`e4d228c`, and [#42] (`73fa06e`) and [#43] (`5524664`) after `e4d228c`, in
that order. They change only documentation (and, in [#19], CAD files and an
image), with no tests, image size, or CI jobs, so they have no rows. All
three CI jobs are green on `c3b55e1` and `301354a`, all four on `cf0e034`,
`0f9bf2d`, and `35048d7`, and all five on `7627491`, `ec0a009`, `ac84791`,
`65ceba9`, `1ce51b9`, `2ededdb`, `73fa06e`, and `5524664`. From `5f8f646`
([#23]) on, CI has four jobs, and
from `03568b5` ([#28]) on, five; the last column gives the red ones by name.
V5 ([#28]) changes no firmware or backend code; its TLC counts are listed
below the table.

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
| `5f8f646` | [#23] V4 VOPR | 457 + 8 doctests | 55 (none added) | 2 x 6,702 | unchanged | 301 | 4: `backend-unit` and `backend-e2e` green; `firmware-host` and `vopr-e2e` red |
| `a73fef9` | [#22] M5 (software half) | 501 + 9 doctests | 55 (none added) | 2 x 6,702, plus 2 x 906 over the `config` partition | 681,648 B (21.67 %) | 301 | 4: 3 green; `vopr-e2e` red |
| `178098a` | [#26] `host-sim` owner sessions | 508 + 9 doctests | 55 (none added) | unchanged | unchanged | 301 | 4, green |
| `4aaaf5d` | [#25] `DEMO_MODE` production guard | unchanged | unchanged | unchanged | unchanged | 303 | 4, green |
| `6edd88a` | [#27] M6 (software half) | 559 + 10 doctests | 55 (none added) | 2 x 6,702, plus 2 x 906 over `config`, plus 2 x 42 over `otadata` | 706,144 B (22.45 %) | 303 | 4: `firmware-host` green; `backend-unit`, `backend-e2e`, and `vopr-e2e` red (Docker Hub pull failure) |
| `03568b5` | [#28] V5 TLA+ model | unchanged | unchanged | unchanged | unchanged | 303 | 5, green |
| `345ec91` | [#29] B3 polygon safe zones + F2 polygon editor | unchanged | unchanged | unchanged | unchanged | 335 | 5, green |
| `b9a42f6` | [#32] B3 Web Push + webhook delivery | unchanged | unchanged | unchanged | unchanged | 405 | 5, green |
| `e1baadb` | [#34] location privacy P0 | unchanged | unchanged | unchanged | unchanged | 409 | 5, green |
| `a575dc1` | [#39] BLDO1 1800 mV fix + `bench-modem-test` | 570 + 10 doctests | 55 (none added) | unchanged | 706,144 B (22.45 %, unchanged) | 409 | 5, green |
| `e4d228c` | [#41] 18- and 21-field `+CGNSINF` fix + outdoor log | 582 + 10 doctests | 56 (29 `tracker-core`, 19 `sim7080g`, 7 `storage`, 1 `axp2101`) | unchanged | 706,272 B (22.45 %) | 409 | 5, green |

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
`app0`) over the M3 image, which V2 left unchanged. V4 ([#23]) added 24
firmware tests (18 `host-sim` library units in `src/vopr/`, 6 in
`tests/vopr_mock.rs`) to the 433 + 8 doctests at its base, `7e6d565`, and
left the image unchanged. From V4 to M5 ([#22]), firmware gained 44 tests
(28 in `storage`, 5 in `tracker-core`, 5 in `sim7080g`, 6 in `host-sim`),
1 doctest (in `storage`), and no property tests, and the image grew by
183,376 B (+5.83 percentage points of `app0`) over the M4 image. [#26]
added 7 `host-sim` tests. M6 ([#27]) added 51 firmware tests (27 in
`storage`, 17 in `sim7080g`, 7 in `host-sim`), 1 doctest (in `storage`), and
no property tests to the 508 + 9 doctests at `4aaaf5d`, and the image grew
by 24,496 B (+0.78 percentage points of `app0`) over the M5 image
(681,648 B), which [#26] and [#25] left unchanged. V5 ([#28]) adds no
firmware or backend test; it adds the CI job `formal-tla`. [#39] added 11
firmware tests (all in `axp2101`), no doctests, and no property tests to
the 559 + 10 doctests at `1ce51b9`, and left the default image at
706,144 B. [#41] added 12 (all in `sim7080g`, 1 of them a property test),
no doctests, and grew the default image by 128 B (+0.00 percentage points
of `app0`) to 706,272 B. From the backend prototype to migrations, the
backend gained 43 tests; B1 added 78 more, V2 21, owner auth and the
community API ([#20]) 69, the community map UI and demo accounts ([#21]) 3,
the `DEMO_MODE` production guard ([#25]) 2, polygon safe zones ([#29]) 32,
external alert delivery ([#32]) 70, and location privacy P0 ([#34]) 4.
Percentage-point deltas are computed from the byte counts, not from the
rounded percentages.

Where each number comes from (commands and names quoted from runs made
before the repository was renamed from `pet-tracker` to `internet-of-dogs`
are kept as they were run):

- **TLC model checking on the V5 branch ([#28]):** measured by running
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

  On GitHub Actions, read from the job logs: `formal-tla` on the merge
  commit `03568b5` (run `50054173434`) reproduced every count above, with
  907,502 states generated, 189,295 distinct states and depth 31 for the
  main model, the same distinct states and depth for each variant
  (`no_config_on_409` at 36), and 156,276 distinct states at depth 24 for
  the gap configuration; it took 408.4 s in all (78.3 s for the main
  model). The job is also green on `345ec91` (229.2 s), `b9a42f6`
  (320.8 s), `7627491` (343.6 s), `e1baadb` (344.3 s), `ec0a009`
  (434.4 s), `ac84791` (303.8 s), `65ceba9` (315.5 s), `1ce51b9`
  (221.1 s), `a575dc1` (214.9 s), `2ededdb` (351.8 s), `e4d228c`
  (232.2 s), `73fa06e` (432.5 s), and `5524664` (421.0 s), each reporting
  189,295 distinct states for the main model, 8/8 variants rejected, and
  the gap reproduced. No PR after [#28] changes `formal/`.
- **Backend tests at `5524664` and `e1baadb` ([#34]):** measured for this
  changelog with `docker build --no-cache --output type=cacheonly -f
  backend/Dockerfile --target test .` in this sync's working tree, which is
  identical to `5524664`: 409 passed, no failures. The `backend/` and
  `protocol/` trees of `e1baadb` are identical to those of `5524664`, so it
  has the same 409. This matches [#34]'s "409 tests passed, 0 failed":
  405 + 4 = 409. The tree has 409 unit test functions at both
  commits and 405 at `7627491`; [#34] adds 15 and removes 11, mostly in
  `community_test`, whose fuzzing tests gave way to anchor tests.
  Quoted from [#34], not reproduced for this changelog: 23/23 migration and
  schema checks and every simulator passing in a local run of the
  `backend-e2e` sequence, and the 5 deliberately broken server builds each
  caught by `privacy_probe.py --verify`. The probe's 5 checks (T1a, T1b,
  T5, T6, T7) pass in CI `backend-e2e` on every merge commit from
  `e1baadb` through `5524664` (read from the job logs).
- **Firmware tests at `5524664` ([#41], [#43]) and `a575dc1` ([#39]):**
  measured for this changelog by running `cargo test --workspace --locked`
  on the host (rustc 1.99.1) in `git archive` exports of both commits, each
  with its own target directory.
  - `5524664`: 592 passed (582 tests plus 10 doctests), 0 failed, 0
    ignored. By crate: `tracker-core` 155 (82 unit, plus `properties` 29,
    `protocol_vectors` 11, `wake_cycle` 33), `sim7080g` 193 (182 unit, plus
    `protocol_vectors` 11), `storage` 96 (79 unit, plus
    `config_power_loss` 2, `ota_power_loss` 6, `power_loss` 2, `properties`
    7), `axp2101` 53 (unit), `host-sim` 85 (40 library units, plus
    integration tests: `deep_sleep` 10, `e2e_mock` 2, `ota` 7,
    `provisioning` 6, `scenario` 8, `smoke` 5, `vopr_mock` 7). The doctests
    are 7 in `sim7080g` (4 of them `compile_fail`), 1 in `axp2101`, and 2
    in `storage`. The `firmware/` and `protocol/` trees of `e4d228c` and
    `73fa06e` are identical to those of `5524664`. This matches [#41]'s
    "582 tests + 10 doctests".
  - `a575dc1`: 580 passed (570 tests plus 10 doctests), 0 failed, 0
    ignored, with the per-crate counts of `6edd88a` except `axp2101`, 53
    (42 before), and the same 10 doctests. `2ededdb` has the same
    `firmware/` and `protocol/` trees. This matches [#39]'s "53 `axp2101`
    tests". From `a575dc1` to `5524664`, only `sim7080g` changed, from 181
    (170 unit) to 193 (182 unit).
  - The `firmware/` and `protocol/` trees of `e1baadb` through `1ce51b9`
    are identical to those of `7627491`, so they have the 559 + 10
    doctests measured at `6edd88a` below.
  - [firmware/README.md](firmware/README.md) at `5524664` says "564 tests,
    56 of them `proptest` properties, and 10 doctests": [#27]'s branch
    count of 552 plus [#41]'s 12, without [#26]'s 7 and [#39]'s 11
    (552 + 7 + 11 + 12 = 582).
- **Backend tests at `345ec91` ([#29]) and `7627491`:** measured for this
  changelog with `docker build -f backend/Dockerfile --target test .`, built
  with `--no-cache`: at `7627491`, in [#35]'s working tree, 405 passed,
  no failures; at `345ec91`, from a `git archive` of that commit, 335
  passed, no failures. The `backend/` and `protocol/` trees of `b9a42f6`
  ([#32]) are identical to those of `7627491`, so it has the same 405. Both
  match the counts reported in [#29] ("335 passed, 0 failures (+32 tests)")
  and [#32] ("405 passed, 0 failures (+70 tests)"): 303 + 32 = 335 and
  335 + 70 = 405.
- **Firmware tests at `6edd88a` ([#27]):** measured for this changelog by
  running `cargo test --workspace --locked` on the host (rustc 1.99.1) in
  [#30]'s working tree, whose `firmware/` and `protocol/` trees are
  identical to `6edd88a`: 569 passed (559 tests plus 10 doctests), 0 failed,
  0 ignored. By crate: `tracker-core` 155 (82 unit, plus `properties` 29,
  `protocol_vectors` 11, `wake_cycle` 33; unchanged), `sim7080g` 181 (170
  unit, plus `protocol_vectors` 11), `storage` 96 (79 unit, plus
  `config_power_loss` 2, `ota_power_loss` 6, `power_loss` 2, `properties`
  7), `axp2101` 42 (unchanged), `host-sim` 85 (40 library units, plus
  integration tests: `deep_sleep` 10, `e2e_mock` 2, `ota` 7, `provisioning`
  6, `scenario` 8, `smoke` 5, `vopr_mock` 7). The doctests are 7 in
  `sim7080g` (4 of them `compile_fail`), 1 in `axp2101`, and 2 in `storage`
  (the new one is the `otadata_crc32` example). [#27] reports "552
  unit/integration tests + 10 doctests" (562 passed), taken on its branch
  (`e4d2221`), which is based on `a73fef9` and so lacks the 7 `host-sim`
  tests of [#26]: 552 + 7 = 559, and 562 + 7 = 569.
  [firmware/README.md](firmware/README.md) at `6edd88a` repeats the
  branch's 552. Also quoted from [#27], not reproduced for this changelog:
  `cargo +1.100.0 clippy --workspace --all-targets --locked -- -D warnings`
  passed with 0 warnings; `cargo +esp test --workspace --locked` passed in
  the pinned Rust 1.95 image (`espressif/idf-rust:esp32s3_1.95.0.0`); and no
  `unsafe` in any of the 104 `.rs` files under `firmware/crates/`,
  `firmware/boards/`, and `firmware/tools/`.
- **Firmware tests at `4aaaf5d`, `178098a` ([#26]), `a73fef9` ([#22]), and
  `5f8f646` ([#23]):** measured for this changelog by running
  `cargo test --workspace --locked` on the host (rustc 1.99.1), at
  `4aaaf5d` in [#24]'s working tree (its `firmware/` and `protocol/`
  trees are identical to `4aaaf5d`) and at the other three in `git archive`
  exports of the merge commits, each with its own target directory:
  - `4aaaf5d` and `178098a`, whose `firmware/` and `protocol/` trees are
    identical: 517 passed (508 tests plus 9 doctests), 0 failed, 0 ignored.
    By crate: `tracker-core` 155, `sim7080g` 164, `storage` 69, `axp2101`
    42, `host-sim` 78 (40 library units, 20 of them in `src/vopr/`, plus
    integration tests: `deep_sleep` 10, `e2e_mock` 2, `provisioning` 6,
    `scenario` 8, `smoke` 5, `vopr_mock` 7). The doctests are 7 in
    `sim7080g` (4 of them `compile_fail`), 1 in `axp2101`, and 1 in
    `storage`. [#26] reports 472 passed on its branch, which is based on
    `5f8f646`: 465 + 7 = 472.
  - `a73fef9`: 510 passed (501 tests plus 9 doctests), 0 failed, 0 ignored.
    By crate: `tracker-core` 155, `sim7080g` 164, `storage` 69, `axp2101`
    42, `host-sim` 71. [#22] reports "477 unit/integration tests + 9
    doctests", taken on its branch before `main` was merged into it; the
    same command at that commit (`e051fa4`) gives 486 passed (477 tests plus
    9 doctests), and 477 + V4's 24 = 501.
  - `5f8f646`: 465 passed (457 tests plus 8 doctests), 0 failed, 0 ignored,
    with the same per-crate counts as the V4 branch below.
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
- **VOPR curated seeds on `main` ([#22], [#26], [#27], [#39], [#41]):**
  measured for this changelog with
  `host-sim vopr --mock --wakes 50 --check-determinism --concurrency-check`.
  At `5f8f646` and at [#26]'s branch commit `3f82945`, the five seeds give
  the V4 branch's trace hashes (listed under the live Compose run above), so
  the owner sessions of [#26] leave the trace unchanged. [#22] changed the
  firmware under test (the sleep after an adopted config, and the
  multi-record `ConfigStore`) but not the VOPR harness, and from `a73fef9`
  on the same seeds give new hashes. All five pass, and each determinism
  re-run matches:
  - `0x5eed0000` (storm):
    `001de7994c469bcc0ba0314876627303cc60cf0fc135016ba5e8f2009000c501`
  - `0x5eed0001` (flash-cuts):
    `3a6ba156881ca752e7db7fa3001b8fdfbe5146aed11efcb6615108ed385196b9`
  - `0x5eed0002` (reorder-config):
    `2431b1ba3532edc155590fef4d1f6959c8d72d85d8c69dcce207c50e3872c07a`
  - `0x5eed0003` (eviction-malformed):
    `ad3420609fc5bb106fd4db5cb556118c33b29e4e781abacf097c8052f3a96448`
  - `0x5eed0004` (mix):
    `52d33b6f50ad46aff7e4b43f4e7f2d90a6db8bc3daf9eecaff6d984f638cd362`

  The local mock runs at `4aaaf5d` and `6edd88a` give these hashes, and so
  do the CI `vopr-e2e` runs against the Compose backend on `178098a`,
  `4aaaf5d`, and `cf0e034` (read from the job logs). In all three CI runs
  `psql` found 383 telemetry rows, 383 distinct `(device_id, recorded_at)`,
  7 devices, 97 alerts, and no future-dated row. [#27] changes no
  `tracker-core` code, and it refactors the `sim7080g` `POST` steps (the
  session set-up and the request are now shared with the new `GET`); the
  five traces are unchanged by it. CI `vopr-e2e` on `6edd88a` stopped
  before the simulation (see CI jobs below), so no CI run has checked these
  hashes against the Compose backend at `6edd88a`. The CI `vopr-e2e` runs
  on all six merge commits from `0f9bf2d` through `7627491`, whose
  `firmware/` trees differ from `6edd88a` only in `firmware/README.md`, give
  the same five hashes (read from the job logs), and each time `psql` found
  383 rows, 383 distinct keys, 7 devices, 97 alerts, and no future-dated
  row. [#29] and [#32] change the backend's geofence query and alert path,
  and the traces are unchanged by them. So do the CI `vopr-e2e` runs on all
  ten merge commits from `e1baadb` through `5524664` (read from the job
  logs, each time with the same `psql` counts), and so does a local mock
  run at `5524664` (measured; its determinism re-run and concurrency smoke
  test pass too). [#34] changes the backend's community path, [#39]
  `axp2101`'s BLDO1 constant and `SimPmu`'s reset value, and [#41] the
  `+CGNSINF` parser and the satellite gate; `SimModem` still answers
  21-field lines, and the five traces are unchanged by all three.
- **VOPR nightly on GitHub Actions:** the first two scheduled
  `vopr-nightly.yml` runs passed, each 30 random seeds x 60 wakes, after
  which `psql` found no duplicate `(device_id, recorded_at)` and no
  future-dated row (read from the job logs):
  - run `49972325475` (2026-12-17 at 04:01 UTC, at `0f9bf2d`): 2,215
    telemetry rows (2,215 distinct), 32 devices, 554 alerts;
  - run `50221508759` (2026-12-18 at 04:01 UTC, at `1ce51b9`): 2,247
    telemetry rows (2,247 distinct), 32 devices, 584 alerts.
- **Firmware tests at `7e6d565` ([#18]):** measured for this changelog by
  running `cargo test --workspace --locked` on the host (rustc 1.99.1) at
  `9dcf0b4`, whose `firmware/` and `protocol/` trees are identical to
  `7e6d565`, and again in a `git archive` export of `7e6d565`: 441 passed
  (433 tests plus 8 doctests), 0 failed, 0 ignored. By crate:
  `tracker-core` 150, `sim7080g` 159, `storage` 41, `axp2101` 42,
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
  none, and neither do [#23], [#22], [#26], and [#27]: the count is 55, by
  crate as at `7e6d565`, at `5f8f646`, `a73fef9`, `178098a` (and `4aaaf5d`,
  whose firmware tree is identical), and `6edd88a`, matching the "55
  `proptest` suites" reported in [#22] and [#27]. [#39] adds none either
  (55 at `a575dc1`), and [#41] adds 1 in `sim7080g`: 56 at `e4d228c` and
  `5524664` (29 `tracker-core`, 19 `sim7080g`, 7 `storage`, 1 `axp2101`),
  matching [#41]'s "1 property test". These two counts were taken for
  this changelog with the same rule, checked first against `7e6d565` (55).
  They run as part of the measured totals above.
- **Power-loss replays:** `storage/tests/power_loss.rs` runs a 690-operation
  workload and cuts power at each of its 2,234 flash writes and erases, in
  three tear modes (6,702 replays). It does this once with 1-byte and once with
  4-byte read granularity. None of [#8], [#13], [#16], [#18], [#23], and
  [#26] touches `storage`, so the figure is unchanged at `dc4e893`,
  `9379c1d`, `b18b977`, `7e6d565`, `5f8f646`, and `178098a`. [#22] does
  change `storage`; run with `--nocapture` for this changelog, the test
  prints the same 690 operations, 2,234 cut points, and 6,702 replays per
  read granularity at `a73fef9` as at `7e6d565` (measured). [#22] also adds
  `storage/tests/config_power_loss.rs`: a 76-operation workload over the
  multi-record `config` partition (4 operations write nothing), with a power
  cut at each of 302 flash operations in three tear modes (906 replays, 54
  of them in the best-effort cleanup of stale CA chunks), again once with
  1-byte and once with 4-byte reads. That is 2 x 906 (measured), matching
  [#22]. [#27] changes `storage` again (the new `ota` module and the
  console's firmware line); run with `--nocapture` at `6edd88a`, both tests
  print the same figures as at `a73fef9` (measured). [#27] also adds
  `storage/tests/ota_power_loss.rs`: seven `otadata` operations
  (activating `app1` next to the bootloader's `ota_seq` 1 and next to two
  populated copies, confirming a pending `app1`, rolling back a pending
  `app0` to `app1` and a pending `app1` with no copy behind it to the
  bootloader's `app0` fallback, and the bootloader's own `New` to
  `PendingVerify` and `PendingVerify` to `Aborted` writes). Each rewrites
  one copy, an erase and a write, so it has 2 cut points, each replayed in
  three tear modes: 7 x 2 x 3 = 42 replays, once with 1-byte and once with
  4-byte reads, so 2 x 42 = 84. The test asserts that total and passes in
  the 569 above (measured). Neither [#39] nor [#41] touches `storage`, so
  all three figures are unchanged at `a575dc1` and `e4d228c`; the three
  power-loss tests pass in the 580 and 592 above (measured).
- **Backend tests:** the number of unit test functions in the tree at
  each commit, matching the passing counts reported in [#2] (87), [#5]
  (130), and [#7] (208). Not re-run for this changelog. Neither [#8] nor
  [#13] touches `backend/`, so `dc4e893` and `9379c1d` have the same 208.
  Neither does [#18], so `7e6d565` has the same 229 as `b18b977`. Nor do
  [#23], [#22], and [#26], so `5f8f646`, `a73fef9`, and `178098a` have the
  same 301 as `9dcf0b4`. Nor do [#24] and [#27]: the `backend/` and
  `protocol/` trees of `6edd88a` are identical to those of `4aaaf5d`, so it
  has the same 303 (not re-run; CI `backend-unit` did not get to its tests
  on `6edd88a`, see CI jobs). Nor do [#30], [#31], and [#28]: the
  `backend/` and `protocol/` trees of `0f9bf2d`, `35048d7`, and `03568b5`
  are identical to those of `4aaaf5d`, so `03568b5` has the same 303 (not
  re-run; CI `backend-unit` is green on all three). Nor do [#39] and [#41],
  so `a575dc1` and `e4d228c` have the 409 of `e1baadb` (measured at
  `5524664`, above).
- **Backend tests at `9379c1d`, `b18b977` ([#16]), `47cf946` ([#20]), `9dcf0b4`
  ([#21]), and `4aaaf5d` ([#25]):** at `9379c1d`, the backend unit suite in
  the pinned toolchain image (source bind-mounted) reported 208 passed, no
  failures (measured). On the V2 branch,
  `docker build -f backend/Dockerfile --target test .` reported 229 passed, no
  failures (measured; the merge into `b18b977` changed no backend file). At
  `47cf946`, 298 is the number of test functions in the tree, matching the "298
  unit/protocol tests passed" reported in [#20]; not re-run at that commit. At
  `9dcf0b4`, the same Docker `test` stage (built with `--no-cache` for this
  changelog) reported 301 passed, no failures (measured), which matches [#21]'s
  "301 passed". At `4aaaf5d`, the same stage, built with `--no-cache` from a
  `git archive` of that commit, reported 303 passed, no failures (measured),
  which matches [#25]'s "303 passed". The 2 new tests are
  `production_refuses_demo_mode_test` and
  `other_environments_allow_demo_mode_test` in `config_test`.
- **Production startup guard ([#20], [#25]):** at `9dcf0b4`, this sync read
  `config.check_production` and ran one throwaway unit test against
  it in a scratch copy of the tree (not committed). With
  `APP_ENV=production`, a 32-character `SECRET_KEY_BASE`, and
  `DEMO_MODE=true`, the check returned `Ok(Nil)`, so the API started,
  although [#20], [#21], and
  [backend/README.md](backend/README.md#configuration) say production
  refuses `DEMO_MODE=true`. [#25] fixed this. At `4aaaf5d` the check
  returns an error for `DEMO_MODE=true` or `1` in production, checked by
  `production_refuses_demo_mode_test`, which passes in the 303 above.
- **V2 single-side drift check ([#16]):** done by hand, then reverted.
  Changing the maximum `stationary_radius_m` from 500 to 400 only in
  `tracker-core` failed 3 tests, all in the new `protocol_vectors.rs` suites
  (no older firmware test noticed). The same change only in
  the backend's `device_config` module failed 3 backend tests: 2 in
  `protocol_vectors_test` and the older hand-written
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
  instead. [#26] reports the same local result with owner sessions (19
  wakes, 16/16 fixes; quoted, not reproduced).
- **CI jobs:** all three jobs (`backend-unit`, `backend-e2e`,
  `firmware-host`) are green on `b7b8069`, `ce4866b`, `1ea5c7f`, `dc4e893`,
  and `9379c1d`. Before [#23] merged, the `run` steps of its `vopr-e2e` job
  and `vopr-nightly.yml` were taken from the YAML and executed locally
  against the isolated Compose project, with only the project name and port
  rewritten. The nightly's input validation and its failure summary (on a
  synthetic failing log) were checked the same way. Before [#28] merged,
  the image of its `formal-tla` job was built and run locally with
  `docker build` and `docker run`, not through the workflow; the job first
  ran on GitHub Actions on the merge commit `03568b5`. Of the docs-only
  merges, `2a0f9ec` ([#9]), `4756254` ([#11]), and `476661b` ([#12]) are
  green. The run for `2f072d2` ([#10]) was cancelled while still pending,
  superseded under the workflow's `concurrency` group by the run for
  `1ea5c7f`, which is green and contains the same files. All three jobs are
  also green on `b18b977` ([#16]), `c3b55e1` ([#17]), `301354a` ([#19]),
  `7e6d565` ([#18]), `47cf946` ([#20]), and `9dcf0b4` ([#21]), checked for
  this changelog through the GitHub check-runs API. The same API and the job
  logs give the four-job results from `5f8f646` on:
  - `5f8f646` ([#23]): `backend-unit` and `backend-e2e` green;
    `firmware-host` red (rustc 1.100.1 `clippy::double_must_use` on
    `vopr::cli::main`); `vopr-e2e` red
    (`POST /api/v1/devices: unexpected HTTP 401`, because [#20] put that
    route behind an owner session while [#23] was in review);
  - `a73fef9` ([#22]): `firmware-host` green again; `vopr-e2e` still red
    with the same `401`;
  - `178098a` ([#26]) and `4aaaf5d` ([#25]): all four green. Since
    `178098a`, CI therefore runs firmware-encoded requests against the real
    backend and database, which before V4 had run only locally ([#13]).
  - `cf0e034` ([#24]): all four green.
  - `6edd88a` ([#27], run `49904251295`, first attempt): `firmware-host`
    green. `backend-unit`, `backend-e2e`, and `vopr-e2e` red before any
    test ran, on Docker Hub image pulls, with their test steps skipped:
    `backend-unit` in `docker/setup-buildx-action` while pulling
    `moby/buildkit:buildx-stable-1` (`authentication required - incorrect
    username or password`), `backend-e2e` while pulling
    `timescale/timescaledb-ha:pg17-all` (`429 Too Many Requests` from
    `auth.docker.io`), and `vopr-e2e` while pulling the same image
    (`authentication required`). [#27] changes no file under `backend/`.
  - `vopr-nightly.yml` had no run on GitHub Actions at `6edd88a`.
  - `0f9bf2d` ([#30]) and `35048d7` ([#31]): all four green. The first
    scheduled `vopr-nightly.yml` run, at `0f9bf2d`, is green too.
  - `03568b5` ([#28]), `345ec91` ([#29]), `b9a42f6` ([#32]), and `7627491`
    ([#33]): all five green, `formal-tla` included.
  - `e1baadb` ([#34]), `ec0a009` ([#35]), `ac84791` ([#36]), `65ceba9`
    ([#37]), `1ce51b9` ([#38]), `a575dc1` ([#39]), `2ededdb` ([#40]),
    `e4d228c` ([#41]), `73fa06e` ([#42]), and `5524664` ([#43], run
    `50354256648`): all five green, each in the first attempt of its run.
    The second scheduled `vopr-nightly.yml` run, at `1ce51b9`, is green
    too.
- **Xtensa image sizes:** quoted from [#4], [#6], [#8], [#13] (463,856 B,
  14.75 % of `app0`), and [#18] (498,272 B, 15.84 % of `app0`, with 80 B of
  `.rtc_slow.persistent`), which ran `espflash save-image` in local Docker
  builds with the pinned toolchain. Not reproduced for this changelog. [#18]
  measured its branch before main was merged into it; that merge brought in
  V2's host tests and `tracker-core` dev-dependency and documentation, none
  of which is linked into the image. V2 ([#16]) itself adds only those, so
  its row says "unchanged" without a new measurement, and [#20] and [#21]
  touch no firmware. [#22] reports 681,648 B (21.67 % of `app0`) for the
  generic image without build-time provisioning, quoted the same way. Its
  merge of `main` (`485210c`) changed no file under `firmware/crates/` or
  `firmware/boards/`, so the figure holds at `a73fef9`. [#23] and [#26]
  change only `host-sim`, scripts, CI, and documentation, and [#25] only the
  backend, so their rows say "unchanged". [#27] reports 706,144 B (22.45 %
  of `app0`) for the default generic image (runtime provisioning), quoted
  the same way, and four more builds: the build-time `PET_TRACKER_*`
  fallback, 706,752 B (22.47 %); `--features bench-wdt-test`, 706,752 B
  (22.47 %); `--features bench-ota-rollback-test`, 706,256 B (22.45 %); and
  `--features bench-deep-sleep,bench-panic-test`, 706,672 B (22.46 %). Its
  branch is based on `a73fef9`, and its merge brought in no change under
  `firmware/crates/` or `firmware/boards/` (only [#26]'s `host-sim`
  changes), so the figure holds at `6edd88a`. [#28], [#29], [#32], and
  [#34] change no file under `firmware/`, so their rows say "unchanged".
  [#39] reports 706,144 B (22.45 % of `app0`) for the default image, the
  same as [#27], and 751,024 B (23.87 %) for
  `--features bench-modem-test`; [#41] reports 706,272 B (22.45 %) and
  751,152 B (23.88 %). Both are quoted the same way, from the pinned
  image; [#39]'s branch is based on `1ce51b9` and [#41]'s on `a575dc1`, so
  neither merge brought in other firmware changes. Two committed captures
  agree: [docs/hardware-bringup-boot-log.md](docs/hardware-bringup-boot-log.md)
  records 706,144 B (22.45 %) for the default build of `ec0a009`, and
  [docs/hardware-modem-diagnostic.md](docs/hardware-modem-diagnostic.md)
  records 751,024 B (23.87 %) for the `bench-modem-test` image flashed
  from `a575dc1`. CI does not build the Xtensa image yet (ROADMAP gap 3,
  milestone V1).
- **Physical hardware bench runs ([#37], [#38], [#39], [#41]):** quoted from
  the verbatim serial captures committed in
  [docs/hardware-bringup-boot-log.md](docs/hardware-bringup-boot-log.md),
  [docs/hardware-bench-tests.md](docs/hardware-bench-tests.md), and
  [docs/hardware-modem-diagnostic.md](docs/hardware-modem-diagnostic.md),
  each with its build provenance (commit, image, `espflash` versions, and
  image hashes) and the redactions it made. All of them come from one
  LILYGO T-SIM7080G-S3, run by hand on 2026-12-17 and 2026-12-18 (UTC), and
  were not reproduced for this changelog. None is in CI. The boot log and
  the three bench feature builds ran `ec0a009` unprovisioned, with the
  radio off; the two `bench-modem-test` runs used one Movistar Argentina
  SIM at one site (indoors, then outdoors), and their own AT loop, not
  `ModemSession`.
- **Browser checks:** the 82 headless Chromium checks for F1 are quoted from
  [#7], and the 22 headless browser assertions for the sign-in and community
  map UI (0 JavaScript, console, or CSP errors) from [#21]. The 31 fixtures
  against `polygon.js` and the 14 headless browser checks of the polygon
  editor (Brave over CDP, 0 JavaScript, console, or CSP errors) are quoted
  from [#29]; neither the fixtures nor the browser script is in the
  repository. All of them ran locally. Not reproduced for this changelog,
  and not in CI (ROADMAP milestone F2, whose browser suite is paused for
  later). [#34] reports no browser check of its UI changes.
- **Observed only on one bench board, by hand (the captures above):** the
  M1-M6 on-target self-tests on the ESP32-S3; the real AXP2101 brought up,
  read back, and charging an 18650; the SPI flash partitions mounted;
  `RtcState` kept across a software reset, a watchdog reset, and six 5 s
  deep sleeps; an MWDT reset of an induced hang; the boot-loop breaker
  after three real panics; timer and `GPIO0` wakes; two bench-path stack
  high-water marks; LTE Cat-M1 registration and a PDP context on one
  Movistar Argentina SIM; the AT timings of boot, SIM, registration, PDP,
  and GNSS power; and one outdoor GNSS fix (TTFF 28.0 s). Each is a single
  sample, not a measurement campaign.
- **Not verified at any commit:**
  - on hardware: the provisioned wake loop; the production modem path
    (`ModemSession` and the `sim7080g::Modem` typestate on the real
    SIM7080G), so any data over the PDP context, a TLS session, or an HTTP
    `201` upload over cellular; a fix taken by the production
    `acquire_fix`; console provisioning beyond `reboot`, and the CA upload
    into a real SIM7080G; physical power cuts during flash writes; the
    1,000-wake and 72 h soaks; `GPIO6` (PMU IRQ) and `GPIO3` (modem RI)
    wakes; the end of the 900 s boot-loop sleep and the recovery after it;
    the queue and config across a watchdog reset (both were empty); the
    300 s RWDT ceiling firing; a brown-out reset under a bench supply sag;
    an OTA update and a bootloader rollback on silicon; production flash
    encryption; and stack high-water marks from provisioned wakes;
  - power: deep-sleep current, charge per wake, and any power profile or
    battery-life measurement;
  - field: attach and TTFF distributions, cellular coverage, and roaming
    beyond one SIM at one site, and any field trial;
  - location privacy P1 and P2 (ROADMAP B5): home privacy zones, the Home
    Guard, the hexagonal grid, the publication delay, the neighborhood
    roster, viewport scoping, and community rate limits;
  - automated browser tests in CI, a service worker, and a browser that
    subscribes to Web Push (ROADMAP F2, paused for later);
  - Web Push delivery through a real push service (only fake receivers);
  - a filter against private, loopback, or link-local delivery URLs
    (ROADMAP B3).

[Unreleased]: https://github.com/lambdaclass/internet-of-dogs/commits/main
[#1]: https://github.com/lambdaclass/internet-of-dogs/pull/1
[#2]: https://github.com/lambdaclass/internet-of-dogs/pull/2
[#3]: https://github.com/lambdaclass/internet-of-dogs/pull/3
[#4]: https://github.com/lambdaclass/internet-of-dogs/pull/4
[#5]: https://github.com/lambdaclass/internet-of-dogs/pull/5
[#6]: https://github.com/lambdaclass/internet-of-dogs/pull/6
[#7]: https://github.com/lambdaclass/internet-of-dogs/pull/7
[#8]: https://github.com/lambdaclass/internet-of-dogs/pull/8
[#9]: https://github.com/lambdaclass/internet-of-dogs/pull/9
[#10]: https://github.com/lambdaclass/internet-of-dogs/pull/10
[#11]: https://github.com/lambdaclass/internet-of-dogs/pull/11
[#12]: https://github.com/lambdaclass/internet-of-dogs/pull/12
[#13]: https://github.com/lambdaclass/internet-of-dogs/pull/13
[#14]: https://github.com/lambdaclass/internet-of-dogs/pull/14
[#15]: https://github.com/lambdaclass/internet-of-dogs/pull/15
[#16]: https://github.com/lambdaclass/internet-of-dogs/pull/16
[#17]: https://github.com/lambdaclass/internet-of-dogs/pull/17
[#18]: https://github.com/lambdaclass/internet-of-dogs/pull/18
[#19]: https://github.com/lambdaclass/internet-of-dogs/pull/19
[#20]: https://github.com/lambdaclass/internet-of-dogs/pull/20
[#21]: https://github.com/lambdaclass/internet-of-dogs/pull/21
[#22]: https://github.com/lambdaclass/internet-of-dogs/pull/22
[#23]: https://github.com/lambdaclass/internet-of-dogs/pull/23
[#24]: https://github.com/lambdaclass/internet-of-dogs/pull/24
[#25]: https://github.com/lambdaclass/internet-of-dogs/pull/25
[#26]: https://github.com/lambdaclass/internet-of-dogs/pull/26
[#27]: https://github.com/lambdaclass/internet-of-dogs/pull/27
[#28]: https://github.com/lambdaclass/internet-of-dogs/pull/28
[#29]: https://github.com/lambdaclass/internet-of-dogs/pull/29
[#30]: https://github.com/lambdaclass/internet-of-dogs/pull/30
[#31]: https://github.com/lambdaclass/internet-of-dogs/pull/31
[#32]: https://github.com/lambdaclass/internet-of-dogs/pull/32
[#33]: https://github.com/lambdaclass/internet-of-dogs/pull/33
[#34]: https://github.com/lambdaclass/internet-of-dogs/pull/34
[#35]: https://github.com/lambdaclass/internet-of-dogs/pull/35
[#36]: https://github.com/lambdaclass/internet-of-dogs/pull/36
[#37]: https://github.com/lambdaclass/internet-of-dogs/pull/37
[#38]: https://github.com/lambdaclass/internet-of-dogs/pull/38
[#39]: https://github.com/lambdaclass/internet-of-dogs/pull/39
[#40]: https://github.com/lambdaclass/internet-of-dogs/pull/40
[#41]: https://github.com/lambdaclass/internet-of-dogs/pull/41
[#42]: https://github.com/lambdaclass/internet-of-dogs/pull/42
[#43]: https://github.com/lambdaclass/internet-of-dogs/pull/43
[#47]: https://github.com/lambdaclass/internet-of-dogs/pull/47
[#49]: https://github.com/lambdaclass/internet-of-dogs/pull/49
[#51]: https://github.com/lambdaclass/internet-of-dogs/pull/51
[#53]: https://github.com/lambdaclass/internet-of-dogs/pull/53
[#55]: https://github.com/lambdaclass/internet-of-dogs/pull/55
