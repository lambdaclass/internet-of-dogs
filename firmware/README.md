# pet-tracker firmware

Rust firmware for the pet-tracker collar, targeting the **LILYGO T-SIM7080G-S3**
(ESP32-S3 + SIMCom SIM7080G LTE-M/NB-IoT/GNSS modem + X-Powers AXP2101 PMU).

> **Status: Milestone 1 (M1).** The collar's decision logic and persistence
> are complete and tested on the host: the `tracker-core` wake-cycle
> controller (battery hysteresis, upload backoff, stationary duty cycle,
> boot-loop breaker, CRC-protected RTC state) and the power-loss-safe
> `storage` layer (flash telemetry queue and config store over any
> `NorFlash`). On the ESP32-S3 the firmware runs these as on-target
> self-tests and dry-runs one wake cycle against RAM-backed flash and stub
> radios. It does not yet power the modem, acquire fixes, upload telemetry,
> write the SPI flash, or deep-sleep. See [Roadmap](#roadmap).

## Architecture

The firmware is **host-first**: all domain logic and driver logic that can be
expressed without registers lives in portable `#![no_std]`, allocation-free,
`unsafe`-free crates that build and test on the development machine. Only the
board crate touches ESP32-S3 peripherals.

```mermaid
flowchart TB
    subgraph host["Host workspace (cargo test --workspace)"]
        core["tracker-core<br/>wake-cycle controller, policies,<br/>RTC state, ports"]
        sim["sim7080g<br/>RF typestate, HTTP limits"]
        axp["axp2101<br/>guarded rails, read-only driver"]
        st["storage<br/>flash queue + config store,<br/>record codecs, SimNorFlash"]
        hs["tools/host-sim<br/>multi-wake fault scenario,<br/>summary, partition checks"]
    end
    seq["sequential-storage 8<br/>(embedded-storage-async NorFlash)"]
    board["boards/lilygo-t-sim7080g-s3<br/>esp-hal + esp-rtos + Embassy<br/>M1 self-tests + dry-run wake<br/>(xtensa-esp32s3-none-elf, Docker)"]
    seq --> st
    core --> st
    core --> board
    sim --> board
    axp --> board
    st --> board
    core --> hs
    sim --> hs
    axp --> hs
    st --> hs
```

| Crate | Kind | Responsibility |
| --- | --- | --- |
| `crates/tracker-core` | `no_std` lib | Domain model (validated `TelemetryFix` mirroring the backend `POST /api/v1/telemetry` fields, `TrackingMode`, `BatteryTier`) and the collar's decision logic: `DeviceConfig`, battery hysteresis, deterministic upload backoff (`backoff`), stationary detection and adaptive sleep (`policy`), CRC32-protected `RtcState` with the boot-loop breaker, and the async wake-cycle controller `run_wake_cycle` over five ports (`PositionSource`, `TelemetryUplink`, `TelemetryQueuePort`, `BatteryReader`, `WakeClock`). See [Collar logic](#collar-logic). |
| `crates/sim7080g` | `no_std` lib | `Modem<T, S>` typestate (`PoweredOff`, `Idle`, `GnssActive`, `CellularActive`). GNSS and LTE share one RF front end, so a GNSS-to-cellular handover without passing through `Idle` does not compile (enforced by a `compile_fail` doctest). HTTP limits: 1024 B max body, 960 B batch budget, `AT+SHREQ` method codes. |
| `crates/axp2101` | `no_std` lib | AXP2101 register map, `ControllableRail` (DC3, BLDO1, BLDO2, ALDO3, with **no DC1 variant**), validated `Dc3VoltageMv` / `LdoVoltageMv`, single-bit read-modify-write helpers, TS-pin disable values, `BatteryStatus` decoding, read-only async driver over `embedded-hal-async` I2C. |
| `crates/storage` | `no_std` lib | `TelemetryQueue` (FIFO, drop-oldest when full) and `ConfigStore` on `sequential-storage` over any `embedded-storage-async` `NorFlash`; compact versioned record codecs for fixes and configuration (`StoredRecordHeader`, `codec`); `SimNorFlash`, a fault-injecting NOR flash model. Partition labels are shared with `partitions.csv`. See [Persistence](#persistence). |
| `tools/host-sim` | `std` bin + lib | Summary report that calls all four crates; the M1 multi-wake fault scenario (`scenario`), printed by the binary and asserted by `cargo test`; ESP-IDF partition table parser/validator. Its uplink is pointed at the real backend in M3. |
| `boards/lilygo-t-sim7080g-s3` | `no_std` bin | Separate Cargo workspace, Xtensa only. Verified pin and power map (`src/board.rs`) with compile-time checks; Embassy `main` (`src/main.rs`); M1 on-target self-tests and wake-cycle dry run (`src/self_test.rs`). |

### Robustness policy

Firmware must never abort on a recoverable condition. All four portable crates
and the board crate enforce:

| Lint | Level |
| --- | --- |
| `unsafe_code` | `forbid` |
| `clippy::unwrap_used`, `expect_used`, `panic`, `indexing_slicing`, `unreachable`, `todo`, `unimplemented`, `dbg_macro` | `deny` |
| `missing_docs` | `deny` |
| `clippy::mem_forget`, `large_stack_frames` | `deny` (board crate) |

The rules live in `[workspace.lints]` (`Cargo.toml`) and in `[lints]` of the
board crate. `clippy.toml` exempts tests from the panic-family lints, so tests
can still assert with `unwrap()`. That exemption covers only `#[test]`
functions and `#[cfg(test)]` modules, so each integration-test crate
(`tests/*.rs`) opts its shared helpers out with one `#![allow(...)]` that
states its reason. The policy was checked by injecting
`unwrap()`, slice indexing, and `unsafe` into scratch copies of the code: each
injection fails the build. The `unsafe` inside the `#[esp_rtos::main]` macro
expansion is accepted only because rustc does not report `unsafe_code` for
code generated by external macros. The board's own code cannot use `unsafe`.

## Collar logic

### Wake cycle

Every wake (every boot out of deep sleep, from M4 on) runs
`tracker_core::run_wake_cycle` exactly once. The cycle never fails: each
port error is recorded in the returned `WakeSummary` and handled in place.

1. `boot_count += 1`.
2. **Boot-loop breaker:** if 3 or more panics fell within 120 s, sleep
   900 s without touching any peripheral, not even the PMU.
3. **Battery tier** with hysteresis (below). A failed read keeps the
   previous tier.
4. **Critical battery:** skip GNSS, send at most one upload request, then
   sleep 3600 s (longer if the upload backoff needs more).
5. **GNSS, then upload.** Acquire a fix (45 s warm timeout once a position
   is known, 90 s cold) and queue it. Then, strictly after GNSS because both
   share the SIM7080G RF front end, flush the queue oldest first in batches
   (at most `max_batches_per_wake` requests):

   | Backend answer | `UploadOutcome` | Firmware action |
   | --- | --- | --- |
   | `2xx` | `Accepted` | Pop the batch, reset the backoff, continue. |
   | `409` | `DuplicateAccepted` | Same as `Accepted`: an idempotent re-upload after a lost acknowledgement. |
   | `400`, `413`, `415`, `422` | `MalformedRejected` | Retry the batch one fix at a time to isolate the bad fix; drop it and count it (`RtcState::dropped_malformed`). No backoff. |
   | `401`, `403`, `404`, `410` | `AuthOrDeviceRejected` | Keep the data; back off 1 h (±15 %). |
   | anything else, or no status | `TransientFailure` | Keep the data; exponential backoff. |

6. **Sleep:** compute the next sleep and advance the monotonic clock to the
   start of the next wake.

| Policy | Rule |
| --- | --- |
| Battery tiers | Enter Low at ≤ 20 % and Critical at ≤ 10 %. Leave Low at ≥ 25 %; leave Critical for Low at ≥ 15 % and for Normal at ≥ 25 %. External power always means Normal. Low turns Live into Normal; Critical forces Eco. |
| Upload backoff | `120 s × 2^(n−1)`, capped at 1800 s; 3600 s after an auth rejection; ±15 % jitter derived deterministically from the boot count. Never 0 and overflow-free (property-tested). It gates uploads only, never the fix cadence. |
| Sleep | Live 30 s, Normal 300 s, Eco 900 s (configurable). In Normal mode, every fix within `stationary_radius_m` (25 m) of the anchor fix extends a stationary streak; from the second one on, the interval doubles (`normal × 2^(streak−1)`) up to `stationary_max_interval_s` (1800 s). Movement resets it. Clamped to 15–7200 s. |
| Distance | Equirectangular approximation with a polynomial `cos` and integer square root (no `libm`, no NaN). Within 1 m + 0.1 % of haversine for \|latitude\| < 60° and up to 2 km (property-tested). |

`DeviceConfig` (defaults are valid by construction; tested):

| Field | Default | Valid range |
| --- | --- | --- |
| `tracking_mode` | Normal | Normal, Live, Eco |
| `live_interval_s` | 30 | 15–300 |
| `normal_interval_s` | 300 | 60–3600, ≥ `live_interval_s` |
| `eco_interval_s` | 900 | 300–7200, ≥ `normal_interval_s` |
| `stationary_max_interval_s` | 1800 | `normal_interval_s`–7200 |
| `stationary_radius_m` | 25 | 5–500 |
| `gnss_timeout_warm_s` / `gnss_timeout_cold_s` | 45 / 90 | 10–300, warm ≤ cold |
| `max_batches_per_wake` | 8 | 1–32 |
| `config_version` | 0 | an update must be strictly newer |
| `device_id` | all zero (unprovisioned) | 16-byte UUID (`format_uuid` renders it without allocating) |

An invalid stored configuration is replaced by the defaults for that wake. A
backend upload response can carry a configuration update
(`UplinkResponse::config_update`); it is accepted only if it is valid,
addressed to this device, and newer.

## Persistence

| Store | Medium | Survives | Integrity |
| --- | --- | --- | --- |
| `RtcState`, 59 B | RTC memory (board wiring in M4) | Deep sleep, panics, watchdog and brown-out resets; not a power cycle | Magic `PTRT`, version, IEEE CRC32. Any mismatch falls back to the defaults. Every single-bit flip is detected (tested exhaustively). |
| Telemetry queue | `telemetry` partition, 1 MiB (board wiring in M2) | Everything | `sequential-storage` page state machine and per-item CRC. |
| Configuration | `config` partition, 64 KiB (board wiring in M2) | Everything | `sequential-storage` map, record header, `validate()` on load. |

**Records.** Each record is a 6-byte `StoredRecordHeader` (magic `PT`, format
version 1, kind, little-endian length) followed by a little-endian payload.
A fix is 13 fixed bytes (latitude and longitude in microdegrees, UTC
seconds, a flags byte) plus only the optional fields that are present
(altitude, accuracy, speed, battery, RSSI): 19–34 B in total. A
configuration is 50 B. The decoders reject trailing bytes, reserved flag
bits and out-of-range values, and never panic (property-tested on arbitrary
and corrupted input).

**Queue.** `TelemetryQueue::push` appends. When the region is full it evicts
the oldest fixes one at a time and reports the exact count, which the
controller adds to `RtcState::dropped_queue_full`. Records that no longer
decode are removed instead of blocking the queue. If `sequential-storage`
reports corruption it cannot repair, the region is erased and counted
(`QueueStats::formats`): the collar loses its buffer but keeps working. The
storage cache is disabled, so no RAM state can disagree with the flash
after a reset. A 1 MiB partition holds about 26,000 typical fixes, roughly
three months at one fix per 5 min. Writes go sequentially around the ring,
so each 4 KiB sector is erased about once per lap, well within NOR
endurance.

**Power-loss testing.** `SimNorFlash` models the ESP32-S3 SPI flash: 4 KiB
erase sectors, 4-byte write granularity, NOR AND semantics (a write can only
clear bits; any attempt to set one is counted and asserted to be zero), and
alignment and bounds checks. `fail_after_ops(n, tear)` cuts power during the
n-th write or erase and leaves the target untouched, partially written, or
fully written. `storage/tests/power_loss.rs` replays a 690-operation workload
of pushes, pops (with eviction) and config saves, and cuts power at every one
of its 2234 flash writes and erases, in all three tear modes: 6702 crash
replays for each of 1-byte and 4-byte read granularity. After every reboot the
queue and the configuration equal either the state before the interrupted
operation or the state after it (for an evicting push, the pre-state minus
evicted fixes), and the device stays usable.

## Hardware: LILYGO T-SIM7080G-S3

Module: ESP32-S3-WROOM-1-N16R8 (16 MiB quad SPI flash, 8 MiB octal PSRAM).
Pin and rail data come from the vendor repository
[`Xinyuan-LilyGO/LilyGo-T-SIM7080G`](https://github.com/Xinyuan-LilyGO/LilyGo-T-SIM7080G)
(`examples/*/utilities.h`, block `LILYGO_ESP32S3_CAM_SIM7080G`, and the README
hardware notes). Register details come from XPowersLib, the vendor's PMU
library. The authoritative copy is `boards/lilygo-t-sim7080g-s3/src/board.rs`.

### Pinout

| Function | Signal | GPIO | Notes |
| --- | --- | --- | --- |
| SIM7080G | UART RX (ESP32 ← modem TXD) | 4 | 115200 baud |
| SIM7080G | UART TX (ESP32 → modem RXD) | 5 | |
| SIM7080G | PWRKEY | 41 | Idle low; vendor power-on holds it high for 1 s |
| SIM7080G | DTR | 42 | UART sleep control |
| SIM7080G | RI | 3 | Wake source; also a strapping pin |
| AXP2101 (I2C `0x34`) | SDA | 15 | |
| AXP2101 | SCL | 7 | |
| AXP2101 | IRQ | 6 | Active low |
| microSD (1-bit SDMMC) | CMD / CLK / DATA | 39 / 38 / 40 | Unused; rail off by default |
| User button (BOOT) | input | 0 | Active low; strapping pin |
| **Reserved** | Octal PSRAM | 35–37 | Exposed on the module, wired to PSRAM: never assign |
| **Reserved** | Flash/PSRAM bus | 26–34 | Not routed to module pads |
| **Reserved** | USB D-/D+ | 19–20 | USB-Serial-JTAG: flashing and log console |

`board.rs` rejects at compile time any edit that assigns a non-existent GPIO,
assigns one GPIO twice, or uses a reserved GPIO. At boot, `main.rs` also
checks that the peripherals it claims match the map.

### Power domains (AXP2101)

| Rail | Load | Setting | Firmware policy |
| --- | --- | --- | --- |
| DC1 | ESP32-S3 core | 3.3 V | **Never modify or disable.** Not representable in `axp2101::ControllableRail`. Shares enable register `0x80` with DC3; RMW helpers change exactly one bit (tested exhaustively). |
| BLDO1 | ESP32-S3 ↔ SIM7080G UART level shifter | factory | Must stay on: disabling returns `RailError::Protected`. |
| DC3 | SIM7080G main supply | 3000 mV (range 2700–3400 mV) | `Dc3VoltageMv` rejects anything outside the window or off the 100 mV grid. |
| BLDO2 | Active GNSS antenna | 3300 mV | Required for GNSS fixes. |
| ALDO3 | microSD card | off | Off by default. |

The board has no battery NTC. **TS-pin measurement must be disabled at PMU
initialisation, otherwise the charger refuses to charge** (vendor README note
3). `axp2101::rail::TsPinRegisters::with_ts_measurement_disabled` computes the
register values. The firmware does not write PMU registers yet (M2). The
SIM7080G cannot run GNSS and LTE at the same time (vendor README note 1), which
is why the modem is modelled as a typestate.

### Flash layout (`boards/lilygo-t-sim7080g-s3/partitions.csv`)

| Name | Type / subtype | Offset | Size | Purpose |
| --- | --- | --- | --- | --- |
| (bootloader) | | `0x000000` | 32 KiB | ESP-IDF 2nd-stage bootloader (espflash) |
| (partition table) | | `0x008000` | 4 KiB | |
| `otadata` | data / ota | `0x009000` | 8 KiB | Active OTA slot selector |
| `app0` | app / ota_0 | `0x010000` | 3 MiB | Firmware slot A (flashed by default) |
| `app1` | app / ota_1 | `0x310000` | 3 MiB | Firmware slot B (OTA target) |
| `config` | data / undefined | `0x610000` | 64 KiB | `sequential-storage` key/value config |
| `telemetry` | data / undefined | `0x620000` | 1 MiB | Power-loss-safe telemetry queue |
| (unallocated) | | `0x720000` | ~8.9 MiB | Reserved for growth |

`cargo test --workspace` parses this file and checks the layout: 64 KiB app
alignment, 4 KiB data alignment, no overlap with the bootloader or partition
table, no overlaps between partitions, the 16 MiB bound, equal OTA slot sizes,
an 8 KiB `otadata`, and `config`/`telemetry` labels matching `crates/storage`.
The Docker build also runs `espflash save-image` against the table, which fails
if the app outgrows `app0`.

## Building and testing

### Host checks (no embedded toolchain needed)

Requires a stable Rust toolchain ≥ 1.95 with `rustfmt` and `clippy`.

```sh
./firmware/scripts/check-host.sh
```

This runs `cargo fmt --check` (host workspace plus the board sources),
`cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace`, and finally runs `host-sim`, which prints the
summary and the multi-wake fault scenario. The test suites:

| Suite | Covers | Tests |
| --- | --- | --- |
| `tracker-core` unit tests | Config bounds, hysteresis, backoff, policy, RTC state codec and CRC, wire helpers | 56 |
| `tracker-core/tests/wake_cycle.rs` | Controller over scripted ports: step order, every upload outcome, malformed-fix isolation, backoff, critical battery, boot loop, hysteresis and stationary stretch across wakes, port failures, config fallback and updates | 20 |
| `tracker-core/tests/properties.rs` | `proptest`: hysteresis bands and stability, backoff and jitter bounds, RTC state round trip and all 472 single-bit flips, re-signed garbage, boot-loop window, distance vs. haversine, sleep bounds and monotonicity, `validate()` vs. an independent spec, UUID text | 19 |
| `storage` unit tests | Header, codecs (stable wire bytes), `SimNorFlash`, queue (FIFO, reopen, eviction, corruption recovery), config store | 32 |
| `storage/tests/properties.rs` | `proptest`: codec round trips; corrupted and arbitrary bytes never panic and decode only to canonical values; queue against a FIFO model with reopens and eviction | 7 |
| `storage/tests/power_loss.rs` | Power cut at every flash write and erase (above) | 2 × 6702 replays |
| `host-sim` tests | Multi-wake fault scenario (`tests/scenario.rs`), summary, modem cycle, partition table | 8 + 3 + 5 |
| `axp2101`, `sim7080g` | Register helpers (exhaustive single-bit RMW), RF typestate, `compile_fail` RF-exclusivity doctest | 14; 5 + 2 doctests |

The `host-sim` scenario drives the real controller, queue and config store
over `SimNorFlash` through ten wakes:

1. Two healthy uploads (`201`).
2. A backend outage (`503`): the fix is buffered and the backoff engages.
3. A batch the backend stores but whose acknowledgement is lost (`504`).
4. A power cut in the middle of a flash write. The next boot reopens the
   queue from the raw flash image and the RTC state from the last sleep.
5. Recovery: `409` for the re-sent batch, `201` for the rest, queue drained,
   backoff reset.
6. A fix with a GPS week-rollover date, dropped after a `400`.
7. A critical battery (GNSS skipped, 3600 s sleep).
8. Three panics within two minutes (900 s sleep with zero peripheral
   accesses).
9. A charger connection.

It ends by checking that every durably queued fix reached the backend.

### ESP32-S3 release build (Docker)

Requires Docker with BuildKit. Nothing else is installed on the host.

```sh
./firmware/scripts/build-esp32s3.sh
```

The build runs inside `firmware/Dockerfile`:

1. `toolchain`: `espressif/idf-rust:esp32s3_1.95.0.0`, pinned by digest
   (multi-arch, runs natively on Apple Silicon).
2. `build`: `cargo clippy --release -- -D warnings`, then
   `cargo build --release --locked`, which fails on any warning. Then
   `espflash save-image` (partition fit check) and a report with the ELF
   header, section sizes and SHA-256 hashes. The cargo registry and `target/`
   use BuildKit cache mounts, so rebuilds are incremental.
3. `artifact`: exports only the outputs to `firmware/target/esp32s3/`:
   - `lilygo-t-sim7080g-s3.elf`: flashable ELF with debug info
   - `lilygo-t-sim7080g-s3.app.bin`: app image for `app0`
   - `build-report.txt`

To re-resolve the board's `Cargo.lock` inside the pinned toolchain:

```sh
./firmware/scripts/build-esp32s3.sh --update-lockfile
```

To get an interactive shell in the toolchain:

```sh
docker build --target toolchain -t pet-tracker-fw-toolchain firmware
docker run --rm -it -v "$PWD/firmware:/work" \
    -w /work/boards/lilygo-t-sim7080g-s3 pet-tracker-fw-toolchain
```

BuildKit cache (including the firmware's registry and target caches) is
reclaimed with `docker builder prune`.

### Flashing (host)

Docker on macOS cannot reach USB serial devices, so flash from the host with
[`espflash`](https://github.com/esp-rs/espflash) ≥ 4.4
(`cargo install espflash --locked`). Run it from the board directory so that
`espflash.toml` (partition table, 16 MB flash) is picked up:

```sh
cd firmware/boards/lilygo-t-sim7080g-s3
espflash flash --monitor --chip esp32s3 ../../target/esp32s3/lilygo-t-sim7080g-s3.elf
```

espflash writes the app to `app0`. If a later OTA update has selected `app1`,
add `--erase-parts otadata` so that the bootloader returns to `app0`. Logs come
out of the USB-C port (USB-Serial-JTAG). The boot log shows the pin map, power
domains, the self-tests (record header, RTC state CRC and bit flips, fix and
config codecs), the AXP2101 probe result, the wake-cycle dry-run summary, and a
heartbeat every 10 s with the hysteresis-filtered battery tier. **This flow has
not been tested on hardware yet.**

## Toolchain and dependency versions

| Component | Version | Notes |
| --- | --- | --- |
| Xtensa toolchain | `esp` Rust 1.95.0.0, `xtensa-esp-elf-gcc` 15.2.0 | `espressif/idf-rust:esp32s3_1.95.0.0@sha256:ee04f9c2bd68…1372793a` |
| `esp-hal` | 1.2.3 | Features `esp32s3`, `log-04` |
| `esp-rtos` | 0.4.0 | Features `embassy`, `esp32s3`, `log-04` |
| `esp-bootloader-esp-idf` | 0.6.0 | `esp_app_desc!()` |
| `esp-println` / `esp-backtrace` | 0.18.0 / 0.20.0 | |
| `embassy-executor` / `embassy-time` | 0.10.0 / 0.5.2 | |
| `embedded-hal-async` | 1.0.0 | `axp2101` driver bus trait |
| `sequential-storage` | 8.0.2 | `default-features = false`; MSRV 1.87 |
| `embedded-storage-async` / `embedded-storage` | 0.4.2 / 0.3.2 | `NorFlash` traits (MSRV 1.87) |
| `proptest` | 1.12.0 | Host dev-dependency only: `default-features = false`, `std` |
| `embassy-futures` | 0.1.2 | `block_on` in host tests and `host-sim` |
| `espflash` (in image) | 4.4.0 | |

esp-hal 1.3.0 / esp-rtos 0.5.0 (released 2026-12-08) need Rust 1.100. The
newest official `idf-rust` image ships 1.95 (and `esp32s3_latest` still points
at 1.93), so the firmware stays on the 1.2 release train used by the matching
`esp-generate` 2.0.0 template. The portable crates declare
`rust-version = "1.95"` so they keep compiling with the pinned toolchain.

## Roadmap

| Milestone | Scope |
| --- | --- |
| M0 (done) | Workspace, portable `no_std` crates, strict lints, verified board map, partition table, Dockerized Xtensa build, Embassy heartbeat. |
| **M1** (this) | Collar logic and persistence, hardware-agnostic: `DeviceConfig`, battery hysteresis, upload backoff, stationary duty cycle, CRC32 `RtcState` and boot-loop breaker, the async wake-cycle controller; `sequential-storage` telemetry queue and config store with compact record codecs; property tests and power-loss fault injection; `host-sim` multi-wake fault scenario; on-target self-tests and wake-cycle dry run. |
| M2 | Hardware bring-up: AXP2101 writes (TS pin off, DC3 3.0 V, BLDO1 on, BLDO2 3.3 V, charger limits, PMU IRQ) behind `BatteryReader`; `esp-storage` under `TelemetryQueue`/`ConfigStore` on the `telemetry`/`config` partitions; async AT engine over the UART, PWRKEY sequencing, typestate transitions become async and fallible, `AT+CGNSINF` → `TelemetryFix` behind `PositionSource`. |
| M3 | Uplink and end-to-end: LTE-M/NB-IoT attach, HTTP(S) `POST /api/v1/telemetry` via `AT+SH*` within the 960 B budget behind `TelemetryUplink`; the `host-sim` scenario drives the same core against the backend (`backend/docker-compose.yml`). |
| M4 | Duty cycle and sleep: `run_wake_cycle` once per boot, deep sleep for `WakeSummary::next_sleep_s`, `RtcState` in RTC memory, panic-reason capture for the boot-loop breaker, wake on timer/button/PMU IRQ/modem RI, power measurements against the budget in the root README. |
| M5 | Modes and remote config: Normal/Live/Eco end to end, backend-driven configuration persisted through `ConfigStore`, device provisioning (`device_id`). |
| M6 | Field hardening and OTA: watchdog, brownout handling, OTA into `app0`/`app1` with rollback, long-run soak tests. |
