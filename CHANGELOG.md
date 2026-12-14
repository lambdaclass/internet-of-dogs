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

Everything on `main` from `08fe8f9` to `ce4866b` (2026-12-11 to 2026-12-14).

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

### Changed

- Backend schema management: the first-boot init script was replaced by
  versioned migrations applied by the API. Its statements are now
  `001_initial_schema.sql`, unchanged and idempotent, so databases created
  before migrations upgrade without manual steps ([#5]).
- `telemetry`: migration `002` drops `idx_telemetry_device_recorded_desc`,
  which duplicated the `(device_id, recorded_at)` primary key index ([#5]).
- README: the inline research section became a short "Hardware research"
  summary that links to `docs/hardware-research.md` ([#3]).

### Removed

- `backend/db/init/001_schema.sql` and its `docker-compose.yml` mount,
  superseded by `backend/priv/migrations/001_initial_schema.sql` ([#5]).

### Fixed

- `axp2101`: corrected the TS-pin register doc comment in
  `crates/axp2101/src/rail.rs` ([#6]).

### Verification and size history

Rows follow merge order on `main`: [#4] merged before [#2].

| Merge commit | PR | Firmware host tests | Property tests | Power-loss crash replays | Xtensa image in `app0` (3,145,728 B) | Backend unit tests | CI jobs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `d71894c` | [#4] M0 | 50 + 2 doctests | 0 | 0 | 119,536 B (3.80 %) | n/a | none |
| `fbffa4d` | [#2] backend prototype | unchanged | unchanged | unchanged | unchanged | 87 | none |
| `b7b8069` | [#5] CI and migrations | unchanged | unchanged | unchanged | unchanged | 130 | 3, green |
| `ce4866b` | [#6] M1 | 171 + 2 doctests | 26 (19 `tracker-core`, 7 `storage`) | 2 x 6,702 | 160,784 B (5.11 %) | 130 | 3, green |

Deltas: from M0 to M1, firmware gained 121 tests and the image grew by
41,248 B (+1.31 percentage points of `app0`). From the backend prototype to
migrations, the backend gained 43 tests.

Where each number comes from:

- **Firmware tests at `ce4866b`:** measured for this changelog by running
  `cargo test --workspace --locked` on the host: 173 passed (171 tests plus 2
  doctests), 0 failed. This matches the "173 tests" reported in [#6]. The
  host toolchain was rustc 1.99.1; CI uses the latest stable release (see
  ROADMAP gap 4).
- **Firmware tests at `d71894c`:** the tree has 50 `#[test]` functions,
  matching the "50 unit/integration tests + 2 doctests" reported in [#4]. Not
  re-run.
- **Power-loss replays:** `storage/tests/power_loss.rs` runs a 690-operation
  workload and cuts power at each of its 2,234 flash writes and erases, in
  three tear modes (6,702 replays). It does this once with 1-byte and once with
  4-byte read granularity.
- **Backend tests:** the number of `gleeunit` test functions in the tree at
  each commit, matching the passing counts reported in [#2] (87) and [#5]
  (130). Not re-run for this changelog. CI `backend-unit` is green on
  `b7b8069` and `ce4866b`.
- **Xtensa image sizes:** quoted from [#4] and [#6], which ran
  `espflash save-image` in local Docker builds with the pinned toolchain. Not
  reproduced for this changelog. CI does not build the Xtensa image yet
  (ROADMAP gap 3, milestone V1).
- **Not verified at any commit:** physical ESP32-S3 hardware, a live cellular
  network, field power or TTFF measurements, and authentication (there is
  none).

[Unreleased]: https://github.com/lambdaclass/pet-tracker/commits/main
[#1]: https://github.com/lambdaclass/pet-tracker/pull/1
[#2]: https://github.com/lambdaclass/pet-tracker/pull/2
[#3]: https://github.com/lambdaclass/pet-tracker/pull/3
[#4]: https://github.com/lambdaclass/pet-tracker/pull/4
[#5]: https://github.com/lambdaclass/pet-tracker/pull/5
[#6]: https://github.com/lambdaclass/pet-tracker/pull/6
