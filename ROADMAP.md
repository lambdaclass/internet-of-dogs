# pet-tracker roadmap

This is the living roadmap for `pet-tracker`: collar hardware, firmware, backend,
web/companion app, and the verification infrastructure that ties them together.

- **What has landed:** [CHANGELOG.md](CHANGELOG.md). Test counts and image
  sizes for merged work live there and are not repeated here.
- **How to build, run, and use each component:** [README.md](README.md),
  [backend/README.md](backend/README.md), [firmware/README.md](firmware/README.md).
- **Why the design looks the way it does:**
  [research/hardware-research.md](research/hardware-research.md) (collar
  hardware, radios, GNSS comparison),
  [research/power-budget.md](research/power-budget.md) (wake-cycle energy
  model, battery sizing, peak-current/brownout budget, and monthly cellular
  data estimate),
  [research/firmware-architecture.md](research/firmware-architecture.md)
  (firmware stack, transport, storage, and failure-mode design),
  [research/COMPARISONS.md](research/COMPARISONS.md) (commercial trackers and
  the head-to-head trial protocol), and
  [research/backend-and-database.md](research/backend-and-database.md)
  (database and runtime choice).
- **What CI runs:** [.github/workflows/ci.yml](.github/workflows/ci.yml).

Snapshot: this file was last synced with `main` at `c08073b` (2026-12-15),
after [#13] (M3 code and host E2E) and the docs-only [#14] and [#15] merged,
plus V2 from [#16] (`protocol/`). Since then [#16] merged (`b18b977`),
followed by [#17] (power budget), [#19] (prototype enclosure) and [#18] (M4
firmware), so `main` is at `7e6d565`; the firmware track and the firmware
rows below do not reflect [#18] yet. V4 from [#23] (branch `feat/vopr-v4`:
`host-sim vopr`, CI job `vopr-e2e`, and the nightly workflow) is already
described as landed. Until [#23] merges, the V4 claims below do not hold on
`main`. V5 (branch `feat/formal-tla-v5`: `formal/` and CI job `formal-tla`)
is described as landed in the same way, as `Done (#TBD)`: `#TBD` is replaced
with its pull request number once that PR is opened, and until it merges the
V5 claims below do not hold on `main`. `formal-tla` has run locally in Docker
(`docker build -t pet-tracker-formal formal && docker run --rm
pet-tracker-formal`), not yet on GitHub Actions.

## Status legend

| Tag | Meaning |
| --- | --- |
| `Done (#N)` | Merged on `main` through PR #N, CI green on the merge commit. |
| `In review (#N)` | Open PR with CI green at its head. **Not on `main`.** None of its claims count as landed anywhere in this file. |
| `Next` | The next item to start in its track. |
| `Planned` | Scoped, with acceptance criteria, not started. |

An item becomes `Done` only when every acceptance criterion is backed by an
artifact on `main`: a file, a CI job that fails when the property breaks, or a
published measurement with its method. A PR description alone does not count.

## Trust model and verification matrix

What each layer of `main` (`c08073b` plus V2 from [#16], V4 from [#23], and
V5 from [#TBD]) guarantees, and how we know.
"Enforced by construction" means a compiler, linter, or database constraint
rejects the violation before it can run. "Tested or simulated" means an
executable check exercises it; the column says whether that check runs in CI.
"Assumed or unverified" covers everything else.

| Layer | Enforced by construction | Tested or simulated | Assumed or unverified |
| --- | --- | --- | --- |
| **Firmware logic** (`tracker-core`, `storage`) | `#![no_std]`, no allocation; `unsafe_code = "forbid"`; `unwrap_used`, `expect_used`, `panic`, `indexing_slicing` and the rest of the panic family denied ([firmware/Cargo.toml](firmware/Cargo.toml)); `clippy -D warnings`. | CI `firmware-host`: unit, integration, and `proptest` property tests; power-loss replay at every flash write and erase over `SimNorFlash`; the 10-wake `host-sim` fault scenario; the 19-wake `host-sim e2e --mock` flow against an in-process model of the backend. `host-sim e2e --backend-url` ran the same flow against the Compose backend locally in [#13], **not in CI**. CI `vopr-e2e` (V4, [#23]): `host-sim vopr` drives the same stack against the real Compose backend through a seeded fault-injecting proxy (dropped, lost, delayed, reordered and duplicated uploads, `5xx`/`429` storms, owner config patches) and power cuts at flash operations in every tear mode, for 5 fixed seeds x 50 wakes on every PR, one re-run to compare trace hashes, and a direct `psql` row check; `vopr-nightly.yml` runs 30 random seeds x 60 wakes. | That `SimNorFlash` matches real ESP32-S3 SPI flash behavior under power loss. That the CRC-protected `RtcState` survives in real RTC memory (not wired until M4). |
| **Firmware drivers and board** (`sim7080g`, `axp2101`, board crate) | RF exclusivity: a GNSS-to-cellular handover that skips `Idle` does not compile. Since [#13], neither does a `ModemSlot` variant that holds a modem in another state, nor starting GNSS on a modem taken out of the cellular slot. Four `compile_fail` doctests check this: 2 for RF exclusivity and 2 for `ModemSession` typestate preservation. DC1 (ESP32-S3 core rail) is not representable in `axp2101::ControllableRail`, and the guarded read-modify-write path only accepts a `Register` variant, of which there is none for DC1's voltage register (`0x82`). The board crate proves at compile time that esp-hal's async UART implements `sim7080g::Transport`. `src/board.rs` rejects invalid, duplicate, and reserved GPIOs at compile time. | CI `firmware-host`, on the host only: the `sim7080g` AT/URC engine, typestate recovery, `+CGNSINF` parser, LTE-M/NB-IoT attach and TLS 1.2/HTTPS command sequences against the fault-injecting `SimModem`, including the chunked `AT+SHREAD=<offset>,<len>` response reads; the single-fix encoder and the `POST /api/v1/telemetry/batch` envelope encoder against `serde_json`, property tests, and the shared protocol vectors ([#16]); the streaming `"config"` downlink extractor and its strict parser, also against every upload-response and config vector ([#16]); `ModemSession` (`PositionSource` and `TelemetryUplink` adapters) driving `run_wake_cycle` over `SimModem` ([#13]); `axp2101` register helpers, the guard that refuses DC1 enable-bit changes, and `init_t_sim7080g_s3` against `SimPmu`; the [`partitions.csv`](firmware/boards/lilygo-t-sim7080g-s3/partitions.csv) layout. The M1, M2, and M3 on-target self-tests over `SimModem` and `SimPmu` are built into the Xtensa image but have never run, because no board is in hand. Xtensa release build and the `espflash save-image` fit check: **local Docker only, not in CI**. | Everything on silicon. No firmware has run on a physical board, and no AT command has reached a real modem or network. That `SimModem` and `SimPmu` match the real SIM7080G and AXP2101 (AT timings, URC ordering, register behavior). The board wiring from [#13] compiles in the local Docker build but has never executed: `esp-storage` and the partition table (`src/flash.rs`); the real `UART1`, PWRKEY, DTR, and `SharedPmu` (`src/modem_hw.rs`); build-time `PET_TRACKER_*` provisioning (`src/provisioning.rs`); the real `init_t_sim7080g_s3()`; and the provisioned wake loop and the unprovisioned bench mode (`src/main.rs`). There has been no power-cut test on the real SPI flash. There is no deep sleep and no `RtcState` persistence in RTC memory yet (M4). |
| **Backend** (Gleam + TimescaleDB + PostGIS) | Gleam type checking with `--warnings-as-errors` and `gleam format --check`. Schema constraints in [001_initial_schema.sql](backend/priv/migrations/001_initial_schema.sql): coordinate and `battery_pct` range checks, `radius_m > 0`, `PRIMARY KEY (device_id, recorded_at)` (the basis of `409` deduplication), foreign-key cascades. [003_device_config_auth_and_battery_alerts.sql](backend/priv/migrations/003_device_config_auth_and_battery_alerts.sql): `DeviceConfig` field bounds and cross-field `CHECK` constraints (live <= normal <= eco, normal <= stationary max, warm <= cold timeout), `token_hash` format, `tracking_mode` and `battery_tier` domains, `alert_type` check extended with the battery alerts. | CI `backend-unit`: `gleeunit` suite, including the shared protocol vectors (`protocol_vectors_test.gleam`, V2, [#16]) and, as an auxiliary check, the 45,360-config grid against a hand-written Gleam port of the firmware's `DeviceConfig` rules. CI `backend-e2e`: real Compose stack, migration checksums and schema checks, [`simulate_collar.py`](backend/scripts/simulate_collar.py) `--verify-ws` (token provisioning and `401`/`403` checks, geofence exit and re-entry, Live-mode config piggybacked on upload responses, battery-tier alerts, `POST /api/v1/telemetry/batch`, safe-zone `PATCH`, alert `ack`, token rotation, WebSocket fan-out and per-device isolation), API restart idempotency. CI `vopr-e2e` (V4, [#23]): firmware-encoded batches against the same stack under seeded loss, delay, reordering and duplication: deduplication on `(device_id, recorded_at)`, `400` for future-dated points, stale points ignored by the geofence and battery tiers, `PATCH /config` interleaved with uploads, and a 10-round smoke test of `PATCH` racing `POST` under the device row lock. Against a live database, concurrent startup, legacy-database upgrade, and checksum-mismatch rejection were verified by hand in [#5], and the `002` to `003` upgrade in [#7], **not in CI** (the mismatch detection logic itself is unit-tested). | Owner authentication and tenant isolation: none exist. Every dashboard REST route and both WebSocket routes are open (gap 8). Collar tokens are checked on the two telemetry endpoints only, and token-less legacy devices bypass that check. Rate limiting. Behavior under load. Production deployment and TLS. Retention and compression. |
| **Web map** (`backend/priv/static/`: `index.html`, `app.js`, `api.js`, `dom.js`, `format.js`, `zone-editor.js`, `history.js`, `notify.js`, `manifest.webmanifest`) | Content Security Policy (a `<meta>` tag in `index.html`) limits scripts, styles, and images to the server, unpkg (Leaflet pinned with SRI), and the OSM tile server. | **No automated browser test in CI**, and no CI step requests `/` or the static assets (`backend-e2e` exercises the API and WebSockets only). [#7]'s 82 headless Chromium checks (1440, 1280, and 390 px) ran locally, not in CI. "No `innerHTML`" is a code convention, checked by a grep in [#7], not by CI. | Cross-browser behavior; accessibility; offline behavior (there is a manifest but no service worker); notifications with the tab closed (no Web Push). |
| **Collar-backend protocol** | One contract, [protocol/README.md](protocol/README.md), with golden vectors in `protocol/vectors/*.json` (V2, [#16]). Nothing is generated from it: Rust `TelemetryFix` / `DeviceConfig`, the `sim7080g` JSON encoders and `"config"` parser, and the Gleam domain modules are still written by hand, in two languages, and tests hold both to the same vector files. | CI `firmware-host` (`cargo test`): the firmware encodes every single and batch request vector to the exact expected bytes; `ConfigExtractor` and `parse_device_config_json` read every upload-response and config vector; `DeviceConfig` bounds, defaults, validation and updates, battery thresholds and hysteresis, and the status classification are checked against the same files. CI `backend-unit` (`gleam test`): the backend decodes and validates the same request bytes to the same values, agrees on every response's `config` (byte for byte where canonical), and checks the same bounds, rules, thresholds, battery alerts, and the status codes it emits. Changing a protocol constant on one side only fails that side's job; this was shown by hand for the maximum `stationary_radius_m` on each side in V2. [#13] aligned the batch envelope (`{"device_id", "points"}`). It then verified, locally, that real firmware-encoded batch requests and the piggybacked `"config"` responses work end to end against the Dockerized backend through `host-sim e2e` (19 wakes, 16/16 fixes reconciled). **That run is not in CI.** CI `firmware-host` runs `host-sim e2e --mock`, against an in-process model of the backend written on the firmware side. Since V4 ([#23]), CI `vopr-e2e` does run real firmware-encoded batches and the piggybacked `"config"` against the Compose backend, through seeded faults, and checks exactly-once storage, no fabricated rows, `config_version` monotonicity and bounded convergence, and one alert per real transition. Since V5 ([#TBD]), CI `formal-tla` runs TLC on [formal/PetTrackerProtocol.tla](formal/PetTrackerProtocol.tla), a model of one collar, a network that loses, duplicates, delays and reorders messages, and the backend. Within the bounds of `formal/PetTrackerProtocol.cfg` (189,295 distinct states), it checks every behavior for duplicate or fabricated rows, a discarded valid fix, a decreasing `config_version` and more than one alert per zone or battery transition, and, under stated fairness, that every fix is eventually stored (unless evicted or malformed) and the config converges. Eight variants, each with one guard of the code disabled, must be rejected with their expected violation, and gap 6 must still be reproduced ([formal/README.md](formal/README.md)). `formal-tla` has run locally in Docker, not yet on GitHub Actions. | No CI job proves that a one-sided change fails (V3 automates the V2 demonstration). At-least-once upload plus deduplication under loss, duplication and reordering is model-checked by V5 ([#TBD]) only within its bounds (3 fixes, a 2-fix queue and batches, 2 messages in flight, one owner config change, one malformed fix), for one collar and one safe zone, with time abstracted away; beyond those bounds only V4's seeds ([#23]) test it. Its liveness results assume that faults eventually stop. The model matches the Rust and Gleam code only through a hand-maintained mapping table in [formal/README.md](formal/README.md): it is not refined against or generated from the code. Protocol versioning: none; deployed collars ignore unknown `config` keys, and nothing else is negotiated. |
| **RF, power, field** | n/a | Nothing. The M2 and M3 AT sequences, PMU register values, and `SimModem` timings have not been observed on hardware (the M3 hardware half confirms them). | Cellular attach and roaming in the target region, TLS on the modem, TTFF, current draw, battery life. All figures in [research/hardware-research.md](research/hardware-research.md) are datasheet-derived estimates. |

### Current verification gaps

1. **No physical hardware run.** Every firmware claim on `main` comes from host
   tests (including the host-to-backend `host-sim e2e` run) or a Docker
   cross-compile. [#4], [#6], [#8], and [#13] each say this explicitly: the
   board and SIM are not in hand yet. The on-target self-tests from M1, M2,
   and M3 have never executed.
2. **Closed by V2 ([#16]): the protocol contract was duplicated by hand.**
   (The number is kept so references to later gaps stay valid.)
   `tracker-core` and `sim7080g` (Rust) and `backend/src/pet_tracker/domain/`
   (Gleam) each defined the telemetry shape, `DeviceConfig` bounds, battery
   thresholds, and status-code semantics.
   - **What [#13] fixed:** the batch-envelope divergence that [#8] had left on
     `main`. `sim7080g::encode_telemetry_batch_json` now emits the
     `{"device_id": ..., "points": [...]}` envelope that
     `POST /api/v1/telemetry/batch` (from [#7]) expects. `host-sim e2e`
     verified real firmware-encoded requests and piggybacked `"config"`
     responses against the Dockerized backend, but only locally.
   - **What V2 closed:** before [#16], nothing in CI prevented the next
     drift: CI runs `host-sim e2e` only against the in-process mock, which is
     a firmware-side model of the backend, and backend CI uses the Python
     simulator. V2 made [protocol/README.md](protocol/README.md) and the
     vectors in `protocol/vectors/` the single definition: both `cargo test`
     and `gleam test` read them, one vector pins the envelope (and the
     backend rejects the old bare array), and [#7]'s 45,360-config grid,
     which compares the backend validator against a hand-written Gleam port
     of `DeviceConfig::validate` and so cannot detect a change on the Rust
     side, remains only as an auxiliary check.
   - **Still open, under other gaps:** no CI job yet proves that a one-sided
     change fails (gap 5, V3). (The upload protocol's missing formal model,
     gap 7, is closed by V5, [#TBD].)
3. **The Xtensa build is not in CI.** `firmware-host` runs
   [check-host.sh](firmware/scripts/check-host.sh) only. The board crate is
   `rustfmt`-checked but never built or `clippy`-checked in CI, and the `app0`
   sizes in [CHANGELOG.md](CHANGELOG.md) come from local Docker builds reported
   in PR descriptions. Fixed by V1.
4. **CI toolchains are not hermetic.** `firmware-host` installs
   `dtolnay/rust-toolchain@stable`, a moving target, while the crates declare
   `rust-version = "1.95"` and the Xtensa image is pinned to 1.95, so the
   declared minimum is never tested. The database image
   (`timescale/timescaledb-ha:pg17-all` in
   [backend/docker-compose.yml](backend/docker-compose.yml)) is a floating
   tag, so the TimescaleDB and PostGIS versions reported in [#2] are not
   pinned. There is no single root entrypoint: each component has its own
   scripts. Fixed by V1.
5. **No proof that the checks catch regressions.** The firmware lint policy was
   verified once, by hand, by injecting `unwrap()`, slice indexing, and `unsafe`
   into scratch copies ([firmware/README.md](firmware/README.md), "Robustness
   policy"). No CI job shows that the typestate, the DC1 write guard, PostGIS
   predicates, geofence ordering rules, hysteresis thresholds, or the collar
   token check are guarded by a test that would fail. Fixed by V3.
6. **Closed by V4 ([#23]) on the host: there was no seeded, fault-injecting
   end-to-end run against the real backend in CI.** (The number is kept so
   references to later gaps stay valid.)
   - **What existed:** [#13] added `host-sim e2e --backend-url`. It drives
     the real `tracker-core`, `storage`, and `sim7080g` code (over `SimModem`)
     against the real Gleam backend and TimescaleDB, through a scripted
     sequence of faults. It ran locally against the Dockerized backend in
     [#13] (19 wakes, 16/16 fixes reconciled). `host-sim e2e --mock` runs in
     CI, against an in-process model of the backend.
   - **What V4 closed:** `host-sim vopr` runs the same firmware stack through
     a seeded, deterministic workload and a fault-injecting TCP proxy in
     front of the real backend. CI job `vopr-e2e` runs 5 fixed seeds (one per
     fault profile) x 50 wakes on every PR, re-runs the first seed to compare
     trace hashes, and checks the database with `psql`;
     `.github/workflows/vopr-nightly.yml` runs 30 random seeds x 60 wakes.
     A failure prints its seed and replay command.
     [firmware/README.md](firmware/README.md) ("Deterministic fault
     simulation") lists the faults and invariants.
   - **Still open:** an end-to-end run on physical hardware (gap 1, the M3
     hardware half): VOPR still bridges the modem's HTTP to the host, and
     uses `SimNorFlash` and byte images for flash and RTC memory. Inside the
     hashed trace, config patches are interleaved with uploads in a fixed
     order; only a separate 10-round smoke test races them concurrently.
     Backend E2E in CI (`backend-e2e`) still uses the Python simulator.
   - **Firmware finding from V4, not fixed in [#23]:** with
     `max_batches_per_wake = 1`, or in the Critical tier (one request per
     wake), a malformed fix in the oldest batch stalls the queue for as long
     as the setting or the tier lasts. `tracker-core::cycle::flush_queue`
     isolates a rejected batch one fix at a time only within a wake, so
     every wake re-sends the same full batch and gets `400` again. VOPR's
     generated patches keep `max_batches_per_wake` in 2 to 6 until this is
     fixed. V5 ([#TBD]) reproduces the stall formally:
     `formal/gaps/gap6_one_request_per_wake.cfg`, with every guard enabled
     and one request per wake, must still violate `EventuallyStored`.
7. **Closed by V5 ([#TBD]): there was no formal model of the upload
   protocol.** (The number is kept so references to later gaps stay valid.)
   - **What existed:** at-least-once delivery, `409` deduplication, config
     piggybacking, and alert non-duplication were tested on examples (the
     10-wake `host-sim` scenario, the 19-wake `host-sim e2e` flow, 15 stored
     points in `simulate_collar.py`) and, since V4 ([#23]), on seeded random
     runs, but not model-checked.
   - **What V5 closed:** [formal/PetTrackerProtocol.tla](formal/PetTrackerProtocol.tla)
     models the collar, a lossy, duplicating and reordering network, and the
     backend. CI job `formal-tla` has TLC check every behavior within the
     bounds of `formal/PetTrackerProtocol.cfg` against the invariants (no
     duplicate or fabricated rows, no valid fix discarded, a monotonic
     `config_version`, at most one alert per transition) and, under the
     fairness assumptions F1-F8, eventual storage and config convergence.
     Eight variants in `formal/broken/`, one guard disabled each, must be
     rejected, so the checks cannot pass vacuously.
     [formal/README.md](formal/README.md) has the bounds, the assumptions and
     a table mapping every spec action to the code.
   - **Still open:** the results hold only within the bounded state space (3
     fixes, a 2-fix queue and batches, 2 messages in flight, one owner config
     change, one malformed fix), for a single device and a single safe zone,
     and liveness assumes that faults eventually stop. The model-to-code
     mapping is maintained by hand: nothing fails when the code changes and
     the model does not. `formal-tla` has run locally in Docker, not yet on
     GitHub Actions.
8. **Only collar ingestion is authenticated; the dashboard API and WebSockets
   are not.** Since [#7], `POST /api/v1/telemetry` and
   `POST /api/v1/telemetry/batch` require the device's `ptk_` token, but
   devices without a stored token (created before migration `003`) are still
   accepted without one until their token is rotated. Every dashboard REST
   endpoint is unauthenticated: `POST` and `DELETE` on devices, `PATCH .../config`,
   `POST .../rotate-token`, safe-zone create, edit, and delete, alert `ack`,
   and the device, latest-position, history, and alert reads. Anyone who can
   reach the server can register a device and receive its token, rotate any
   device's token, change its tracking config, or read every location
   history. Both WebSocket endpoints accept any client, and `/api/v1/ws`
   streams live events for every device (`/api/v1/devices/:id/ws` for one).
   Their `Origin` check blocks cross-site hijacking but is not
   authentication.
   [backend/README.md](backend/README.md) states this. Fixed by B2.
9. **No field data.** Battery life, PSM current, TTFF, and coverage are
   estimates (first-order model:
   [research/power-budget.md](research/power-budget.md)). The chosen board's
   SIM7080G supports LTE-M/NB-IoT only, which
   [research/hardware-research.md](research/hardware-research.md) (section 2, regional
   coverage caveat) flags as uneven in Latin America.
   [research/COMPARISONS.md](research/COMPARISONS.md) compares vendor claims
   and defines the head-to-head trial protocol, but nothing has been measured
   against a commercial tracker. Fixed by H1 and H3.

## Roadmap by track

Every `Next` and `Planned` item lists acceptance criteria. Paths written as
code in those items (for example `scripts/bug_injection_test.sh`) do not
exist yet; they name the artifact the item must produce.

### Track 0: Verification, single source of truth, reproducibility

This track is the engineering spine: every later milestone's acceptance
criteria assume one command per check (V1), one protocol definition (V2), and
checks that are proven to fail when they should (V3).

#### V0: CI baseline and versioned migrations. `Done (#5)`

Three CI jobs (`backend-unit`, `backend-e2e`, `firmware-host`) on every PR to
`main` and every push to it. A transactional, checksum-verified migration
runner replaces the first-boot schema script. See [CHANGELOG.md](CHANGELOG.md).

#### V1: Unified root `Makefile` and hermetic toolchains. `Next`

Scope: one entrypoint for every check, and the same toolchain versions locally
and in CI.

Acceptance criteria:

- A root `Makefile` with targets `test` (backend unit plus firmware host),
  `e2e` (Compose stack, schema checks, simulator, restart idempotency, as in
  `backend-e2e` today), `firmware` (Xtensa release image), and `all`. `make help`
  lists them. Each target calls the existing scripts
  ([check-host.sh](firmware/scripts/check-host.sh),
  `firmware/scripts/build-esp32s3.sh`, the Dockerfile `test` stage), so no
  logic is duplicated.
- Every CI job runs `make <target>`, so a local run and a CI run are the same
  command.
- A new CI job, `firmware-xtensa`, runs `make firmware`, fails if
  `espflash save-image` fails (the image no longer fits `app0`), uploads
  `build-report.txt` as an artifact, and prints `app0` usage in bytes and
  percent in the job summary. This closes gap 3.
- Firmware host CI is pinned to the toolchain the crates declare
  (`rust-version = "1.95"`), through `rust-toolchain.toml` or the pinned
  `idf-rust` image, instead of `dtolnay/rust-toolchain@stable`. A
  latest-stable build may run as a separate, non-blocking job. The database
  image in `backend/docker-compose.yml` is pinned by digest, and `backend-e2e`
  checks the `timescaledb` and `postgis` extension versions. This closes
  gap 4.
- Nix is evaluated, with one of two outcomes: a `flake.nix` dev shell whose
  `cargo`, `gleam`, Erlang, and Python versions match the pinned Docker images,
  checked in CI with `nix flake check`; or a short decision record in `docs/`
  explaining why the pinned Docker images stay the only toolchain source.
  Either outcome closes this item.
- On a clean `ubuntu-latest` runner with only Docker and `make`, `make all`
  passes (this is the CI job itself).

#### V2: Single source of truth for the protocol. `Done (#16)`

Delivered by [protocol/README.md](protocol/README.md) and six vector files in
`protocol/vectors/`, checked by `firmware/crates/tracker-core/tests/protocol_vectors.rs`,
`firmware/crates/sim7080g/tests/protocol_vectors.rs` (CI `firmware-host`),
and `backend/test/pet_tracker/protocol_vectors_test.gleam` (CI
`backend-unit`, whose Docker build context is now the repository root so the
test stage can read the vectors). Test counts are in
[CHANGELOG.md](CHANGELOG.md). One criterion is met only in part: it asks for
a V3 mutant, and V3 does not exist yet, so the one-sided change to the
maximum `stationary_radius_m` was shown failing by hand on each side (the
commands are in [#16]) and is added to V3's mutant list below.

Scope: a `protocol/` directory holding the collar-backend contract: a spec
(`protocol/README.md`) and golden test vectors (`protocol/vectors/*.json`)
covering single and batch telemetry requests, upload responses including the
piggybacked `config`, the status-code to `UploadOutcome` mapping, `DeviceConfig`
bounds and cross-field rules, and battery tier thresholds.

Acceptance criteria:

- `cargo test` and `gleam test` both read the same vector files from
  `protocol/vectors/`. The firmware encodes each request vector and compares it
  with the expected JSON; the backend decodes the same bytes and checks the
  same parsed values. Response and config vectors are checked the other way
  around.
- Vectors cover every `DeviceConfig` bound at `min`, `max`, `min - 1`, and
  `max + 1`, and each cross-field rule; every battery tier transition at the
  10/15/20/25 % thresholds; every row of the firmware's status classification
  table ([firmware/README.md](firmware/README.md), "Wake cycle"); batches of
  one point, of the maximum size, with partial duplicates, and with only
  duplicates; optional fields both absent and `null`.
- The batch envelope that [#13] aligned by hand (gap 2) is pinned by vectors,
  the firmware batch encoder and the backend batch decoder both pass them,
  and [firmware/README.md](firmware/README.md) and
  [backend/README.md](backend/README.md) describe the same batch format.
- Changing a protocol constant on only one side (for example, the maximum
  `stationary_radius_m`) fails CI. This is shown by a V3 mutant.
- [#7]'s hand-written Gleam port of `DeviceConfig::validate` is either replaced
  by vector-driven tests or kept only as an extra check alongside them.

#### V3: Fail-closed bug-injection gate in CI. `Planned`

Scope: automate what [firmware/README.md](firmware/README.md) records as a
one-off manual check, and extend it to the backend.

Acceptance criteria:

- `scripts/bug_injection_test.sh` applies each mutant from a checked-in list
  to a scratch copy of the tree, runs the check that should catch it, and
  requires that check to fail. The script exits non-zero if any mutant
  survives, and also if the unmodified tree fails (sanity baseline).
- Firmware mutants include, at minimum: `unwrap()` and slice indexing in a
  portable crate; an `unsafe` block; a direct `GnssActive` to `CellularActive`
  transition; a `Dc1` variant in `ControllableRail`; removal of the
  `axp2101` guard that refuses DC1 enable-bit changes; an off-by-one battery
  tier threshold; removal of the `RtcState` CRC check; a backoff that can
  return 0.
- Backend mutants include, at minimum: swapped `ST_MakePoint` arguments;
  `ST_DWithin` replaced by a strict inequality at the radius boundary; removal
  of `FOR NO KEY UPDATE`; removal of the geofence rule that ignores older
  points; disabled migration checksum comparison; a bypassed collar token
  check (a device with a stored token accepts a missing or wrong token); an
  off-by-one `low_battery` or `critical_battery` alert threshold.
- Protocol mutants (from V2, [#16]): the maximum `stationary_radius_m`
  changed only in `tracker-core::config::bounds`, and only in
  `backend/src/pet_tracker/domain/device_config.gleam`; each must fail its
  side's `protocol_vectors` tests.
- If no existing check catches a mutant, the PR that adds the mutant also adds
  the check.
- Runs as CI job `bug-injection` on every PR that touches `firmware/` or
  `backend/`. The job summary lists each mutant and the check that caught it,
  and records the job's runtime.

#### V4: Deterministic end-to-end fault simulation. `Done (#23)`

Delivered by `host-sim vopr` (`firmware/tools/host-sim/src/vopr/`, described
in [firmware/README.md](firmware/README.md), "Deterministic fault
simulation"), its mock-backend tests in
`firmware/tools/host-sim/tests/vopr_mock.rs` (CI `firmware-host`), CI job
`vopr-e2e` in [.github/workflows/ci.yml](.github/workflows/ci.yml) (5 fixed
seeds, one per fault profile, x 50 wakes against the Compose backend, a
re-run of the first seed that must reproduce its trace hash, the concurrency
smoke test, and a `psql` check of the exact row and device counts, duplicate
`(device_id, recorded_at)` keys and future-dated rows), and
[.github/workflows/vopr-nightly.yml](.github/workflows/vopr-nightly.yml) (30
random seeds x 60 wakes daily at 04:00 UTC; a manual run can replay one
seed). Test counts and the live measurements are in
[CHANGELOG.md](CHANGELOG.md). Neither workflow had run on GitHub Actions
when this was written: their steps were run locally against an isolated
Compose project. Three criteria are met with a caveat:

- `PATCH /api/v1/devices/:id/config` "running concurrently with uploads":
  inside the deterministic run the proxy patches the configuration right
  before forwarding an upload or between two batches of one wake, in an
  order fixed by the seed. Truly concurrent `PATCH` and `POST` requests run
  only in the separate 10-round smoke test (`--concurrency-check`), which
  is not part of the trace hash.
- The invariants are checked per device through the backend's
  `GET /history`, `GET /alerts` and `GET /config`. CI also queries the
  database directly, but only for totals: row and device counts,
  duplicates, and future-dated rows.
- "Reaches the backend's latest within a bounded number of wakes": the
  bound is computed per run from the queue length, `max_batches_per_wake`
  and the malformed fixes still queued (`6 + ceil(queued /
  (4 x max_batches - 1)) + 8 x malformed`). It starts at the first
  recovery wake that is not waiting out an upload backoff, with a hard cap
  of 300 recovery wakes.

V4 also found a firmware liveness gap (gap 6): with one upload request per
wake, a malformed fix at the head of the queue is never isolated.

Scope: a seeded, deterministic simulator in the style of TigerBeetle's VOPR.
It drives the real `tracker-core::run_wake_cycle` and `storage` code over
`SimNorFlash`, with a `TelemetryUplink` that makes real HTTP requests to the
Compose backend through a seeded fault-injecting proxy.

Acceptance criteria:

- Seeded faults: dropped requests; responses lost after the backend has
  committed (the `504` case in the `host-sim` scenario); `5xx` and `429`
  storms; power cuts at arbitrary flash operations; delayed and reordered
  delivery; `PATCH /api/v1/devices/:id/config` running concurrently with
  uploads.
- After each run, these invariants are checked against the database: every fix
  that was durably queued on flash, and not evicted or dropped as malformed
  with a recorded count, appears exactly once in `telemetry`; no row appears
  that was never queued; the collar's applied `config_version` never decreases
  and reaches the backend's latest within a bounded number of wakes after
  faults stop; each real zone or battery tier transition produces exactly one
  alert.
- The same seed produces the same trace: two runs with one seed produce equal
  trace hashes.
- CI runs a fixed seed set on every PR and a batch of random seeds nightly. A
  failure prints the seed and the command that replays it.

#### V5: Formal protocol verification. `Done (#TBD)`

Delivered by [formal/PetTrackerProtocol.tla](formal/PetTrackerProtocol.tla),
its main TLC configuration `formal/PetTrackerProtocol.cfg`, eight broken
variants in `formal/broken/`, the gap 6 reproduction in `formal/gaps/`,
`formal/scripts/check.sh`, `formal/Dockerfile` (Eclipse Temurin 21 and
`tla2tools.jar` v1.7.4, SHA-256 pinned), CI job `formal-tla` in
[.github/workflows/ci.yml](.github/workflows/ci.yml) (the summary goes to the
job summary), and [formal/README.md](formal/README.md) (bounds, fairness
assumptions F1-F8, the spec-action-to-code table, limitations). Measured
locally in Docker (`TLC2 Version 2.19 of 08 August 2024 (rev: 5a47802)`): the
main model passes with 189,295 distinct states (907,502 generated), state
graph depth 31, in 12.2 s; all 8 broken variants are rejected with exactly
their expected violation; the gap 6 reproduction still violates
`EventuallyStored`; the whole check takes 62.5 s. TLC v1.7.4 does not name
a violated temporal property, so each temporal variant and the gap
configuration check only the property they must break, and `check.sh`
enforces that. The per-variant counts are
in [CHANGELOG.md](CHANGELOG.md). `formal-tla` had not run on GitHub Actions
when this was written. Four criteria are met with a caveat:

- "Checked liveness, under stated fairness": the fairness includes F8,
  `FaultsEventuallyStop`, which assumes that faults eventually stop
  altogether. That is stronger than per-message fair-lossy links, and keeps
  TLC to weak fairness.
- "TLC runs in CI with a checked-in `.cfg` that bounds queue length and
  in-flight messages": the results hold only within those bounds (3 fixes, a
  2-fix queue and batches, 2 messages in flight, one owner config change, one
  malformed fix), for one collar and one safe zone. `max_batches_per_wake` is
  a constant (2 in the main model); the Critical tier's 1 is checked only by
  the gap configuration.
- "Each invariant has a deliberately broken variant": each of the 8 variants
  disables one guard of the code and breaks one checked property
  (`NoDuplicateTelemetry`, `NoFabricatedTelemetry`, `NoValidFixDiscarded`,
  `ConfigVersionMonotonic`, `GeofenceAlertIntegrity`,
  `BatteryAlertIntegrity`, `EventuallyStored`, `ConfigConverges`). `TypeOK`,
  `ConfigVersionNeverDecreases` (the step form of `ConfigVersionMonotonic`)
  and `SettledIsStable` (a lemma for `EventuallyStored`) have no variant of
  their own.
- "A table maps spec actions to code": it is maintained by hand and reviewed
  by people; the model is not refined against or generated from the Rust and
  Gleam code, so nothing fails when the code drifts from it.

V5 also reproduces gap 6 formally: with one request per wake and every guard
enabled, TLC finds a behavior in which a valid fix is never stored.

Acceptance criteria:

- A TLA+ spec (`formal/`) models the collar (queue, backoff, `config_version`),
  a lossy and reordering network, and the backend (deduplication on
  `(device_id, recorded_at)`, geofence and battery alert state).
- Checked invariants: no duplicate telemetry rows; `config_version` is
  monotonic on the collar; at most one alert per transition. Checked liveness,
  under stated fairness: every fix that is neither evicted nor dropped as
  malformed is eventually stored; config converges.
- TLC runs in CI with a checked-in `.cfg` that bounds queue length and
  in-flight messages. The job fails on any violation and reports the number of
  distinct states explored.
- Each invariant has a deliberately broken variant (for example, deduplication
  removed) that TLC rejects, so the spec cannot pass vacuously.
- A table maps spec actions to code (`run_wake_cycle` steps in `tracker-core`,
  `backend/src/pet_tracker/ingest.gleam`).

### Track 1: Firmware (`firmware/`, Rust `#![no_std]` on LILYGO T-SIM7080G-S3)

Detailed scope for each milestone is in the roadmap table of
[firmware/README.md](firmware/README.md). This track adds acceptance criteria.

#### M0: Workspace, portable crates, board map, Dockerized Xtensa build. `Done (#4)`

#### M1: Wake-cycle controller and power-loss-safe storage, hardware-agnostic. `Done (#6)`

#### M2: SIM7080G and AXP2101 drivers, verified against simulators. `Done (#8)`

Verified on the host and against `SimModem` and `SimPmu` only; not tested on
physical hardware. [#8] pulled cellular attach and HTTPS forward from M3 and
left all hardware wiring to M3. See [CHANGELOG.md](CHANGELOG.md).

#### M3: Uplink against the real backend, first physical board bring-up. `Next`

Status: the software and ESP32-S3 wiring work landed in [#13]:

- batched uploads to `POST /api/v1/telemetry/batch`, and the streaming
  `"config"` downlink;
- `ModemSession`;
- `esp-storage` on the flash partitions;
- the real `UART1`, PMU, and PWRKEY wiring;
- build-time provisioning;
- `host-sim e2e`, which passed locally against Compose and runs in CI against
  the in-process mock.

The item stays `Next` because no acceptance criterion below is fully backed by
an artifact on `main`. The physical board bring-up is still open, and so is
the CI `make e2e` run, which waits on V1 (the wire format it must use is now
pinned by the V2 vectors, [#16]). Each criterion notes what landed in [#13]
and what remains.

Acceptance criteria:

- **Host half (no hardware needed):** the `host-sim` multi-wake scenario runs
  with its uplink pointed at the `backend/docker-compose.yml` stack, using the
  V2 wire format, from `make e2e` in CI. Every durably queued fix is returned
  by `GET /api/v1/devices/:id/history`.
  - *Landed in [#13]:* `host-sim e2e --backend-url` runs the flow against the
    Compose stack and reconciles every durably queued fix through `GET /history`.
    [#13] reports a local pass: 19 wakes, 16/16 fixes.
  - *Since V4 ([#23]):* CI job `vopr-e2e` runs `host-sim vopr`, a seeded
    multi-wake run of the same stack, against the Compose stack on every PR
    and reconciles every durably queued fix through `GET /history`.
  - *Open:* running it from `make e2e` in CI (V1). The wire format it must
    use is now pinned by the V2 vectors ([#16]).
- **Board bring-up:** a captured boot log from a physical LILYGO
  T-SIM7080G-S3, committed under `docs/`, shows every on-target self-test
  passing.
  - *Landed in [#13]:* the M3 self-tests are built into the image.
  - *Open:* the boot log.
- `init_t_sim7080g_s3` runs on the real AXP2101. Register readback matches the
  expected values (TS-pin measurement disabled, DC3 at 3000 mV, BLDO2 at
  3300 mV, BLDO1 on) and DC1 is unchanged.
  - *Landed in [#13]:* the board calls it on the real PMU at every boot.
  - *Open:* the hardware readback.
- `esp-storage` backs `TelemetryQueue` and `ConfigStore` on the real
  `telemetry` and `config` partitions. Queue and config contents survive at
  least 20 physical power cuts made during flash writes, with the same
  pre-state-or-post-state check as `storage/tests/power_loss.rs`.
  - *Landed in [#13]:* the partition lookup and the stores on `esp-storage`
    (`src/flash.rs`).
  - *Open:* the physical power cuts.
- A first real GNSS fix is uploaded over LTE-M or NB-IoT and accepted with
  `201` by a backend instance. The AT transcript and the HTTP exchange are
  committed with credentials redacted.
  - *Landed in [#13]:* the code path, meaning `ModemSession`, the `UART1`,
    PWRKEY, and DTR wiring, provisioning, and the provisioned wake loop.
  - *Open:* doing it on hardware.
- AT command timings measured on hardware are compared with the `SimModem`
  defaults, and `SimModem` is updated to match what was observed.
  - *Open.*

#### M4: Deep sleep, RTC memory, wake sources, measured power. `Planned`

Acceptance criteria:

- `run_wake_cycle` runs once per boot, followed by deep sleep for
  `WakeSummary::next_sleep_s`. `RtcState` lives in RTC memory and survives at
  least 1,000 consecutive bench wakes with zero CRC fallbacks.
- Wake on timer, button (GPIO0), PMU IRQ (GPIO6), and modem RI (GPIO3) is each
  demonstrated on hardware.
- Panic-reason capture works: three induced panics within 120 s put the board
  into the 900 s boot-loop sleep, observed on hardware.
- Current is measured at the battery terminals with a logging power profiler:
  deep-sleep current, charge per Normal-mode wake (warm fix plus one upload),
  and average current in each of Live, Normal, and Eco. Results are published
  in `docs/BENCHMARKS.md` with the instrument, sample rate, firmware commit, SIM,
  and network.
- Battery life for 300, 500, and 1000 mAh cells is computed from the measured
  figures and compared with the estimates in
  [research/hardware-research.md](research/hardware-research.md) (section 4: about
  2-8 mW average and about 1-3 weeks on 500 mAh in Normal mode) and with the
  per-phase model in [research/power-budget.md](research/power-budget.md),
  whose section 7 maps each measurement to the estimate it replaces. The
  difference is reported, not tuned away.

#### M5: Normal, Live, and Eco modes, remote config, and provisioning over cellular. `Planned`

Acceptance criteria:

- A `PATCH /api/v1/devices/:id/config` to `live` (endpoint from [#7]) reaches a
  collar over cellular through the upload response and takes effect at the
  next wake. The latency from the `PATCH` to the first Live-cadence fix is
  measured and recorded.
- Accepted configuration is persisted through `ConfigStore` and survives a
  power cycle. Stale, invalid, or misaddressed updates are rejected on the
  hardware path, checked with the V2 vectors.
- `device_id`, collar token, and CA certificate are provisioned without
  rebuilding the firmware image. The procedure is documented in
  [firmware/README.md](firmware/README.md), and a test that searches the
  captured logs shows the token never appears in them.

#### M6: Watchdog, brownout, dual-slot OTA with rollback, 72 h soak. `Planned`

Acceptance criteria:

- Watchdogs are enabled. An induced hang resets the board, and `RtcState` and
  the queue survive the reset.
- A bench supply sag causes a brownout reset with no queue or config
  corruption.
- OTA writes the inactive slot (`app0` or `app1` in
  [partitions.csv](firmware/boards/lilygo-t-sim7080g-s3/partitions.csv)),
  verifies the image, and rolls back automatically if the new image fails its
  self-test before it is marked valid. Both a successful update and a forced
  rollback are demonstrated on hardware.
- A 72 h soak on at least one board with a real SIM ends with zero lost fixes
  (flash queue reconciled against backend rows) and zero unexplained resets.
  Stack high-water marks are reported.

### Track 2: Backend (`backend/`, Gleam on the BEAM + TimescaleDB + PostGIS)

#### B0: Telemetry prototype, live updates, versioned migrations. `Done (#2, #5)`

#### B1: Collar protocol: batch upload, remote config, collar auth, battery alerts. `Done (#7)`

Collar tokens cover the two telemetry endpoints only; dashboard routes stay
unauthenticated (gap 8). The PR calls this work "Milestone 1" and its web half
"Milestone 2"; this file calls them B1 and F1. See [CHANGELOG.md](CHANGELOG.md).

#### B2: Owner authentication, tenant isolation, rate limiting, CORS. `Next`

Acceptance criteria:

- Every non-collar REST route and both WebSocket routes require an owner
  credential; without one they return `401`. A test enumerates the router's
  route table and checks each route's auth requirement, so a new route added
  without auth fails CI.
- Tenant isolation is tested per resource: owner A cannot read or change owner
  B's devices, safe zones, alerts, history, or config, and `/api/v1/ws` only
  delivers events for the caller's devices.
- Token-less legacy devices from [#7] have a documented cutoff. After it,
  ingestion without a token returns `401`, and a test covers this.
- Ingestion and auth endpoints are rate-limited per collar token and per owner,
  returning `429` with `Retry-After`. Tests check the limits. (The firmware
  already treats `429` as a transient failure and backs off.)
- CORS uses an explicit allowlist and denies by default; covered by tests.
- The credential storage scheme (for example argon2id) is recorded in a
  decision record. Startup fails in production mode if `SECRET_KEY_BASE` still
  has its insecure development default.

#### B3: Polygon safe zones and external alert delivery. `Planned`

Acceptance criteria:

- A migration adds `GEOGRAPHY(POLYGON, 4326)` zones alongside circles. Invalid
  polygons (`ST_IsValid` false, unclosed, self-intersecting) are rejected, with
  test fixtures for concave shapes and shapes near the antimeridian.
- Polygons keep the same out-of-order-safe state machine as circles. A property
  test generates random point sequences and checks that the emitted alerts
  equal the transitions of a reference model.
- Each alert is delivered through Web Push (VAPID) and through webhooks signed
  with HMAC-SHA256, at least once, using the alert id as the idempotency key,
  with retry backoff and a dead-letter state. A fake receiver in tests sees
  each alert id handled exactly once across retries.

#### B4: Retention, observability, production TLS deployment, load benchmarks. `Planned`

Acceptance criteria:

- A migration adds TimescaleDB compression and retention policies on
  `telemetry`. CI `backend-e2e` checks that they exist via
  `timescaledb_information.jobs`.
- A Prometheus-format metrics endpoint exposes ingestion rate, request latency
  histograms, DB pool usage, WebSocket subscriber count, and alert delivery
  failures. E2E scrapes it.
- The production deployment is documented in `docs/` (TLS termination,
  secrets, backups). A restore drill is run once and its result recorded.
- A checked-in load script produces results in `docs/BENCHMARKS.md`: sustained
  ingestion rate with p50 and p99 latency for a stated number of simulated
  collars on stated hardware, plus a 24 h soak with zero errors and flat memory.
  It is re-run before each release, and the results are compared with the
  previous run.

### Track 3: Web app and companion client (`backend/priv/static/`, then PWA or mobile)

#### F0: Live OpenStreetMap map served by the backend. `Done (#2)`

#### F1: Interactive OpenStreetMap PWA. `Done (#7)`

Its 82 headless Chromium checks ran locally and are **not in CI** ([#7] does
not change [ci.yml](.github/workflows/ci.yml)); F2 moves them into CI. See
[CHANGELOG.md](CHANGELOG.md).

#### F2: Owner login, polygon zones, service worker and Web Push, multi-pet view. `Planned` (after B2 and B3)

Acceptance criteria:

- The headless browser suite (F1's checks plus the new ones) runs in CI on
  every PR. The zero-`innerHTML` rule becomes a CI check (a lint or grep over
  `priv/static/`) instead of a convention.
- Login, logout, and session expiry are covered by browser tests with two
  owners, and the UI never shows the other owner's devices.
- Polygons drawn in the UI are accepted by B3 validation. Invalid shapes are
  rejected both in the browser and by the server, with tests for both.
- The service worker loads the app shell offline. A Web Push notification for
  an alert arrives with the tab closed, tested end to end against a test push
  endpoint.
- The multi-pet view shows every device of the owner, each with its own status
  and the last-fix age.

#### F3: Decide on a dedicated frontend or native mobile app. `Planned` (after H3)

Acceptance criteria:

- A decision record in `docs/` compares PWA and native apps using field-trial
  data from H3: push delivery rate on iOS and Android, notification latency,
  and the offline needs owners actually had. It ends with a go or no-go and,
  on go, an F4 scope with its own acceptance criteria.

### Track 4: Hardware, bench measurements, field validation (`research/`, `docs/`, `hardware/`)

#### H0: GNSS power research, hardware research, commercial comparison. `Done (#1, #3, #10)`

[research/hardware-research.md](research/hardware-research.md) and
[research/COMPARISONS.md](research/COMPARISONS.md), moved under `research/` by
[#11], which also added
[research/backend-and-database.md](research/backend-and-database.md). See
[CHANGELOG.md](CHANGELOG.md).

#### H1: Dev-kit bench validation. `Next` (gated on hardware in hand; runs alongside M3)

Acceptance criteria:

- A LILYGO T-SIM7080G-S3 with a real IoT SIM in the target region: LTE-M and
  NB-IoT attach success rate, time to attach, RSRP/RSRQ, and the roaming
  partner, over a stated number of attempts at a stated set of locations.
  Published in `docs/BENCHMARKS.md`.
- The SIM7080G has no LTE Cat-1 bis mode, so the Cat-1 bis comparison uses a
  second kit from section 6 of
  [research/hardware-research.md](research/hardware-research.md), measured with the
  same protocol. The LTE-M/NB-IoT versus Cat-1 bis choice is then recorded as a
  decision record based on those numbers.
- PSM current is measured at the battery input. TTFF distributions (median and
  p90, at least 30 fixes per condition) are reported for cold, warm, and
  A-GNSS-assisted starts, under open sky, in an urban canyon, and indoors near
  a window.
- Every measurement row records firmware commit, instrument, sample rate,
  SIM/operator, location class, and date. Attach time, TTFF, PSM current, and
  bytes per upload replace the matching estimates through the bridge table in
  [research/power-budget.md](research/power-budget.md) (section 7).

#### H2: Custom PCB rev 1, antenna tuning, IP67 enclosure. `Planned` (after H1's radio decision)

Acceptance criteria:

- `hardware/` contains the KiCad project (schematic and layout) and a BOM with
  manufacturer part numbers and second sources. Fab outputs are generated by a
  script (`kicad-cli`), and ERC and DRC run clean in CI.
- The assembled board meets the width and mass targets in section 1 of
  [research/hardware-research.md](research/hardware-research.md), measured on real
  units.
- LTE and GNSS antenna return loss and efficiency are measured with a VNA on a
  collar phantom, and the results are published.
- Enclosure source and STEP files are in `hardware/`. At least 3 units pass an
  IP67 immersion test (1 m for 30 min, per IEC 60529).
- The rev 1 board crate has a `board.rs` pin map checked at compile time, as
  the LILYGO one is.

#### H3: Field trials, benchmark against commercial trackers, build guide, v1.0. `Planned`

Acceptance criteria:

- A field-trial protocol (number of pets, duration, environments, owner
  consent) is committed before the trial starts.
- At least one commercial tracker rides on the same collar for the whole
  trial, following the protocol in
  [research/COMPARISONS.md](research/COMPARISONS.md#5-decisive-head-to-head-experiment-protocol).
  Published comparison: position error against a reference track, fix
  availability, alert latency from zone exit to notification, and battery life
  in Normal mode.
- Someone outside the core team builds a working collar from the build guide
  and BOM alone, and the build is documented.
- A `LICENSE` file exists at the repository root ([README.md](README.md)
  states MIT, but `main` has no license file). A `v1.0.0` tag ships with a
  CHANGELOG section, firmware image hashes, and fab outputs attached.

## Cross-track dependencies

```mermaid
flowchart LR
    subgraph t0["Track 0: Verification"]
        v1["V1: make + hermetic CI"]
        v2["V2: protocol/ vectors"]
        v3["V3: bug-injection gate"]
        v4["V4: seeded E2E sim"]
        v5["V5: TLA+ model"]
    end
    subgraph t1["Track 1: Firmware"]
        m3["M3: uplink + bring-up"]
        m4["M4: sleep + power"]
        m5["M5: modes + provisioning"]
        m6["M6: OTA + soak"]
    end
    subgraph t2["Track 2: Backend"]
        b2["B2: owner auth"]
        b3["B3: polygons + push"]
        b4["B4: ops + load bench"]
    end
    subgraph t3["Track 3: Web"]
        f2["F2: login + PWA push"]
        f3["F3: native decision"]
    end
    subgraph t4["Track 4: Hardware"]
        h1["H1: bench validation"]
        h2["H2: PCB rev 1"]
        h3["H3: field trials + v1.0"]
    end
    v1 --> v3
    v2 --> v3
    v2 --> v4
    v2 --> v5
    v2 --> m3
    m3 --> h1
    m3 --> m4
    h1 --> m4
    h1 --> h2
    m4 --> m5
    m5 --> m6
    b2 --> b3
    b3 --> b4
    b2 --> f2
    b3 --> f2
    m6 --> h3
    h2 --> h3
    b4 --> h3
    f2 --> h3
    h3 --> f3
```

Sequencing, in order:

1. **V1 and V2 first.** Every later acceptance criterion assumes one command
   per check and one protocol definition. [#13] aligned the batch wire format
   by hand and added `host-sim e2e`, so batching works end to end on the host
   today. V2 is done ([#16]): that format is now pinned by `protocol/` golden
   vectors that both sides test in CI (gap 2, closed). V1 (`make` and CI
   Xtensa) remains, because the Xtensa build is still local only (gap 3); it
   is the immediate verification priority before hardware bring-up (the M3
   hardware half and H1).
2. **The M3 host half exists; its `make e2e` gate does not.** `host-sim e2e`
   against the Compose backend landed in [#13] and runs locally; since V4
   ([#23]), `host-sim vopr` runs the same stack against Compose in CI job
   `vopr-e2e`. Moving it into `make e2e` in CI (V1), with the wire format
   pinned by the V2 vectors, closes the host half. The bring-up half of M3, and H1, wait for the board
   and SIM.
3. **H1 decides the radio.** Its LTE-M/NB-IoT versus Cat-1 bis decision gates
   H2. If Cat-1 bis wins, the firmware gains a second modem driver and M4's
   power numbers have to be measured again on the new radio.
4. **B2 comes before any public deployment.** No hosted instance should accept
   real collars until owner auth and tenant isolation are in place.

## Keeping this file honest

- A PR that completes an item changes its tag to `Done (#N)` and adds the
  CHANGELOG entry in the same PR.
- Every number in this file or in [CHANGELOG.md](CHANGELOG.md) must be
  reproducible from a CI log or from a command given in the PR that introduced
  it. Numbers that come from a PR description rather than CI are labelled as
  such.
- Items that slip are re-scoped here, not silently dropped.

[#2]: https://github.com/lambdaclass/pet-tracker/pull/2
[#4]: https://github.com/lambdaclass/pet-tracker/pull/4
[#5]: https://github.com/lambdaclass/pet-tracker/pull/5
[#6]: https://github.com/lambdaclass/pet-tracker/pull/6
[#7]: https://github.com/lambdaclass/pet-tracker/pull/7
[#8]: https://github.com/lambdaclass/pet-tracker/pull/8
[#11]: https://github.com/lambdaclass/pet-tracker/pull/11
[#13]: https://github.com/lambdaclass/pet-tracker/pull/13
[#14]: https://github.com/lambdaclass/pet-tracker/pull/14
[#15]: https://github.com/lambdaclass/pet-tracker/pull/15
[#16]: https://github.com/lambdaclass/pet-tracker/pull/16
[#17]: https://github.com/lambdaclass/pet-tracker/pull/17
[#18]: https://github.com/lambdaclass/pet-tracker/pull/18
[#19]: https://github.com/lambdaclass/pet-tracker/pull/19
[#23]: https://github.com/lambdaclass/pet-tracker/pull/23
