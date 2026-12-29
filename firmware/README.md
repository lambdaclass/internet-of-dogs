# Internet of Dogs firmware

Rust firmware for the Internet of Dogs collar, targeting the **LILYGO T-SIM7080G-S3**
(ESP32-S3 + SIMCom SIM7080G LTE-M/NB-IoT/GNSS modem + X-Powers AXP2101 PMU).

> **Status: Milestone 6 (M6): code complete, verified on host + Docker
> Xtensa. On one bench board, the phase watchdog, the panic breaker and
> short deep sleeps have run
> ([bench tests](../docs/hardware-bench-tests.md)), and so have GNSS fixes
> uploaded over LTE-M ([field walk](../docs/hardware-field-walk.md),
> [traced uploads](../docs/hardware-modem-upload-log.md)). The 72 h soak, the
> brown-out and OTA rollback demos, and the production flash encryption burn
> are still to do.**
> M6 hardens the collar for the field:
>
> - **Two hardware watchdogs** guard every wake: a 45 s phase watchdog
>   (TIMG0 MWDT) fed only at real progress boundaries, and a 300 s wake
>   ceiling (RTC WDT) that no wake cycle can feed. Both are disabled
>   right before deep sleep. Watchdog and brown-out resets are counted as
>   faults in the `RtcState`.
> - **Dual-slot OTA with automatic rollback** in the ESP-IDF layout
>   (`app0`/`app1`/`otadata`): an image is streamed over HTTPS `GET` into the
>   slot that is not running and checked against its SHA-256 twice, on the
>   stream and on a full read-back from flash. Only then is it activated, and
>   it is confirmed only after its first boot passes the boot gate:
>   self-tests, PMU and stores. An image that fails that gate is rolled back
>   to the previous one. **What the gate checks changed when the simulated
>   self-tests left the fleet image, so the rollback must be validated on
>   hardware again**
>   (see [the boot gate](#what-the-boot-gate-proves-and-what-changed)).
> - The **stack high-water mark** is logged before every sleep. Two opt-in
>   bench features, `bench-wdt-test` and `bench-ota-rollback-test`,
>   demonstrate the watchdog reset and the rollback on a bench board.
>
> The backend has no firmware endpoint yet, so the download path runs only
> in the self-tests (`self-test` builds and the host) and in `host-sim`.
> Flash encryption is documented but not enabled: burning it is irreversible
> and needs encrypted-write support first. See
> [Watchdogs, brown-out and OTA](#watchdogs-brown-out-and-ota-m6) and
> [Flash encryption](#flash-encryption-production).
>
> Since M5 a collar is provisioned **at runtime**. Its identity, bearer
> token, backend URL, APN and the backend's CA certificate live in the
> `config` partition. They are written from a USB-Serial console on the
> collar or by flashing an image built with `host-sim provision`, with the
> build-time `INTERNET_OF_DOGS_*` variables as a fallback. The token never leaves
> the collar or the tools in clear text (see [Provisioning](#provisioning)).
>
> Since M4 every boot is one wake: the board runs `run_wake_cycle` once and
> deep sleeps for `WakeSummary::next_sleep_s`, with the controller's
> `RtcState` in RTC slow memory, a panic handler that records a location
> code, and a boot-loop breaker (see
> [Deep sleep, panics and wake sources](#deep-sleep-panics-and-wake-sources-m4)).
> Since M3 the firmware speaks the backend's collar protocol (batched
> uploads to `POST /api/v1/telemetry/batch` with a bearer token, and the
> piggybacked `"config"` adopted). An **unprovisioned** collar runs the
> self-tests and a heartbeat with the radio off and serves the provisioning
> console; the bench features exercise deep sleep, the panic path, the
> watchdog and the rollback without a modem. The whole stack is verified on
> the host (`host-sim`, including the M4 boot path over simulated RTC
> memory, the M5 provisioning flows, the M6 OTA lifecycle, and
> `host-sim e2e` against the real backend). It builds warning-free for
> Xtensa (442 KiB, 14.39 % of `app0`). Verification milestone V4 adds
> `host-sim vopr`, a seeded, deterministic fault simulation of the same
> stack, which CI runs against the real Docker Compose backend (see
> [Deterministic fault simulation](#deterministic-fault-simulation-host-sim-vopr)).
> See [Roadmap](#roadmap).

## Architecture

For the design trade-offs (firmware stack, HTTPS versus MQTT, NOR flash
versus SD card), the verified hardware invariants, and the field
failure-modes matrix, see
[research/firmware-architecture.md](../research/firmware-architecture.md).

The firmware is **host-first**: all domain logic and driver logic that can be
expressed without registers lives in portable `#![no_std]`, allocation-free,
`unsafe`-free crates that build and test on the development machine. Only the
board crate touches ESP32-S3 peripherals.

```mermaid
flowchart TB
    subgraph host["Host workspace (cargo test --workspace)"]
        core["tracker-core<br/>wake-cycle controller, policies,<br/>RTC state, boot bookkeeping, ports"]
        sim["sim7080g<br/>async AT/URC driver, RF typestate,<br/>GNSS, LTE-M, HTTPS, JSON, SimModem"]
        axp["axp2101<br/>guarded async driver,<br/>board bring-up, SimPmu"]
        st["storage<br/>flash queue + config store,<br/>record codecs, SimNorFlash"]
        app["collar-app<br/>one wake and the warm Live chain,<br/>provisioning, CA sync, OTA install,<br/>RTC bookkeeping, self-tests"]
        hs["tools/host-sim<br/>fault scenario, driver runs, partition checks,<br/>e2e flow and VOPR fault simulation<br/>(live backend or in-process mock)"]
    end
    seq["sequential-storage 8<br/>(embedded-storage-async NorFlash)"]
    board["boards/lilygo-t-sim7080g-s3<br/>esp-hal + esp-rtos + Embassy + esp-storage<br/>real PMU, SPI flash and SIM7080G;<br/>one wake per boot, deep sleep, RTC memory<br/>(xtensa-esp32s3-none-elf, Docker)"]
    be["backend/ (Elixir + TimescaleDB)<br/>POST /api/v1/telemetry/batch"]
    seq --> st
    core --> st
    core --> app
    sim --> app
    st --> app
    app --> board
    app --> hs
    core --> board
    sim --> board
    axp --> board
    st --> board
    core --> hs
    sim --> hs
    axp --> hs
    st --> hs
    hs -.->|HTTP, e2e and vopr| be
    board -.->|LTE-M HTTPS| be
```

| Crate | Kind | Responsibility |
| --- | --- | --- |
| `crates/tracker-core` | `no_std` lib | Domain model (validated `TelemetryFix` mirroring the backend `POST /api/v1/telemetry` fields, `TrackingMode`, `BatteryTier`) and the collar's decision logic: `DeviceConfig`, battery hysteresis, deterministic upload backoff (`backoff`), stationary detection and adaptive sleep (`policy`), CRC32-protected `RtcState` with the boot-loop breaker, the M4 boot bookkeeping (`boot`: the `SleepMeta` record, `ResetCause`, `RtcState::apply_boot`, `reconcile_sleep`; `panic_code` and `panic_location_code`), and the async wake-cycle controller `run_wake_cycle` over five ports (`PositionSource`, `TelemetryUplink`, `TelemetryQueuePort`, `BatteryReader`, `WakeClock`). `UplinkResponse` reports how many fixes a request carried (`fixes_sent`) and any piggybacked `DeviceConfig`; `parse_uuid` / `format_uuid` convert device IDs without allocating. No external dependencies. See [Collar logic](#collar-logic). |
| `crates/sim7080g` | `no_std` lib | Async SIM7080G driver over any `embedded-io-async` 0.7 UART: AT/URC engine, `Modem<T, C, S>` typestate (`PoweredOff`, `Idle`, `GnssActive`, `CellularActive`) with fallible transitions that hand the modem back on failure, power sequencing and escalating recovery through the `ModemControl` trait (PWRKEY, DC3, BLDO2, delays, timeouts), `+CGNSINF` parser and `acquire_fix`, LTE-M/NB-IoT attach, HTTPS/TLS 1.2 client (`AT+SH*`) with the response streamed in `AT+SHREAD=<offset>,<len>` chunks (M6: also streaming `GET` downloads of any size, such as a firmware image, into a `DownloadSink`), the backend JSON encoders (one fix, and the `/api/v1/telemetry/batch` envelope), the streaming `"config"` downlink extractor and strict parser (`config_json`), and `ModemSession`, the `PositionSource` / `TelemetryUplink` adapters through which `run_wake_cycle` drives the modem (plus `http_get_stream` for downloads). GNSS and LTE share one RF front end, so a GNSS-to-cellular handover without passing through `Idle` does not compile (`compile_fail` doctests). Feature `sim`: `SimModem`, a deterministic simulated modem with fault injection. See [SIM7080G driver](#sim7080g-driver). |
| `crates/axp2101` | `no_std` lib | AXP2101 register map, `ControllableRail` (DC3, BLDO1, BLDO2, ALDO3, with **no DC1 variant**), validated `Dc3VoltageMv` / `LdoVoltageMv`, `BatteryStatus` and battery-voltage decoding, and an async driver over `embedded-hal-async` I2C whose writes all go through one guarded read-modify-write path: TS-pin disable, rail enable/disable, DC3 and LDO voltages, and the `init_t_sim7080g_s3` bring-up. Interrupts: `IrqMask` (24 sources) with `set_irq_enable`, `irq_status` and `clear_irq_status`, whose write-1-to-clear path can address only the three status registers. Feature `sim`: `SimPmu`, a register file that logs writes, flags any DC1 change and models the write-1-to-clear status registers. See [AXP2101 driver](#axp2101-driver). |
| `crates/storage` | `no_std` lib | `TelemetryQueue` (FIFO, drop-oldest when full) and `ConfigStore` on `sequential-storage` over any `embedded-storage-async` `NorFlash`; compact versioned record codecs for fixes and configuration (`StoredRecordHeader`, `codec`); `SimNorFlash`, a fault-injecting NOR flash model. M5: `ProvisioningData` (validated identity, token, backend, APN, CA name; the token redacted by every `Debug`/`Display`), the chunked CA certificate with its SHA-256 (`ca_cert`, `sha256`) and modem sync record, all in the same `ConfigStore`; and `ProvisioningConsole` (`console`), the line-oriented provisioning console the board serves on USB. M6: `ota`, the dual-slot OTA engine: `OtaWriter` streams an image into the inactive slot (image magic, per-sector erase, SHA-256 on the stream and on a full flash read-back), and `OtaDataStore` reads and writes the ESP-IDF `otadata` (CRC, activation writing only the inactive copy, confirmation, rollback, the update guard, and a model of the bootloader's selection). Partition labels are shared with `partitions.csv`. See [Persistence](#persistence) and [Provisioning](#provisioning). |
| `crates/collar-app` | `no_std` lib | What the collar does with the crates above, without its board. The board and the host run this same code; the platform comes in through small traits. `wake`: one provisioned wake (CA sync, `run_wake_cycle`, configuration saved, the warm Live chain, modem off) over `WakePlatform`; only its `&mut self` method `feed_between_cycles` restarts the wake ceiling, so a cycle cannot. `provisioning`: flash record, then build-time credentials (`BuildTimeEnv`), then none. `ca_sync`: whether the modem needs the stored certificate. `ota`: download, verify and activate an update into an `OtaSink` (`OtaInstaller` is the one over a real slot). `rtc_image`: boot, panic and sleep bookkeeping over `RtcImages`. `self_test`: the pure self-tests, always built; feature `self-test` adds the ones that run the drivers, the console, the OTA lifecycle and a wake cycle over their simulators. The host runs every self-test as a `#[test]`. `wifi_scan`: the privacy filter, home match and log text of a passive Wi-Fi scan; only `bench-wifi-scan` uses it. |
| `tools/host-sim` | `std` bin + lib | Summary report that calls the driver, storage and logic crates; the M2 driver runs (`drivers`: `+CGNSINF` → `TelemetryFix` → JSON, one full simulated wake with HTTPS upload, and the PMU bring-up with its write log); the M1 multi-wake fault scenario (`scenario`), printed by the binary and asserted by `cargo test`; ESP-IDF partition table parser/validator; the M3 end-to-end flow (`e2e`) against the real backend or an in-process model of it (`mock_backend`), over a plain-HTTP `ureq` client with typed `serde` bodies (`backend_api`); the simulated collar both end-to-end runs share (`collar`); the M4 boot path over simulated RTC memory (`deep_sleep`); M5 `provision` / `inspect-config` (`provision`): verified `config` partition images and the CA sync flow; the V4 deterministic fault simulation (`vopr`): a seeded workload, the in-process `FaultProxy` that forwards to the backend over HTTP, and an independent oracle; M6: the OTA download, activation, confirmation and rollback end to end, and watchdog and brown-out resets (`tests/ota.rs`, `SimChip::hang_until_watchdog` / `brownout`). See [End-to-end](#end-to-end-against-the-backend-host-sim-e2e), [Provisioning](#provisioning) and [Deterministic fault simulation](#deterministic-fault-simulation-host-sim-vopr). |
| `boards/lilygo-t-sim7080g-s3` | `no_std` bin | Separate Cargo workspace, Xtensa only. It contains:<br/>• the verified pin and power map (`src/board.rs`), with compile-time checks;<br/>• the SPI flash partitions under the stores, and the OTA layout with the booted slot (`src/flash.rs`, `esp-storage`);<br/>• the AXP2101 bring-up, battery reads, rails and wake interrupts, every transaction bounded (`src/pmu.rs`);<br/>• the SIM7080G UART, PWRKEY and DTR, lent to the drivers for one wake and isolated for sleep (`src/modem_hw.rs`);<br/>• the platform behind `collar_app::wake` (`src/wake.rs`);<br/>• the `RtcState` and `SleepMeta` images in RTC slow memory (`src/rtc_mem.rs`);<br/>• the panic handler (`src/panic.rs`);<br/>• boot inspection, wake sources and deep-sleep entry (`src/sleep.rs`);<br/>• the provisioning console on USB-Serial-JTAG (`src/console_io.rs`);<br/>• M6: the two-layer hardware watchdog (`src/watchdog.rs`), the stack high-water monitor (`src/stack.rs`), and the OTA boot gate (`src/ota.rs`);<br/>• bench mode and the `bench-*` features (`src/bench.rs`, `src/modem_diag.rs`, `src/wifi_bench.rs`).<br/>The Embassy `main` (`src/main.rs`) arms the watchdogs, inspects the boot, applies the boot-loop breaker, mounts the flash, reads `otadata` and resolves the provisioning. It then runs the self-tests and the PMU bring-up (skipped on a provisioned collar's deep-sleep wakes, unless a new OTA image awaits verification), then the OTA boot gate. Then a `BootMode`, chosen once, says what the boot is for: one collar wake and deep sleep (provisioned; after a button wake on USB power, a console maintenance window first) or a heartbeat with the radio off and the console on (unprovisioned). A compile-time check proves that esp-hal's async UART is a `sim7080g::Transport`. |

### Robustness policy

Firmware must never abort on a recoverable condition. All five portable crates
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
expansion, and the `#[unsafe(link_section = ".rtc_slow.persistent")]` that
`#[esp_hal::ram(unstable(rtc_slow, persistent))]` emits for the RTC-memory
images, are accepted only because rustc does not report `unsafe_code` for
code generated by external macros. The board's own code cannot use `unsafe`:
the RTC images are arrays of `portable_atomic::AtomicU8` rather than a
`static mut`, and the panic handler is plain safe Rust. The heap of
`bench-wifi-scan` comes from an external macro too (`heap_allocator!`).

## Collar logic

### Wake cycle

Every wake (since M4, every boot of a provisioned collar) runs
`tracker_core::run_wake_cycle` exactly once, then the board deep sleeps. The cycle never fails: each
port error is recorded in the returned `WakeSummary` and handled in place.

1. `boot_count += 1`.
2. **Boot-loop breaker:** if 3 or more panics fell within 120 s, sleep
   900 s without touching any peripheral, not even the PMU. On the board
   the same test runs earlier, right after the RTC state is read and before
   the PMU or the flash are touched (`sleep::enter_boot_loop_sleep`), so
   this branch of the controller is a second line of defence.
3. **Battery tier** with hysteresis (below). A failed read keeps the
   previous tier.
4. **Critical battery:** skip GNSS, send at most one upload request (plus
   the isolation of a malformed fix, see step 5), then
   sleep 3600 s (longer if the upload backoff needs more). The wake that
   *enters* the critical tier takes one **last-gasp fix**. That fix carries
   the critical battery level and the last position to the backend, which
   needs a point with `battery_pct <= 10` to raise its `critical_battery`
   alert.
5. **GNSS, then upload.** Acquire a fix (75 s warm timeout once a position
   is known, 90 s cold) and queue it. Then, strictly after GNSS because both
   share the SIM7080G RF front end, flush the queue oldest first in batches
   (at most `max_batches_per_wake` requests). Only the fixes a request
   actually carried (`UplinkResponse::fixes_sent`, limited by the 960 B
   body) are popped; the rest go in the next request. The status
   classification below is part of the collar-backend contract
   ([../protocol/README.md](../protocol/README.md), section 5) and every row
   is checked against `protocol/vectors/status_outcomes.json`:

   | Backend answer | `UploadOutcome` | Firmware action |
   | --- | --- | --- |
   | `2xx` | `Accepted` | Pop the batch, reset the backoff, continue. |
   | `409` | `DuplicateAccepted` | Same as `Accepted`: an idempotent re-upload after a lost acknowledgement. |
   | `400`, `413`, `415`, `422` | `MalformedRejected` | Retry the batch one fix at a time to isolate the bad fix; drop it and count it (`RtcState::dropped_malformed`). No backoff. The first 8 of these retries in a wake do not count against `max_batches_per_wake`, so a wake limited to one request still gets past the bad fix. |
   | `401`, `403`, `404`, `410` | `AuthOrDeviceRejected` | Keep the data; back off 1 h (±15 %). |
   | anything else, or no status | `TransientFailure` | Keep the data; exponential backoff. |

6. **Sleep:** compute the next sleep and advance the monotonic clock to the
   start of the next wake. If this wake adopted a configuration update, the
   sleep is computed from the **updated** configuration and its effective
   mode (battery demotions still apply), so a remote mode change takes
   effect within one interval: a Normal collar switched to Live sleeps 30 s
   at once (300 s on a Low battery, where Live is demoted to Normal), and
   one switched to Eco sleeps 900 s. `WakeSummary::mode` still reports the
   mode the wake ran under.

   **Live warm loop** (`collar_app::wake`). After a cycle, `run_wake` asks
   `tracker_core::live_warm_decision` whether to deep-sleep or to keep the
   modem warm for the next cycle. It answers `StayWarm { wait_s }` only if
   the cycle was not inert by the boot-loop breaker, the battery was read,
   the cycle needed no modem hard reset, fewer
   than `MAX_LIVE_WARM_CYCLES` (60) warm cycles ran in this boot, the
   effective mode of the active configuration is Live, and GNSS got a fix;
   `wait_s` is the rest of `next_sleep_s` after the cycle's own duration,
   at least `MIN_LIVE_WARM_WAIT_S` (5 s). `run_wake` then parks the modem
   with `ModemSession::park_idle` (data session closed, `DC3` on, GNSS
   antenna off), waits in 1 s ticks (the user button ends the wait), sets
   `RtcState::monotonic_secs` to the time really elapsed, saves `RtcState`
   to RTC memory, and runs the next cycle, so the receiver can hot start
   instead of starting from scratch after `DC3` was cut. Any other answer,
   a park that fails or needs a hard reset, or the button ends the chain:
   the modem is powered off
   and the collar deep-sleeps as above. Each cycle stays bounded by the
   300 s wake ceiling, fed only between two warm cycles. Without the loop, a
   [field walk](../docs/hardware-field-walk.md) saw a Live cadence of 71 to
   86 s instead of 30 s. With it, one warm cycle had its first qualifying fix
   after 25.4 s, against 69.0 s and 89.3 s for
   [cold starts](../docs/hardware-modem-quirks.md#cgnsxtra--2-never-clears).
   Still open: `acquire_fix` can accept a
   [stale fix](../docs/hardware-modem-quirks.md#a-quick-gnss-restart-can-repeat-the-last-fix)
   after a quick GNSS restart, and the Live cadence has not been measured on
   an untethered walk with the production build.

| Policy | Rule |
| --- | --- |
| Battery tiers | Enter Low at ≤ 20 % and Critical at ≤ 10 %. Leave Low at ≥ 25 %; leave Critical for Low at ≥ 15 % and for Normal at ≥ 25 %. External power always means Normal. Low turns Live into Normal; Critical forces Eco. |
| Upload backoff | `120 s × 2^(n−1)`, capped at 1800 s; 3600 s after an auth rejection; ±15 % jitter derived deterministically from the boot count. Never 0 and overflow-free (property-tested). It gates uploads only, never the fix cadence. |
| Sleep | Live 30 s, Normal 300 s, Eco 900 s (configurable). In Normal mode, every fix within `stationary_radius_m` (25 m) of the anchor fix extends a stationary streak; from the second one on, the interval doubles (`normal × 2^(streak−1)`) up to `stationary_max_interval_s` (1800 s). Movement resets it. Clamped to 15–7200 s. |
| Distance | Equirectangular approximation with a polynomial `cos` and integer square root (no `libm`, no NaN). Within 1 m + 0.1 % of haversine for \|latitude\| < 60° and up to 2 km (property-tested). |

`DeviceConfig` (defaults are valid by construction; tested; the wire
format, bounds, and rules are specified in
[../protocol/README.md](../protocol/README.md), section 6):

| Field | Default | Valid range |
| --- | --- | --- |
| `tracking_mode` | Normal | Normal, Live, Eco |
| `live_interval_s` | 30 | 15–300 |
| `normal_interval_s` | 300 | 60–3600, ≥ `live_interval_s` |
| `eco_interval_s` | 900 | 300–7200, ≥ `normal_interval_s` |
| `stationary_max_interval_s` | 1800 | `normal_interval_s`–7200 |
| `stationary_radius_m` | 25 | 5–500 |
| `gnss_timeout_warm_s` / `gnss_timeout_cold_s` | 75 / 90 | 10–300, warm ≤ cold |
| `max_batches_per_wake` | 8 | 1–32 |
| `config_version` | 0 | an update must be strictly newer |
| `device_id` | all zero (unprovisioned) | 16-byte UUID (`format_uuid` renders it without allocating) |

An invalid stored configuration is replaced by the defaults for that wake. A
backend upload response can carry a configuration update
(`UplinkResponse::config_update`). It is accepted only if it is valid,
addressed to this device, and newer. An echo of the running version is
ignored; any other rejection is counted in
`WakeSummary::config_updates_rejected`. The board persists an accepted
update through `ConfigStore` before it sleeps, and that sleep already uses
it (step 6).

## Persistence

| Store | Medium | Survives | Integrity |
| --- | --- | --- | --- |
| `RtcState`, 59 B | RTC slow memory, `.rtc_slow.persistent` (M4, `src/rtc_mem.rs`) | Deep sleep, panics, watchdog and brown-out resets; not a power cycle | Magic `PTRT`, version, IEEE CRC32. Any mismatch falls back to the defaults. Every single-bit flip is detected (tested exhaustively). |
| `SleepMeta`, 18 B | RTC slow memory, next to `RtcState` (M4) | Same as `RtcState` | Magic `PTSM`, version, reserved flag bits zero, IEEE CRC32; every single-bit flip detected. Read and flag-cleared on every boot. |
| Telemetry queue | `telemetry` partition, 1 MiB (`esp-storage`, M3) | Everything | `sequential-storage` page state machine and per-item CRC. |
| Configuration (map key 1) | `config` partition, 64 KiB (`esp-storage`, M3) | Everything | `sequential-storage` map, record header, `validate()` on load. |
| `ProvisioningData` (key 2, ≤ 317 B) | `config` partition (M5) | Everything but `wipe confirm` | Record header and version; every field re-validated on load. Carried across a format of the partition. |
| CA certificate: metadata (key 3) + up to 8 chunks of 384 B (keys 16..23), ≤ 3072 B PEM | `config` partition (M5) | Everything but `wipe confirm` | Chunks written first, metadata (name, length, chunk count, SHA-256) last, so a cut save leaves the old certificate or none, never a mixed one; every load re-hashes the chunks (`Corrupted` on any mismatch). |
| CA sync record (key 4) | `config` partition (M5) | Everything but `wipe confirm` | Name and SHA-256 of the certificate last written into the modem; removed when a different certificate is saved. Carried across a format. |
| `otadata`: two 32 B `esp_ota_select_entry_t` copies | `otadata` partition, 8 KiB (M6) | Everything | Read by the ESP-IDF bootloader: the valid copy (CRC-32 of `ota_seq`) with the highest sequence that is not `Invalid`/`Aborted` selects the slot. Every change erases and rewrites one copy only, so a power cut leaves the other intact (see [OTA](#dual-slot-ota-with-automatic-rollback)). |
| Firmware images | `app0` / `app1`, 3 MiB each (M6) | Everything | An update is written only into the slot that is not running, and selected only after its SHA-256 matched on the stream and on a full read-back. |

**On the board** (`src/flash.rs`):

- **Lookup.** The board reads the ESP-IDF partition table
  (`esp-bootloader-esp-idf`, MD5-checked) and finds `config` and
  `telemetry` by label. Each must be a raw `data`/`undefined` partition,
  neither encrypted nor read-only, and 4 KiB aligned. Since M6 it also
  finds `otadata` (`data`/`ota`, exactly 8 KiB), `app0` (`app`/`ota_0`) and
  `app1` (`app`/`ota_1`), and the slot the bootloader booted
  (`PartitionTable::booted_partition`, matched by offset). Every entry is
  matched on its raw type and subtype bytes, because
  `PartitionEntry::partition_type` panics on subtypes it does not know. A
  missing or unusable OTA layout disables updates and nothing else.
- **Windows.** Each store gets a bounds-checked `PartitionFlash` window
  that implements the async `NorFlash` / `MultiwriteNorFlash` traits over
  `esp_storage::FlashStorage`. Offsets are relative to the partition, so
  nothing outside it can be touched.
- **Sharing.** Both windows share one `FlashStorage` in a `RefCell`. It is
  borrowed for one blocking ROM call at a time, never across an `.await`.
  A reentrant access returns an error instead of panicking.
- **Cost.** An erase blocks the executor for tens of milliseconds. The
  collar runs a single task, so nothing else waits. Every operation feeds
  the phase watchdog afterwards (M6). Formatting the 1 MiB `telemetry`
  partition takes far longer than one watchdog period, but each erase
  proves progress.

Opening the stores and reading them back at boot writes nothing.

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

## Deep sleep, panics and wake sources (M4)

The collar spends almost all of its life in ESP32-S3 deep sleep. A wake from
deep sleep is a reset: RAM is lost and `main` starts over. Only RTC slow
memory, the RTC timer and the AXP2101's registers carry anything across.

### One boot, one wake

`src/main.rs` runs, in order:

1. `StackMonitor::init`, esp-hal init, the esp-rtos scheduler and the
   Embassy executor.
2. `Rtc`, then the **watchdogs armed** (`Watchdogs::arm`) before the boot is
   inspected, then `LowPower` and `WakePins` (GPIO0, GPIO6, GPIO3 as inputs
   with pull-ups).
3. **`sleep::inspect_boot`**: the reset reason (`reset_reason`), the wake
   cause and the pin that caused it, the RTC timer, then the two RTC images
   (`collar_app::rtc_image`). It calls `RtcState::apply_boot` and writes the
   state back at once, so a panic later in the boot builds on it.
   `BootReport::log` prints all of it.
4. **Boot-loop breaker** (`sleep::enter_boot_loop_sleep`): with three panics
   within 120 s, count the wake, project the clock 900 s ahead and sleep 900 s
   on the timer alone. No GPIO wake source is armed, and the PMU, the flash
   and the modem are not touched.
5. Flash mount, plus the OTA layout and the **`otadata` read**
   (`OtaBootGate::inspect`): the running slot, its sequence and state, the
   fallback.
6. Provisioning, then the banner. On a provisioned collar's deep-sleep wake
   the banner is one line and the self-tests and the dry run are skipped, so
   the wake is short. An image awaiting verification (`New` or
   `PendingVerify`) forces a **full boot** instead.
7. Self-tests, which return pass or fail.
8. PMU bring-up (idempotent), then the pending AXP2101 interrupts are
   logged and cleared. They say why GPIO6 woke the collar: `VBUS_INSERT`,
   `VBUS_REMOVE` or `PKEY_SHORT`.
9. The stores read back and, in a `self-test` build, the wake-cycle dry run.
10. **OTA boot gate** (`OtaBootGate::confirm`).
11. **Provisioned:** one wake (`collar_app::wake`: `run_wake_cycle`, in Live
    mode possibly a warm chain of them); the modem powered off, with the
    rails cut directly if it does not confirm; a configuration update saved;
    the modem drivers dropped; then `sleep::enter_deep_sleep(next_sleep_s)`,
    which logs `stack high-water observed: N B` and disables both watchdogs
    right before `sleep_deep`.
    **Unprovisioned:** the bench heartbeat, or the bench features below.

### RTC memory layout

Two `#[esp_hal::ram(unstable(rtc_slow, persistent))]` statics in
`src/rtc_mem.rs`, 80 B of `.rtc_slow.persistent` in total (`NOLOAD`: never
zeroed or initialised by the startup code):

| Static | Bytes | Content |
| --- | --- | --- |
| `RTC_STATE_BYTES` | 59 | `RtcState::encode()`: boot count, monotonic clock, panic window (count, start, last code), battery tier, last fix, stationary streak, backoff, last UTC, drop and modem-reset counters; magic `PTRT`, CRC32 |
| `SLEEP_META_BYTES` | 18 | `SleepMeta::encode()`: `planned_sleep_s`, `pre_sleep_rtc_s` (RTC timer at sleep entry), flags `panic_recorded` and `deep_sleep_entered`; magic `PTSM`, CRC32 |

Both are `[portable_atomic::AtomicU8; N]` (esp-hal's `Persistable`, valid
for any bit pattern), so no `unsafe` is needed to read or write them. A copy
is not atomic: a reset in the middle of a store leaves a torn image, which
the CRC rejects, and the boot falls back to the defaults as after a
power-on. `RtcSleepConfig::deep()` sets `rtc_slowmem_pd_en`, which
esp-hal 1.2.3's ESP32-S3 sleep code never applies. The board still clears
it explicitly. Hardware has to confirm that the images survive (the
1,000-wake soak).

**Clock reconciliation.** `run_wake_cycle` ends by projecting the monotonic
clock to the start of the next wake (`end + next_sleep_s`). Before
`sleep_deep`, the board saves `SleepMeta::before_sleep(next_sleep_s,
rtc_timer_now)`. The next boot is a deep-sleep wake with a decoded state and
`deep_sleep_entered` set, so `apply_boot` measures the real sleep
(`rtc_timer_now - pre_sleep_rtc_s`) and calls `reconcile_sleep`:

- an early wake subtracts the difference, never going below the pre-sleep
  clock;
- a late wake adds it (both saturating).

The clock therefore shows real time after a button, charger or PMU wake,
and an upload backoff or a boot-loop window cannot expire ahead of time.

### Panic handler and breaker

`src/panic.rs` replaces `esp-backtrace`'s handler (feature `panic-handler`
off):

1. An `AtomicBool` lets it run once. A nested panic resets at once.
2. It computes a location code: `panic_location_code(file, line)`, an FNV-1a
   hash of the file plus the line, always `>= 0x0100`. The codes below that
   are reserved: `NONE = 0`, `PANIC_GENERIC = 1` (no location),
   `WDT_RESET = 2`, `BROWNOUT_RESET = 3`.
3. `collar_app::rtc_image::record_panic(uptime_s, code)` runs
   `RtcState::record_panic_at_uptime`. That updates the panic window and the
   last code, and advances the monotonic clock to the crash, so the next
   boot's breaker check sees the window on the same time line. It also sets
   `SleepMeta::panic_recorded`. This happens **before** any output, so a hang
   on the console cannot lose the record.
4. It prints the message, the code, the window count and the backtrace
   (program counters for `addr2line`).
5. `software_reset()`.

A watchdog or brown-out reset that no panic announced is counted by
`apply_boot` as `WDT_RESET` or `BROWNOUT_RESET`. One that follows an
announced panic is not counted twice. Since M6 a hang is reset by the
hardware watchdogs (see [Two-layer hardware watchdog](#two-layer-hardware-watchdog)),
including a panic handler that hangs in step 4. The phase watchdog is not
fed there and resets the chip within 45 s, and the panic recorded in step 3
is counted once.

### Wake sources and the anti-wake-storm guard

| Source | Pin | Armed as |
| --- | --- | --- |
| RTC timer | — | `LowPower::set_wakeup_deadline(now + max(sleep_s, 1) s)` |
| User button | GPIO0 (external pull-up) | `LowLevel`, RTC (ext1) path |
| AXP2101 `IRQ` | GPIO6 (open drain) | `LowLevel`, RTC path |
| SIM7080G `RI` | GPIO3 | `LowLevel`, RTC path |

On the ESP32-S3 the three pins share ext1 ("any low"). A level wake on a
line that is already low would end every sleep at once and drain the
battery in a reboot loop. `enter_deep_sleep` therefore arms a pin only if it
reads **high** and logs every armed and every skipped pin. The timer always
wakes the collar, and the next sleep checks again. The PMU interrupts are
cleared just before the check, so GPIO6 is released unless a new event
arrives.

### AXP2101 interrupts

Before every sleep, each step bounded by `PMU_TIMEOUT`:

1. `set_irq_enable(IrqMask::SLEEP_WAKE_DEFAULTS)` enables exactly
   `VBUS_INSERT`, `VBUS_REMOVE` and `PKEY_SHORT` (INTEN2 = `0xC8`, INTEN1
   and INTEN3 = 0). It goes through the guarded read-modify-write path, so
   unchanged registers are not rewritten.
2. `clear_irq_status()` reads INTSTS1..3 and writes back exactly the pending
   bits, skipping registers with nothing pending. An event that arrives
   between the read and the write stays pending.

At boot the pending set is logged and cleared again.

### Pins in deep sleep

- **Modem pins.** After the wake, `ModemPins::isolate` turns GPIO4/5 (UART),
  GPIO41 (PWRKEY) and GPIO42 (DTR) into high-impedance pads: output driver
  off, input buffer off, no pull. esp-hal isolates GPIO41/42 at sleep entry
  anyway, but leaves the RTC-capable GPIO4/5 alone. This is stricter than a
  floating input, because the input buffer is off too.
- **Modem rails.** `DC3` (modem) and `BLDO2` (GNSS antenna) are off.
- **BLDO1 stays on** (the level shifter between the ESP32-S3 and the modem).
  The driver refuses to disable it, and it keeps `RI` and the UART lines at
  defined levels. Its quiescent current is part of the sleep budget to
  measure.

### Bench features (unprovisioned builds)

| Feature | Behaviour |
| --- | --- |
| *(none)* | The fleet image. Unprovisioned: heartbeat every 10 s, radio off. |
| `self-test` | **Any build, provisioned or not.** Every full boot also runs the self-tests that need a simulator (drivers, console, CA sync, OTA lifecycle, HTTPS `GET` into a slot) and a dry run of the wake cycle, and the OTA boot gate requires them. For qualification: they add 262 KB to the app image and 36 KB of static RAM, so the fleet image leaves them out (see [what the boot gate proves](#what-the-boot-gate-proves-and-what-changed)). Every `bench-*` feature below turns it on. |
| `ceng-neighbor-wait` | **Any build; a no-op unprovisioned.** The fleet image for an untethered walk that collects neighbor cells next to GNSS fixes. `AT+CENG=1,1` stays on from the attach; once `AT+SHCONN` is done, `AT+CENG?` is asked every 2 s until it has two neighbors or 30 s have passed, then `AT+CENG=0`, and the batch carries them in its `"cell"`. One wait per attach, however many batches follow. Does not turn `self-test` on. It adds up to 30 s of radio time to every wake that uploads, inside the [300 s wake ceiling](#two-layer-hardware-watchdog). |
| `bench-deep-sleep` | Each boot: one battery read, `boot_count += 1`, clock `+= 5 s`, then `enter_deep_sleep(5)` with every wake source. Soaks RTC-memory persistence, the reconciliation and the wake pins. |
| `bench-panic-test` | A press-and-release of the user button panics, so the handler, the RTC record and the breaker can be watched. With `bench-deep-sleep`, a button wake panics once the button is released (GPIO0 is a strapping pin, so the chip never resets while it is held). Three presses within two minutes trip the breaker. Only this feature allows `clippy::panic`, on that one function (`src/bench.rs`). |
| `bench-wdt-test` (M6) | In bench mode, a press-and-release of the user button hangs the main task in a spin loop that feeds nothing (log: `bench-wdt-test: inducing hang to test hardware watchdog`). The phase watchdog resets the chip within 45 s. The next boot reports a `CoreMwdt0` reset and counts it as `WDT_RESET`, with the `RtcState` intact. The hang starts only after the release (strapping pin); a button held for 10 s cancels it. |
| `bench-ota-rollback-test` (M6) | **Any build, provisioned or not.** The OTA boot gate always fails: the running image is marked `Invalid` and the chip resets into the other slot, if `otadata` holds a bootable entry for it (see [OTA](#dual-slot-ota-with-automatic-rollback)). Never ship it: it rejects every image it runs on. |
| `bench-modem-test` | **Any build, provisioned or not** (PMU required). Once per boot, after the OTA gate, a live hardware diagnostic (`src/modem_diag.rs`). **PMU:** the eight registers `init_t_sim7080g_s3` configures (`0x30`, `0x50`, `0x80`, `0x84`, `0x90`, `0x94`, `0x96`, `0x97`) are read back (plain reads, `Axp2101::read_bringup_registers`), logged raw and decoded, and checked against `BringupReadback::baseline_checks`: DC1 on, BLDO1 on at 1800 mV, DC3 off and preset to 3000 mV, BLDO2 off and preset to 3300 mV, ALDO3 off, TS ADC off with the TS pin in external-input mode, VBAT ADC on. This runs after bring-up and again after the modem is powered off. **Cellular and SIM:** the SIM7080G is powered with the driver's own timing (`sim7080g::timing`), and the time until `AT` answers is logged. Then come model and firmware (`AT+CGMM`, `AT+CGMR`), `AT+CFUN?`, `AT+CPIN?` (up to 5 attempts), LTE-M + NB-IoT (`AT+CNMP=38`, `AT+CMNB=3`), `AT+CEREG=2` and the bands (`AT+CBANDCFG?`). Registration is polled every 3 s for up to 60 s (`AT+CEREG?`, `AT+CSQ`, `AT+CPSI?`), followed by the operator and network APN (`AT+COPS?`, `AT+CGNAPN`). Once registered, a PDP round trip uses the provisioned APN, or the network's without provisioning (`AT+CNCFG`, `AT+CNACT=0,1`, `+APP PDP: 0,ACTIVE`, `AT+CNACT?`, `AT+CNACT=0,0`). **GNSS, RF-exclusive:** every PDP context is closed and cellular RF is switched off (`AT+CFUN=0`). GNSS starts only after `AT+CFUN?` confirms it. First a read-only engine status is logged: the modem's clock (`AT+CCLK?`) and network time sync (`AT+CLTS?`), `AT+CGNSMOD=?`, `AT+CGNSMOD?`, `AT+CGNSXTRA?` and the XTRA file's status (`AT+CGNSXTRA`). Then come the driver's constellation preference as `start_gnss` applies it (`AT+CGNSMOD=1,1,0,0,0` only if the modem tracks fewer constellations) and the resulting `AT+CGNSMOD?`. Then `BLDO2` on and `AT+CGNSPWR=1`. If `AT+CGNSXTRA` answered the stalled `+CGNSXTRA: -2`, `AT+CGNSCOLD` follows at once, the same automatic recovery `start_gnss` makes (logged as such; the TTFF counts from `AT+CGNSPWR=1`, the cold start included). `AT+CGNSINF` is polled every 2 s for up to 120 s, plus five confirming samples after a first fix, then `AT+CGNSPWR=0`, `BLDO2` off, and the XTRA status again, which shows whether the cold start cleared the stall. Each line is logged with a summary from `parse_cgnsinf` (run and fix flags, satellites in view and used, HDOP, HPA) and C/N0 max where the line has it (only the 21-field layout does), and the run reports the TTFF, the most satellites in view, and the best HPA. **XTRA is otherwise only read:** no download or load (`AT+HTTPTOFS`, `AT+CGNSCPY`), no `AT+CGNSXTRA=1`, no `AT+CLTS=1`, and `AT+CGNSCOLD` only as the recovery from `-2` ([why](../docs/hardware-modem-quirks.md#xtra-breaks-the-gnss-engine)). **Power-off:** `AT+CPOWD=1`, then the rails off. Every AT command is logged with its elapsed time. The commands go through the driver's own `AtEngine`, whose line tap (`AtEngine::set_tap`) logs what the modem answers, so the diagnostic reads the modem exactly as the collar does. It never logs the token, IMEI, ICCID or IMSI. Then bench mode, never a wake or a deep sleep. Both watchdog layers are fed throughout. Hardware runs, indoors and then outdoors with a first GNSS fix (TTFF 28.0 s): [docs/hardware-modem-diagnostic.md](../docs/hardware-modem-diagnostic.md). |
| `bench-ceng-survey` | `bench-modem-test` (which it turns on) plus Experiment A of [research/hybrid-positioning.md](../research/hybrid-positioning.md#experiment-a-atceng11-neighbor-cells-on-movistar-ar): right after registration, before the PDP test, `AT+CENG=1,1`, then `AT+CENG?` 30 times, 2 s apart, then `AT+CENG=0`. Each read logs its raw `+CENG` lines, `cell_num` and the neighbors parsed; the first three and the last also log `AT+CPSI?` and `AT+CEREG?`. It ends with `bench-ceng-survey: polls=30 min_neighbors=.. median_neighbors=.. max_neighbors=.. min_cell_num=.. max_cell_num=.. answered=..`, over the answered reads only. **The log names the serving cell, a coarse position:** redact it before you publish it. Never ship it. |
| `bench-wifi-scan` | **Any build, provisioned or not.** Phase 1 of Experiment B in [research/hybrid-positioning.md](../research/hybrid-positioning.md#experiment-b-passive-wi-fi-scan-on-the-esp32-s3): passive Wi-Fi scans (`src/wifi_bench.rs`), once per boot, before the modem is powered. Then the radio is off and the board stays in bench mode, never a wake or a deep sleep. See [Wi-Fi scan bench](#wi-fi-scan-bench-bench-wifi-scan). Never ship it. |
| `bench-wifi-raw-bssid` | `bench-wifi-scan` (which it turns on) plus one line per access point that passed the privacy filter, with its BSSID, channel and RSSI, for the provider lookups of Phase 3. Never an SSID. **Its log is private:** it locates whoever took it, so never commit or publish it. Never ship it. |
| `bench-at-trace` | **Any build, provisioned or not.** The wake runs as in production, and every line on the modem UART is logged as `AT> [<ms since boot> ms] ...` (sent) or `AT< [<ms since boot> ms] ...` (received): `TracedUart` in `src/modem_hw.rs`, over `sim7080g::trace`. The boot banner says so. From `Authorization`, `Bearer ` or `ptk_` to the end of the line, the text is replaced by `<redacted>`, in both directions. **Nothing else is hidden:** the log has positions, the serving cell's identity (`+CENG`, `+CPSI`), the device id, the APN and the backend host, so check it before you publish it. Lines over 256 bytes (JSON bodies) are split. UART receive errors are logged with their cause. **Keep a serial monitor attached over USB.** Logging blocks, and the UART FIFO holds only 11 ms of modem output; without a USB host the log goes to UART0 at 115200 baud, slow enough to overflow the FIFO and fail a command that works in production. Never ship it. First capture: [docs/hardware-modem-upload-log.md](../docs/hardware-modem-upload-log.md). |

```sh
# inside the toolchain container (see below), from the board directory
cargo build --release --locked --features self-test
cargo build --release --locked --features ceng-neighbor-wait
cargo build --release --locked --features bench-deep-sleep
cargo build --release --locked --features bench-deep-sleep,bench-panic-test
cargo build --release --locked --features bench-wdt-test
cargo build --release --locked --features bench-ota-rollback-test
cargo build --release --locked --features bench-modem-test
cargo build --release --locked --features bench-ceng-survey
cargo build --release --locked --features bench-at-trace
cargo build --release --locked --features bench-wifi-scan
cargo build --release --locked --features bench-wifi-scan,bench-modem-test
cargo build --release --locked --features bench-wifi-raw-bssid,bench-modem-test
```

From the host, `./firmware/scripts/build-esp32s3.sh --features <list>` builds the
same images (see [below](#esp32-s3-release-build-docker)).

The USB-Serial-JTAG console disconnects during deep sleep. A monitor that
reconnects shows each wake's log.

### Wi-Fi scan bench (`bench-wifi-scan`)

Each round scans the five settings in order: channels 1/6/11 (three scans in a
row, merged) at 100, 200, 300 and 360 ms per channel, then channels 1-13 at
300 ms. A boot runs 60 rounds, about 7 minutes of dwell, which are Phase 2's
60 scans per setting for one site; reset the board to start the next site.
With `bench-modem-test` it runs one round, and the modem diagnostic follows
with the Wi-Fi radio off.

Every scan starts the radio and shuts it down again, and logs one line:

```text
bench-wifi-scan: round=1/60 setting=1/6/11@300ms ap_before=.. ap_after=.. rssi_min=.. rssi_max=.. ap_ch12_13=.. home=yes|no|n/a start=cold|warm boot_to_result_ms=.. radio_start_ms=.. scan_ms=.. heap_used=.. heap_free=.. heap_peak=..
```

- `ap_before` and `ap_after` count access points before and after the privacy
  filter, each once per scan. The RSSI range is after it, `ap_ch12_13` before.
- `start=cold` is the first radio start of the boot, with the full RF
  calibration. Later ones reuse it, so only the cold figures apply to a collar
  that wakes from deep sleep. `boot_to_result_ms` includes the self-tests and,
  after the first scan, every scan before it.
- The first scan also logs whether the driver accepted the country `AR` and
  tunes to channels 12 and 13. If it refuses `AR`, the scans carry on with
  `CN`, which has the same channels, and the log says so. A 1-13 sweep that
  takes about 3.3 s instead of 3.9 s skipped two channels.
- One summary per setting ends the series: scans, failures, scans with two or
  more access points after the filter, and scans that saw home.

**Privacy.** The filter (`collar_app::wifi_scan`) drops locally administered
addresses and SSIDs ending in `_nomap`. It also drops SSIDs that are not valid
UTF-8, because `esp-radio` cuts them short and could hide the suffix. Hidden
networks are not requested. The log never has a BSSID or an SSID unless the
image was built with `bench-wifi-raw-bssid`.

**Heap.** `esp-radio` needs one, so these two features have the firmware's only
heap: 100 KiB, created in `src/wifi_bench.rs` and used by the radio alone. The
portable crates stay allocation-free.

Two variables of the build environment, both optional. A malformed value fails
the build:

| Variable | Meaning |
| --- | --- |
| `BENCH_HOME_BSSIDS` | 1 to 8 home access points, `aa:bb:cc:dd:ee:ff,...`. Without it `home=n/a`. Matched before the filter. It locates a home and ends up inside the image: keep both private. |
| `BENCH_WIFI_ROUNDS` | Rounds per boot, 1 to 65535, instead of 60 (or 1 with `bench-modem-test`) |

`build-esp32s3.sh` forwards no variables. Pass them with `docker run -e`, as
for a [provisioned image](#build-time-fallback), and give `container-build.sh`
the features as its third argument.

## Watchdogs, brown-out and OTA (M6)

M6 adds what a collar needs to survive unattended in the field: hardware
watchdogs, brown-out accounting, firmware updates that cannot brick it, and
stack headroom reporting. Everything here is `unsafe`-free. The portable
parts (`storage::ota`, `collar_app::ota`, the `GET` download in `sim7080g`)
are tested on the host, and the board parts (`src/watchdog.rs`,
`src/stack.rs`, `src/ota.rs`) build warning-free for Xtensa. On hardware, the
phase watchdog has reset a hung chip and the stack monitor has reported
([bench tests](../docs/hardware-bench-tests.md)). The wake ceiling, a
brown-out, an update and a rollback have not been seen there yet.

Where each part runs during a boot is in
[One boot, one wake](#one-boot-one-wake).

### Two-layer hardware watchdog

`esp_hal::init` disables every watchdog the ROM and the bootloader left
running. `src/watchdog.rs` enables two of them again, right after the
scheduler starts:

| Layer | Timer | Timeout | On expiry | Fed |
| --- | --- | --- | --- | --- |
| Phase watchdog | TIMG0 MWDT | 45 s | Stage 0 `ResetSystem`: a core reset (`CoreMwdt0`); RTC slow memory kept | At every progress boundary |
| Wake ceiling | RTC WDT (RWDT) | 300 s | Stage 0 `ResetCore` (`CoreRtcWdt`): main system reset; PMU, RTC peripherals and RTC slow memory kept | Never during a wake cycle; only between two warm Live cycles |

- **Phase watchdog.** It catches a stalled executor: a blocking loop, a ROM
  call that never returns, a driver deadlock. `Watchdogs::feed` runs:
  - between boot phases and between self-tests;
  - after every flash operation (`PartitionFlash`);
  - in every modem delay, and every 5 s while a modem command waits on its
    deadline (an HTTP request may legitimately wait 60 s);
  - per downloaded OTA block;
  - on every poll of bench mode and of the maintenance window.
- **Wake ceiling.** It bounds every provisioned wake cycle. Feeding it takes
  `&mut Rwdt`, which only bench mode and the USB maintenance window
  (`AttendedWatchdogs`) and the warm Live chain are lent. The chain feeds it
  only between two cycles (`Watchdogs::feed_between_live_cycles`), with the
  modem parked: on each 1 s tick of the wait and right before the next cycle.
  So each cycle gets one 300 s budget, and `MAX_LIVE_WARM_CYCLES` bounds the
  chain. A cycle that keeps "making progress" forever (a retry loop, a modem
  that answers but never attaches) still ends in a reset instead of draining
  the battery. `ResetCore` is set
  after `Rwdt::enable`, because `enable` rewrites the configuration with
  stage 0 = `ResetSystem`, which would also reset the RTC domain and lose
  RTC memory.
- **Sleep and intentional resets.** Both watchdogs are disabled immediately
  before `LowPower::sleep_deep` (`Watchdogs::disable_for_sleep`). The RWDT
  lives in the RTC domain, which stays powered in deep sleep, so it must not
  reset the chip during or right out of a long sleep. Both are also
  disabled before every intentional `software_reset` (console `reboot`,
  OTA rollback). Every boot arms them again.
- **After the reset.** `sleep::reset_cause` maps every MWDT, RWDT and
  super-watchdog reason to `ResetCause::Watchdog`. An unannounced one is
  counted as `panic_code::WDT_RESET` in the restored `RtcState` and feeds
  the boot-loop breaker like a panic.

**Budget caveat.** The 300 s ceiling is shorter than the worst case of one
cycle's timeouts added up:

| Phase | Timeout |
| --- | --- |
| GNSS fix | `gnss_timeout_cold_s`: 90 s by default, up to 300 s by downlinked config |
| LTE attach | 180 s |
| PDP context | 30 s |
| `AT+SHCONN` | 60 s |
| Neighbor cells | 30 s, only with `ceng-neighbor-wait` |
| HTTP request | 60 s |

A wake that hits several of these limits in a row is cut by the RWDT and
counted as `WDT_RESET`. The 72 h soak has to show how often that happens in
real coverage before the ceiling is tuned (or derived from the
configuration).

### Brown-out handling

A weak battery sags under a modem transmit burst, and the ESP32-S3
brown-out detector resets the chip. esp-hal 1.2.3 has no brown-out API, so
the detector keeps its default threshold. The firmware handles the
consequences:

- **Accounting.** `SysBrownOut` maps to `ResetCause::Brownout`. An
  unannounced one is counted as `panic_code::BROWNOUT_RESET` and feeds the
  boot-loop breaker, like a watchdog reset. If the RTC domain kept its
  contents, the `RtcState` is restored. A supply that collapses completely
  reads as a power-on (`ChipPowerOn`, which also covers a chip-level
  brown-out) and starts from the defaults.
- **Persistence.** Every flash structure is power-loss safe and tested with
  a power cut at every write and erase: the telemetry queue
  (`power_loss.rs`), the `config` records (`config_power_loss.rs`) and
  `otadata` (`ota_power_loss.rs`). `host-sim`'s `tests/ota.rs` adds a
  brown-out torn into a queue write. It also checks that the `RtcState`
  (recording `WDT_RESET` / `BROWNOUT_RESET`), the queue and the
  `ConfigStore` survive watchdog and brown-out resets intact.

The physical brown-out demo is pending hardware: a bench supply swept below
the threshold under modem load. It will show which reset reason a real sag
produces and whether RTC memory survives it.

### Dual-slot OTA with automatic rollback

`partitions.csv` has had the ESP-IDF OTA layout since M0. M6 uses it:

| Partition | Offset | Size | Role |
| --- | --- | --- | --- |
| `otadata` | `0x009000` | 8 KiB | Which slot the bootloader boots |
| `app0` (`ota_0`) | `0x010000` | 3 MiB | What `espflash flash` writes |
| `app1` (`ota_1`) | `0x310000` | 3 MiB | The other slot |

**`otadata`.** It holds two copies, one per 4 KiB sector, each a 32 B
`esp_ota_select_entry_t`:

- `ota_seq`: a `u32` sequence number;
- `seq_label`: 20 B, unused;
- `ota_state`: `New` 0, `PendingVerify` 1, `Valid` 2, `Invalid` 3,
  `Aborted` 4, `Undefined` `0xFFFF_FFFF`;
- `crc`: a CRC-32 of the four `ota_seq` bytes only.

The CRC uses ESP-IDF's parameters: reflected `0xEDB8_8320`, **initial value
0**, final XOR `0xFFFF_FFFF`. That is not the IEEE CRC-32. It is checked
against esp-bootloader-esp-idf 0.6.0's own byte vectors.

The bootloader picks the copy with the highest valid `ota_seq` that is not
`Invalid` or `Aborted` (the second copy wins a tie) and boots slot
`(ota_seq - 1) % 2`. With both copies erased (a fresh flash) it boots `app0`.
The board never calls the panicking `PartitionEntry::partition_type`
(`config` and `telemetry` are `data/undefined`) or
`esp_bootloader_esp_idf::ota_updater`. It drives the portable
`storage::ota` engine over its own partition windows instead.

**Installing an update** (`collar_app::ota::apply_ota_from_modem`, into an
`OtaSink`; `OtaInstaller` is the sink over a real slot):

1. `OtaInstaller::new` (`OtaWriter::new`) refuses to target the running slot
   or an unusable one, before any flash access.
2. **Refused while the running image is unconfirmed** (`New` or
   `PendingVerify`; `OtaDataStore::check_update_allowed`), before any
   download. The other slot then still holds the image a rollback boots.
   ESP-IDF's `esp_ota_begin` refuses the same case.
3. `ModemSession::http_get_stream` streams the body in 512 B `AT+SHREAD`
   blocks straight into the writer. A body larger than the slot is refused
   from its announced length before any of it is read. Every block feeds
   the phase watchdog.
4. The writer checks the first byte for the ESP image magic `0xE9`. It
   erases each 4 KiB sector right before programming its first 256 B page,
   and hashes the stream with SHA-256.
5. `finish_and_verify` pads the last page with `0xFF` (not hashed) and
   compares the stream's SHA-256 with the expected digest. It then reads
   the whole image back from flash in 256 B pieces and compares again.
6. Only then, `select_next_slot` writes the next `ota_seq` (strictly above
   every valid one, with the target slot's parity) in state `New`. It writes
   it into the `otadata` copy that is **not** active.

Any failure leaves `otadata` and the running slot untouched. Those failures
are a refused update, a non-`200` answer, a short body, a bad magic, an
oversized image, a SHA-256 mismatch on the stream or the read-back, a flash
error, or a dropped PDP context.

**Boot verification gate** (`ota::OtaBootGate`). With a bootloader built
with `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`:

| Event | New image's `otadata` entry | Next boot runs |
| --- | --- | --- |
| Update activated | `New` | the new slot |
| Bootloader boots it | `PendingVerify` | a full boot, the self-tests being its health gates |
| Gate passes: every self-test of the build passed, the PMU came up, the stores mounted | `Valid` (`OTA: image on appX verified and marked Valid`) | the new slot, from now on |
| Gate fails | `Invalid`, then `software_reset` | the previous slot |
| Panic or hang before the gate (panic handler or watchdog reset) | turned into `Aborted` by the bootloader | the previous slot |

A rollback (`mark_current_invalid_and_rollback`) is refused unless it is
certain to boot the other slot. That is the case when the other copy holds a
bootable entry for that slot, or, while running `app1`, when there is no
bootable entry at all, so the bootloader falls back to `app0`. A confirmed
image is never rolled back by a later failing gate.

**Power loss.** Every `otadata` change erases and rewrites a single copy.
A cut leaves that copy intact, erased or torn (CRC mismatch), and the
bootloader then uses the other copy, or `app0`. `ota_power_loss.rs` cuts
power at every write and erase of:

- `select_next_slot`, `mark_current_valid` and
  `mark_current_invalid_and_rollback`;
- the bootloader's own `New` → `PendingVerify` and `PendingVerify` →
  `Aborted` writes.

It runs all three tear modes with 1- and 4-byte reads, 84 replays in all. It
also cuts power during the image write itself. After every cut the
simulated bootloader (`OtaDataStore::simulate_bootloader_boot`, a model of
ESP-IDF v5's selection, writes included) boots a slot that holds a
complete, verified image.

**Status.** The banner and the console `status` show the firmware line, for
example:

```text
v0.1.0 on app1; otadata: seq 2 -> app1, Valid in copy 1; fallback seq 1 -> app0, Valid
```

**Not wired yet.** The backend has no firmware endpoint, and the protocol
has no way to deliver the expected SHA-256. No production wake calls
`apply_ota_from_modem` yet. It runs in the `HTTPS GET into OTA slot`
self-test (over the simulated modem and RAM flash) and end to end in
`host-sim` (`tests/ota.rs`). The boot gate runs on every boot.

**Bootloader caveat (hardware).** The `New` → `PendingVerify` → `Aborted`
transitions are done by the second-stage bootloader, and only if it was
built with `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`. That option is off in
ESP-IDF's defaults. Whether the bootloader espflash bundles enables it must
be confirmed on the bench. Without it:

- the gate still confirms a `New` image, or rejects it with `Invalid`, and
  the bootloader skips `Invalid` entries;
- an image that panics or hangs **before** its gate is booted again
  instead of being aborted.

A bootloader built with rollback enabled (and, for production, flash
encryption, below) is flashed with `espflash flash --bootloader <file>`.

#### What the boot gate proves, and what changed

> **OTA rollback semantics changed. Revalidate on hardware before the first
> fleet update:** an update that is confirmed, one that fails the gate and is
> rolled back, and one that hangs before it, all three with the default
> image.

Before the `self-test` feature existed, every image carried the simulators of
its own drivers, and an update was confirmed only after the whole stack had
run over them. The fleet image no longer contains them (the feature is off by
default). Its gate asks for:

| Check | Fleet image | `self-test` build |
| --- | --- | --- |
| Pure self-tests: record header, RTC state, fix and config codecs, `+CGNSINF` → JSON, config downlink, clock reconciliation, panic codes, boot-loop breaker | yes | yes |
| The real AXP2101 answers and takes its configuration | yes | yes |
| The `config` and `telemetry` stores mount | yes | yes |
| Drivers, console, CA sync, OTA lifecycle and HTTPS `GET` over their simulators | no | yes |
| A wake-cycle dry run on RAM flash | no | yes |

An image can therefore be confirmed with a defect that only a simulated run
would have shown. Those tests exercise portable code that does not depend on
the board, and the host runs each of them on every CI run
(`collar-app/tests/self_test.rs`), so what the fleet gate gives up is running
them on the Xtensa build. **Qualify every release with a `self-test` build on
a bench board** before shipping the default image of the same commit. Neither
build's gate powers the modem: an image that cannot reach the network still
confirms itself, before and after this change.

### Streaming HTTPS `GET`

`Modem::http_get_with` (state `CellularActive`) uses the same TLS 1.2, SNI,
bearer token, URL and path validation, and unconditional `AT+SHDISC`, as the
`POST`. It omits the `Content-Type` header and body, and sends
`AT+SHREQ="<path>",1` (`HttpMethod::Get`). A `content_length` above the
caller's `max_bytes` is refused (`ModemError::BodyTooLarge`) before any
`AT+SHREAD`. The body is read to its end in 512 B blocks, without the 16 KiB
scan cap of `POST` answers. Each block goes to a `DownloadSink`, which may
`.await` (program flash, feed a watchdog) between two `AT+SHREAD` commands,
while the modem sends nothing. Every `BodySink` is also a `DownloadSink`.

`ModemSession::http_get_stream` keeps the compile-time RF exclusivity: any
state goes to `Idle`, then `CellularActive`, the download runs, and the modem
detaches back to `Idle` whether it worked or not. A failed detach recovers
(or parks the modem off), and a PDP context dropped mid-download is
reported as `ModemError::PdpDeactivated` and re-established by the next
call.

### Stack high-water mark

`src/stack.rs` records the address of a local at the very start of `main`
(`StackMonitor::init`). It then samples the current depth at every phase
watchdog feed: between boot phases, after every flash operation, in every
modem delay and deadline, and per OTA block. The deepest sample is logged
before every sleep as `stack high-water observed: N B`, so the 72 h soak
reports real headroom. It is plain address arithmetic on references
(`core::ptr::addr`): no `unsafe`, no stack painting, no linker symbols.

The measurement covers the synchronous call chain of the main task's polls
(driver code, ROM flash calls, formatting). The locals of `async fn`s live
in the task's future, in static memory. It is a lower bound: an interrupt
handler, or a frame between two samples, can go deeper.

### Flash encryption (production)

> **Warning: enabling flash encryption burns eFuses, and eFuses are
> one-time programmable.** A burned bit can never be cleared. A wrong key,
> mode or bootloader can leave a module that no longer boots, or that can
> never be reflashed over USB again. Nothing in this repository can undo
> it. Practise the whole flow on spare modules first, in development mode,
> and never on a collar you cannot afford to lose.

**Status.** M6 does not enable flash encryption: every build here is
plaintext, and no script burns an eFuse. The firmware is not ready for it
yet:

- The board reads and writes flash in plaintext (`esp-storage`'s
  `read`/`write`).
- With encryption enabled, `flash::locate` refuses `app0` and `app1`
  (always encrypted then), so OTA is disabled.
- `config` and `telemetry` are not flagged `encrypted` in `partitions.csv`,
  so they would stay plaintext, **including the bearer token** in `config`.
- `otadata` is encrypted by the bootloader, so the plaintext `OtaDataStore`
  could not use it.

Before production, the OTA writer, `otadata` and the `config` store need
`esp-storage` 0.10's `read_encrypted` / `write_encrypted`, with `config`
flagged `encrypted`, all tested on a development-mode module.

**How it works on the ESP32-S3.** Flash contents are encrypted with
XTS-AES (128 or 256 bit) under a key stored in an eFuse key block. The
cache decrypts transparently when code and data are read. Encryption is on
while the 3-bit `SPI_BOOT_CRYPT_CNT` eFuse has an odd number of bits set.
On its first boot, a bootloader built with `CONFIG_SECURE_FLASH_ENC_ENABLED`:

1. generates the key on the chip (it never leaves it), or uses one burned
   beforehand;
2. encrypts the bootloader, the partition table, `otadata`, every app
   partition and every partition flagged `encrypted`, in place;
3. burns `SPI_BOOT_CRYPT_CNT` and the key block's read and write
   protection.

A plaintext app image flashed afterwards will not boot.

**Development versus release mode.**

| | Development mode | Release mode |
| --- | --- | --- |
| `SPI_BOOT_CRYPT_CNT` | One bit set; it can be turned off and on again, but the three bits allow very few such cycles | All bits set and write-protected: permanent |
| Reflashing over USB | Possible, with images encrypted by the host tools on the way in | Not in practice: serial-loader encryption and cache access are disabled by eFuse. Updates only through OTA, written encrypted by the app |
| Use | Bench bring-up of the encrypted-write path | Shipped collars, together with Secure Boot v2, JTAG disabled and a bootloader built with rollback enabled |

**Production checklist.**

1. The firmware writes encrypted (see Status above), and the rollback
   bootloader works.
2. Build an ESP-IDF v5 bootloader for the ESP32-S3 with flash encryption
   (release mode), `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE` and Secure Boot
   v2, and flash it with `espflash flash --bootloader <file>`.
3. Flag `config` (and `telemetry` if location history is sensitive)
   `encrypted` in `partitions.csv`.
4. Run the full flow on development-mode modules first: provisioning, a
   wake, an OTA update, a forced rollback (`bench-ota-rollback-test`).
5. Read the eFuse summary with esptool's `espefuse.py summary` (espflash
   4.4 has no eFuse command) **before** and after the first release-mode
   boot of every unit, and keep it with the unit's records.
6. Decide on the key: generated on the chip (never readable, never
   recoverable) or generated on the host per device (it can pre-encrypt
   images, but must then be guarded like a signing key).

## SIM7080G driver

`sim7080g` is generic over the UART (`T: embedded_io_async::Read + Write`)
and over `C: ModemControl`, which supplies PWRKEY, the DC3 (modem) and BLDO2
(GNSS antenna) rails, delays and timeouts. It is `no_std`, allocation-free,
`unsafe`-free and panic-free. All buffers are fixed: a 512 B line buffer, a
128 B receive chunk and a 320 B command buffer, which is wiped on drop
because it can hold the bearer token.

**AT/URC engine.** Commands are written whole and read back line by line
until a final result: `OK`, `ERROR`, `+CME ERROR: <n>` or `+CMS ERROR: <n>`,
each a typed `ModemError`. Unsolicited result codes can arrive between any
two lines. They are recognised (`RDY`, `NORMAL POWER DOWN`, under/over-voltage,
`+CPIN`, `SMS Ready`, `+CFUN`, `+APP PDP`, `+CEREG`, `+SHREQ`) and never
mistaken for a response. `UrcState` keeps the ones the driver acts on: power
down, the PDP context and the HTTP response. Non-printable bytes are
dropped. An overlong line is discarded and reported, and the engine resyncs
on the next command, so a timeout never leaves a late `OK` to be read as the
answer to the next command. The `>` and `DOWNLOAD` data prompts are detected
on partial lines.

**Power and recovery.**

| Operation | Sequence |
| --- | --- |
| `power_on` | DC3 on, 100 ms settle. If the modem already answers `AT`, skip the PWRKEY pulse. Otherwise PWRKEY high for 1 s and sync on `AT` (up to 20 tries). Then `ATE0`, `AT+CMEE=1` and `AT+CNETLIGHT=0`. On failure, cut all rails. |
| `power_off` | `AT+CPOWD=1`, wait up to 5 s for `NORMAL POWER DOWN`, settle 1.5 s, then antenna off, PWRKEY low, DC3 off. Rails are cut even if the modem never answers (`ShutdownReport`). |
| `force_power_off` | From any state: cut the rails. |
| `recover_to_idle` | From any state, escalating: `SoftAt` (3 `AT` probes, reconfigure, and normalise RF with `AT+CGNSPWR=0`, or `AT+SHDISC` plus `AT+CNACT=0,0`, then antenna off), then `PwrKeyToggle` (PWRKEY pulse, resync), then `HardPowerCycle` (DC3 off for 2 s, cold boot). `RecoveryReport::is_hard_reset()` feeds `RtcState::modem_hard_resets`. |

Every fallible transition returns `TransitionError { modem, error }`, so the
UART and control lines are never lost and the modem is in a defined state.
A failed `power_on` leaves it `PoweredOff` with all rails cut. A failed
`start_gnss` leaves it `Idle` with the antenna off; if its `AT+CFUN=0`
failed, the antenna was never switched on. A failed `attach_cellular`
leaves it `Idle` after a best-effort `AT+CNACT=0,0`. A failed `stop_gnss` or
`detach_cellular` returns the source state, so the caller can retry or call
`recover_to_idle`.

The bench evidence behind the steps below that look odd is in
[docs/hardware-modem-quirks.md](../docs/hardware-modem-quirks.md).

**Cellular RF (`AT+CFUN`).** LTE and GNSS share one RF front end, and the
SIM7080G boots with cellular RF on (`+CFUN: 1`), scanning for LTE at once.
The typestate keeps the driver from using both at the same time, but only
`AT+CFUN=0` actually takes the radio away from LTE; with it left on, GNSS
[got no usable fix](../docs/hardware-modem-quirks.md#lte-starves-gnss-until-atcfun0).
So `start_gnss` sends `AT+CFUN=0` and `attach_cellular` sends `AT+CFUN=1`,
each with a deadline of at least 10 s (the manual's maximum). Both are
idempotent, and `Idle` can be either: cellular RF stays off from
`stop_gnss` until the next `attach_cellular`. `AT+CFUN=0` powers the SIM
down, and the real modem prints `+CPIN: NOT READY` before its `OK`; the
AT engine drops that line.

**GNSS.** `start_gnss` first sends `AT+CFUN=0`. A failed `AT+CFUN=0` ends it
at once: no engine set-up, and the antenna is never switched on. The first
start after each modem power-on then makes two best-effort requests:

1. `configure_constellations` reads `AT+CGNSMOD?` and writes GPS + GLONASS
   (`AT+CGNSMOD=1,1,0,0,0`), the most `1951B17SIM7080` accepts, only if the
   modem tracks fewer constellations. The setting lives in NVRAM, so a modem
   already on it costs one read and no write.
2. `query_xtra_stalled` reads `AT+CGNSXTRA`. Only the lone `+CGNSXTRA: -2`
   (`is_cgnsxtra_stalled`), the state this firmware reaches after loading an
   XTRA file, makes `start_gnss` send `AT+CGNSCOLD` right after
   `AT+CGNSPWR=1` succeeds. `ERROR` (no file) and any validity line (valid,
   expired, or of unknown age, including `+CGNSXTRA: -2,<hours>,...`) send
   none.

Neither request fails `start_gnss`, whatever the modem answers, unless the
link is dead (`Transport`, `PoweredDown`); then it fails before the antenna
is powered. No answer to `AT+CGNSCOLD` fails it: the engine is already on.
Then the antenna goes on and `AT+CGNSPWR=1` is sent.

The set-up runs once per power-on (`gnss_prepared`), because `-2`
[never clears](../docs/hardware-modem-quirks.md#cgnsxtra--2-never-clears):
checked on every start, it would turn every warm Live cycle into a cold
start. While the modem stays powered, later starts send only `AT+CFUN=0` and
`AT+CGNSPWR=1`. A power-off, or a recovery that reboots the modem, clears the
flag. `bench-modem-test` makes the same recovery and reads `AT+CGNSXTRA`
again after GNSS.

XTRA (A-GNSS) is never downloaded, loaded or enabled: on this firmware it
[breaks the GNSS engine](../docs/hardware-modem-quirks.md#xtra-breaks-the-gnss-engine).

`acquire_fix` polls `AT+CGNSINF` once a second and needs two consecutive
fixes that each pass `GnssCriteria::DEFAULT`: HDOP ≤ 3.5, accuracy ≤ 50 m and
at least 4 satellites used. Unless one of them is already 12 m or better
(`target_accuracy_m`), it polls up to 5 more times (`settle_polls`, within
the same timeout) and returns the most accurate qualifying fix, because
[the first fix is a poor one](../docs/hardware-modem-quirks.md#the-first-fix-is-a-poor-one).

`parse_cgnsinf` handles:

- **Two layouts, picked by field count.** A real SIM7080G (firmware
  `1951B17SIM7080`) sends the compact 18-field line of the SIM7080 manual's
  response syntax: satellites in view in field 14, field 15 reserved
  (empty), HPA in field 16 and VPA in field 17. The full 21-field layout
  (SIM808/SIM7000, and the parameter table of the same SIM7080 manual) has
  satellites used in field 15, C/N0 max in field 18 and HPA in field 19.
  With 18 fields, HPA is field 16; with 20 or more, field 19; with 16, 17
  or 19 there is no HPA, so a satellite count is never read as an
  accuracy. Fewer than 16 fields is an error. See
  [the quirk](../docs/hardware-modem-quirks.md#cgnsinf-18-fields-not-21).
- **Coordinates:** converted to exact microdegrees with no float rounding,
  then range-checked.
- **Time:** UTC is converted from the civil date and time to Unix time.
  Dates before 2026-01-01 are rejected, which catches GPS week-rollover
  dates.
- **Speed:** km/h is converted to m/s.
- **Accuracy:** the reported HPA if present, otherwise HDOP × 5 m. HPA
  takes precedence because HDOP alone can hide a poor first fix. HPA is
  parsed up to 9 integer digits; the engine reports about 1,004 km before a
  fix.
- **Satellites:** the 18-field layout reports no satellites used, so the
  gate then counts satellites in view instead (a receiver cannot use more
  satellites than it sees). The gate is skipped only when neither is
  reported.

**LTE-M/NB-IoT attach.**

1. `AT+CFUN=1`: cellular RF on. A failure ends the attach here.
2. `AT+CPIN?` until `READY` (10 tries, 1 s apart). After `AT+CFUN=0` the
   SIM has to re-initialise: `+CPIN: NOT READY`, `ERROR` and any
   `+CME ERROR` (`10` SIM not inserted, `14` SIM busy) are retried. A
   ready SIM answers the first try.
3. `AT+CNMP=38` (LTE only).
4. `AT+CMNB=<1|2|3>` (Cat-M, NB-IoT, or both).
5. Poll `AT+CEREG?` every 2 s for up to 180 s. A denied registration fails
   at once.
6. `AT+CNACT?`: a PDP context that is already active is reused. Otherwise
   `AT+CNCFG=0,1,"<apn>"`, then `AT+CNACT=0,1`, then wait for
   `+APP PDP: 0,ACTIVE` (or query it) for up to 30 s.
7. `AT+CSQ`, converted to dBm, once the PDP context is up. A
   `+CSQ: 99,99` (not known) is asked once more 250 ms later; a failed or
   unknown reading leaves `AttachInfo::rssi_dbm` at `None` and never fails
   the attach. The uplink stamps this reading on every fix of a batch that
   has no `signal_rssi` of its own, before it encodes the body. If it is
   still `None`, which is
   [normal after a fast attach](../docs/hardware-modem-quirks.md#atcsq-is-unknown-after-a-fast-attach),
   the uplink asks `AT+CSQ` once more after `AT+SHCONN`, when the radio has
   carried a TLS handshake, and encodes the body after that. An attach that
   knows its signal costs no extra command.

The APN is validated before any I/O.

**Serving cell.** `ModemSession` calls `read_cell_info` right after each
attach (`src/cell.rs`). It is best effort and never fails an upload:

1. `AT+CENG=1,1`, `AT+CENG?`, `AT+CENG=0`: the serving cell and up to 6
   neighbors, in about 40 ms on the bench.
2. If that names no cell, `AT+CPSI?`: the serving cell only. Right after the
   PDP context comes up its measurements are placeholders (`PCI` 0, RSSI 125),
   which are dropped; the identity is kept.
3. If neither does, once more between `AT+SHCONN` and `AT+SHBOD`.

`+CENG` prints the TAC and the cell id in decimal; `+CPSI` prints the TAC in
`0x` hexadecimal. Values outside the protocol's bounds are left out, because
the backend would answer `400` and the collar would drop good fixes. The cell
is forgotten when the modem detaches. If `AT+CSQ` stays unknown, its RSSI is
stamped on the fixes instead. **A cell identity is a coarse position:** logs
and `SessionStats` only have its technology, RSRP and neighbor count.

**HTTPS (TLS 1.2).**

- **CA certificate (one-time):** `provision_ca_cert` stores the PEM in the
  modem file system (`AT+CFSINIT`, `AT+CFSWFILE` with the `DOWNLOAD` prompt,
  `AT+CFSTERM`) and converts it (`AT+CSSLCFG="convert"`).
- **Request:** `http_post_json` sends, in order:
  1. `AT+SHCONF`: URL, body length 1024, header length 350.
  2. `AT+CSSLCFG="sslversion",1,3` and SNI.
  3. `AT+SHSSL=1,"<ca>"`.
  4. `AT+SHCONN`.
  5. `AT+SHCHEAD`.
  6. `AT+SHAHEAD` for `Content-Type` and `Authorization: Bearer`.
  7. `AT+SHBOD=<len>`, then the body at the `>` prompt.
  8. `AT+SHREQ="<path>",3` (POST), waiting for `+SHREQ: "POST",<status>,<len>`.
  9. `AT+SHREAD=<offset>,512`, repeated. The body is streamed straight out
     of the 128 B receive buffer into a `BodySink`, which decides from the
     status and length how much it wants. At most 16 KiB are scanned.
- **Download (M6):** `http_get_with` runs the same set-up without the
  `Content-Type` header and body, then `AT+SHREQ="<path>",1` (GET). It
  refuses a body above the caller's limit before reading any of it, then
  streams the whole body, with no 16 KiB cap, into a `DownloadSink` (see
  [Streaming HTTPS GET](#streaming-https-get)).
- **Disconnect:** `AT+SHDISC` always runs, before and after the request.
- **Status mapping:** the status becomes `tracker_core::UploadOutcome`. If
  the network dropped the PDP context during the request, the result is
  `ModemError::PdpDeactivated`.
- **Validation before any I/O:** URL, path, token and file names are checked
  for length, quotes and control characters, and the scheme must match the
  TLS setting.

**Telemetry JSON.** The wire format is specified in
[../protocol/README.md](../protocol/README.md) (section 3), the single source
of truth shared with the backend. `encode_telemetry_json` writes one
`TelemetryRequest`, matching `backend/lib/internet_of_dogs/domain/telemetry.ex`:

- **Fields:** `device_id` (UUID text), `recorded_at`, `latitude`,
  `longitude`, and optionally `altitude_m`, `accuracy_m`, `speed_mps`,
  `battery_pct` and `signal_rssi`.
- **Number formats:** `recorded_at` is RFC 3339 UTC. Coordinates have six
  decimals. Measurements have up to two decimals and never `-0`.
- **Size:** the output is at most 960 B.

`encode_telemetry_batch_json` writes the body of
`POST /api/v1/telemetry/batch`
(`backend/lib/internet_of_dogs/domain/telemetry_batch.ex`). The device is
named once in the envelope:
`{"device_id":"<uuid>","points":[{"recorded_at":...},...]}`. It packs as
many fixes as fit in 960 B and reports the count:

- at least 4 worst-case points;
- about 5 typical fully populated fixes;
- at most 11 minimal ones.

`encode_telemetry_json_with_cell` and `encode_telemetry_batch_json_with_cell`
add the optional `"cell"` as the last member
([section 3.3](../protocol/README.md#33-serving-cell-and-neighbors-cell)). It
takes up to 601 B of the same 960 B, so those batches carry fewer fixes, but
always at least one. If the first fix does not fit beside it, the cell loses
its last neighbors, then goes altogether.

The tests check both encoders against `serde_json`, plus property tests.
`tests/protocol_vectors.rs` also encodes every fix in
`protocol/vectors/telemetry_single.json` and `telemetry_batch.json` and
requires the exact expected bytes, which the backend's `mix test` decodes
from the same files.

**Config downlink.** Specified in
[../protocol/README.md](../protocol/README.md) (sections 4 and 6). The backend
answers both `201` and `409` with a top-level `"config"` member, the device's
current configuration. A `201`
batch answer echoes every stored row, the geofence status and the alerts
*before* that member, so the answer is routinely several KiB. Two parts read
it without allocating:

- `ConfigExtractor`, a JSON lexical state machine fed chunk by chunk. It
  tracks nesting, strings and escapes, and copies only the root object's
  `"config"` member. A `"config"` nested in an echoed row, or inside an
  alert message string, is never taken.
- `parse_device_config_json`, a strict parser. Every field is required,
  types and ranges are checked, unknown keys are skipped (forward
  compatibility), and the result must pass `DeviceConfig::validate`.

Both are checked against every response in
`protocol/vectors/upload_responses.json` (fed whole and in 7-, 5- and 1-byte
chunks) and every configuration in `protocol/vectors/device_config.json`.

**`ModemSession`.** `run_wake_cycle` borrows its GNSS port and its uplink
port at the same time, but both are the same modem. The modem therefore
lives in a `RefCell<ModemSlot>`, one variant per typestate, and
`ModemSession` hands out two adapters over it:

- `PositionSource`: power on if needed, start GNSS, `acquire_fix`, stop
  GNSS, park `Idle`.
- `TelemetryUplink`: attach through `Idle`, read the serving cell, encode
  the batch with it, POST to `/api/v1/telemetry/batch`, and stream the answer
  through
  `ConfigExtractor`. It reports the backend verdict, `fixes_sent` and the
  config.

The slot is only accessed with `try_borrow_mut`, never across an `.await`.
A failed transition falls back to `recover_to_idle`, and if that also fails
the modem is parked powered off. `power_off` brings the modem down from any
state. `SessionStats` counts power-ons, attaches, requests, hard resets,
`AT+SHREAD` reads and the last error. Two `compile_fail` doctests check
that a slot variant cannot hold a modem in another state, and that a modem
taken from the cellular variant cannot start GNSS.

**Simulator.** `sim7080g::sim::SimModem` (feature `sim`) answers this command
set on a virtual clock and injects faults: hung firmware (until PWRKEY, until
a power cycle, or forever), per-command `ERROR`, `+CME ERROR`, silence or an
overlong line, one-byte reads, boot garbage, interleaved URCs, slow
registration, a missing SIM, and a PDP drop mid-request. The HTTP response
and the `+CGNSINF` report can be changed at run time (`set_http_response`,
`set_gnss_report`), and `AT+SHREAD=<offset>,<len>` behaves like the modem
(an offset past the end is an `ERROR`). Since M6 it also answers `GET`
with a configurable status and body. `SimBody::Image` is generated on the
fly: the image magic first, and AT framing planted every 4 KiB to catch a
driver that parses the body as text. It can also drop the PDP context once
at a chosen body offset (`get_drop_pdp_at`) and corrupt one byte
(`get_corrupt_at`). It models `AT+CFUN` like the real modem: it boots at
`+CFUN: 1`; `AT+CFUN=0` prints `+CPIN: NOT READY` before `OK` and drops
registration and any PDP context; while cellular RF is off, `AT+CPIN?`
answers `+CME ERROR: 10` and `AT+CEREG?` stat `0`. After `AT+CFUN=1` the
SIM can take `sim_reinit_ms` to come back (default 0). A running GNSS
engine with its antenna powered never fixes while cellular RF is on,
and `SimStats` counts such polls (`starved_gnss_polls`) and any `BLDO2`
switch-on before `AT+CFUN=0` (`antenna_on_with_cellular_rf`). It runs the
driver tests, `host-sim`, and the self-tests of a `self-test` build.

## AXP2101 driver

Every write in `axp2101::Axp2101` except the interrupt-status clear goes
through one private read-modify-write function. It can only address a
`Register` variant, so DC1's voltage register `0x82` is unreachable. It refuses a `0x80` value whose DC1 bit differs from
the value just read, and it skips writes that would not change anything.
Policy checks run before any I2C traffic: BLDO1 cannot be disabled, DC3
takes no LDO voltage, and BLDO1 stays at 1.8 V (`LdoVoltageMv::LEVEL_SHIFTER`,
the SIM7080G's I/O voltage; a real board reads `0x96 = 0x0d`, see
[docs/hardware-modem-diagnostic.md](../docs/hardware-modem-diagnostic.md)).

| Method | Effect |
| --- | --- |
| `battery_voltage_mv` | `((0x34 & 0x1F) << 8) \| 0x35`, a 13-bit value in mV (XPowersLib `getBattVoltage`); `None` without a battery |
| `disable_ts_pin_measure` | `0x50 = (0x50 & 0xF0) \| 0x10`, then clear `0x30` bit 1 (XPowersLib `disableTSPinMeasure`) |
| `enable_battery_voltage_measure` | Set `0x30` bit 0 |
| `set_rail_enabled` | Flip exactly one enable bit |
| `set_dc3_voltage` | `0x84` code `88 + (mV − 1600) / 100`, preserving reserved bit 7 |
| `set_ldo_voltage` | ALDO3/BLDO1/BLDO2 code `(mV − 500) / 100`, preserving bits 7:5 |
| `read_bringup_registers` | Read-only: a `BringupReadback` of the eight registers `init_t_sim7080g_s3` configures, decoded (rail enables and millivolts, TS and VBAT ADC) and checked by `baseline_checks` |
| `init_t_sim7080g_s3` (alias `init_board_defaults`) | See the steps below |
| `set_irq_enable(IrqMask)` | Writes INTEN1..3 (`0x40`–`0x42`) to exactly the mask, through the guarded path (unchanged registers are not rewritten) |
| `irq_enabled` / `irq_status` | One 3-byte read of INTEN1..3 / INTSTS1..3 (`0x48`–`0x4A`); reading does not clear |
| `clear_irq_status` | Reads INTSTS1..3, writes back only the non-zero bytes (write-1-to-clear) and returns the cleared `IrqMask` |

`init_t_sim7080g_s3` runs these steps in order:

1. Verify the chip ID. An unknown device gets no writes at all.
2. Disable TS-pin measurement and enable the VBAT ADC.
3. Turn BLDO1 on. Its voltage is not written: the PMU holds 1800 mV
   (`0x96 = 0x0d` on a real board).
4. Turn DC3 off, then set it to 3000 mV.
5. Turn BLDO2 off, then set it to 3300 mV.
6. Turn ALDO3 off.

The status registers are write-1-to-clear, so a read-modify-write would be
wrong for them. `clear_irq_status` uses a second private write path whose
register argument is a private `IrqStatusRegister` enum: it cannot name
anything outside `0x48..=0x4A`. `IrqMask` is the 24-bit view (bit `8·n + b`
is bit `b` of register `n`), with the named sources `WARNING_LEVEL1/2`,
`PKEY_LONG`, `PKEY_SHORT`, `VBUS_REMOVE`, `VBUS_INSERT`, the board's
`SLEEP_WAKE_DEFAULTS` and `ALL`. Its `Display` names them (`VBUS_INSERT |
PKEY_SHORT`, `bit 3` for an unnamed one).

Afterwards the modem and antenna rails are off but preset, matching
`Modem<PoweredOff>`. Rails are switched off before their voltage changes, so
a supply is never retuned while live. The sequence is idempotent.

The tests run against `SimPmu`, which models the write-1-to-clear status
registers and the `IRQ` line (asserted while an enabled event is pending).
They check every guard and reserved-bit mask, the exact write sequence of
the bring-up, the interrupt enable bytes, that a clear writes back only
pending bits and leaves a later event pending, and a property test of random
operation sequences on random register files. The sequences include
interrupt enables, clears and incoming events. In every sequence DC1 never
changes, `0x82` is never written, BLDO1 is never disabled, reserved bits
survive, and every status write clears only bits that were pending.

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

`src/modem_hw.rs` drives the modem lines:

- **PWRKEY** goes through an inverting transistor, so asserting it drives
  GPIO41 high.
- **DTR** is held low for the whole session, so the modem UART never
  sleeps between commands.
- **DC3 and BLDO2** are switched through the PMU, which the battery reader
  shares behind an `embassy-sync` mutex. Every PMU transaction is bounded
  to 50 ms.

None of these pins is driven in bench mode.

`board.rs` rejects at compile time any edit that assigns a non-existent GPIO,
assigns one GPIO twice, or uses a reserved GPIO. At boot, `main.rs` also
checks that the peripherals it claims match the map.

### Power domains (AXP2101)

| Rail | Load | Setting | Firmware policy |
| --- | --- | --- | --- |
| DC1 | ESP32-S3 core | 3.3 V | **Never modify or disable.** Not representable in `axp2101::ControllableRail`. Shares enable register `0x80` with DC3; RMW helpers change exactly one bit (tested exhaustively). |
| BLDO1 | ESP32-S3 ↔ SIM7080G UART level shifter, SIM7080G (1.8 V I/O) side | 1.8 V (`0x96 = 0x0d`, read back from a real board; the firmware never writes it) | Must stay on: disabling, or setting any other voltage (3.3 V included), returns `RailError::Protected` without I2C traffic. |
| DC3 | SIM7080G main supply | 3000 mV (range 2700–3400 mV) | `Dc3VoltageMv` rejects anything outside the window or off the 100 mV grid. |
| BLDO2 | Active GNSS antenna | 3300 mV | Required for GNSS fixes. |
| ALDO3 | microSD card | off | Off by default. |

The board has no battery NTC. **TS-pin measurement must be disabled at PMU
initialisation, otherwise the charger refuses to charge** (vendor README note
3). `axp2101::rail::ts_pin_as_external_input` and `adc_channel_without_ts`
compute the register values, and `Axp2101::init_t_sim7080g_s3` applies them first. The
board runs this bring-up at every boot, before anything touches the modem.
If it fails or times out (500 ms), the firmware stays in bench mode and
never powers the radio.
The SIM7080G cannot run GNSS and LTE at the same time (vendor README note 1), which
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
if the app outgrows `app0`. Since M6 `otadata`, `app0` and `app1` carry
over-the-air updates (see
[Dual-slot OTA with automatic rollback](#dual-slot-ota-with-automatic-rollback)).

## Building and testing

### Host checks (no embedded toolchain needed)

Requires a stable Rust toolchain ≥ 1.95 with `rustfmt` and `clippy`.

```sh
./firmware/scripts/check-host.sh
```

The script runs, in order:

1. `cargo fmt --check` on the host workspace and the board sources.
2. `cargo clippy --workspace --all-targets -- -D warnings`, then the same
   for `collar-app` without `self-test`, as the fleet image builds it.
3. `cargo test --workspace`.
4. `host-sim`, which prints the summary, the multi-wake fault scenario and
   the M4 deep-sleep timeline. The summary includes the simulated
   `+CGNSINF` → JSON pipeline, one full simulated wake with HTTPS upload,
   and the PMU bring-up write log.
5. `host-sim e2e --mock`, the [end-to-end flow](#end-to-end-against-the-backend-host-sim-e2e)
   against the in-process backend model. No Docker is needed.
6. `host-sim vopr --mock`, the [deterministic fault simulation](#deterministic-fault-simulation-host-sim-vopr)
   with the five curated CI seeds, the determinism re-run and the
   concurrency smoke, against the in-process backend model.

`host-sim` exits non-zero if a driver run fails, a power-safety invariant
breaks, the deep-sleep timeline breaks an invariant, an end-to-end check
fails, or a VOPR invariant breaks. The test suites (760 tests, 60 of them
`proptest` properties, and 11 doctests in total):

| Suite | Covers | Tests |
| --- | --- | --- |
| `tracker-core` unit tests | Config bounds, UUID text round trip, hysteresis, backoff, policy, RTC state codec and CRC (incl. a clock before the boot-loop window start), wire helpers; M4: panic location codes, `reconcile_sleep` (on time, early, late, saturating), crashes recorded at uptime, the `SleepMeta` codec, `ResetCause` faults and `apply_boot` | 97 + 1 doctest |
| `tracker-core/tests/wake_cycle.rs` | Controller over scripted ports: step order, every upload outcome, malformed-fix isolation, backoff, critical battery and its last-gasp fix, boot loop, hysteresis and stationary stretch across wakes, port failures, partial batches (`fixes_sent`), config fallback, updates and echoes; M4: a reconciled early wake keeps the backoff, a crash loop recorded by the panic handler parks the next wake; M5: a downlinked Live/Eco mode or interval sizes the very same sleep (Live demoted on a Low battery, Critical still an hour, rejected updates ignored) | 36 |
| `tracker-core/tests/protocol_vectors.rs` | The shared protocol vectors ([../protocol/README.md](../protocol/README.md)): `DeviceConfig` bounds, defaults, every validation and update case; battery thresholds, every transition, charging and chatter sequence; every status row and every backend status through `UploadOutcome::from_http_status` | 11 |
| `tracker-core/tests/properties.rs` | `proptest`: hysteresis bands and stability, backoff and jitter bounds, RTC state round trip and all 472 single-bit flips, re-signed garbage, boot-loop window, distance vs. haversine, sleep bounds and monotonicity, `validate()` vs. an independent spec, UUID text; M4: reconciled clock = pre-sleep + actual sleep, early wakes never expire a backoff or a window early, location codes outside the reserved range and distinct per line, three quick crashes trip and the cooldown clears, `SleepMeta` bit flips and garbage, deep-sleep wakes land on real time, faults counted once | 29 |
| `storage` unit tests | Header, codecs (stable wire bytes), `SimNorFlash`, queue (FIFO, reopen, eviction, corruption recovery), config store; M5: SHA-256 (NIST vectors, one million `a`, streaming splits), `ProvisioningData` rules, codec and redaction, CA certificate metadata, chunk and sync codecs, PEM validation, every record kind coexisting in one store, a format that carries provisioning and the sync record over, damaged chunks detected, wiping, and the console (a full session, token rotation, refusals that write nothing, line editing and overflow, oversized and malformed certificates, `wipe confirm`, the token never echoed); M6: the `otadata` codec against esp-bootloader-esp-idf 0.6.0's byte vectors and the ESP-IDF CRC (not IEEE), slot and sequence arithmetic, the bootloader's selection (CRC, `Invalid`/`Aborted`, the second copy on a tie), activation writing only the inactive copy, the confirmation and rollback rules, the update guard, the simulated bootloader's transitions, region checks, and the image writer (padding, magic, oversize, the running slot refused before any flash access, stream and read-back digests, word reads); the console's firmware line | 81 + 2 doctests |
| `storage/tests/properties.rs` | `proptest`: codec round trips; corrupted and arbitrary bytes never panic and decode only to canonical values; queue against a FIFO model with reopens and eviction | 7 |
| `storage/tests/power_loss.rs` | Power cut at every flash write and erase (above) | 2 × 6702 replays |
| `storage/tests/ota_power_loss.rs` | M6: the full dual-slot lifecycle (fresh `app0` → update into `app1` → `Valid` → update into `app0` → gate fails, rolled back to `app1` → update into `app0` that dies before its gate, aborted by the bootloader); rejected images (wrong SHA-256, a bit flipped in flash before the read-back, a foreign image, an oversized one) leave `otadata` byte-identical with zero writes; the running slot is never read, written or erased; a power cut at every write and erase of every `otadata` operation and of the bootloader's own writes, in all three tear modes with 1- and 4-byte reads, and during the image write: the simulated bootloader always boots a complete, verified image | 6 (84 `otadata` replays) |
| `storage/tests/config_power_loss.rs` | M5: `DeviceConfig`, `ProvisioningData`, a chunked CA certificate (1 to 8 chunks, rotations, identical re-saves) and its sync record side by side on four 4 KiB pages; a power cut at every write and erase of every save, in all three tear modes, with 1- and 4-byte reads. Each record ends up old or new, a certificate never fails its SHA-256 check, nothing needs a format, and the store keeps working | 2 × 873 replays |
| `sim7080g` unit tests | AT engine over a scripted transport (finals, URC interleaving, prompts, overlong lines, byte-at-a-time reads, resync, `+SHREAD` data blocks in either order); the line tap a diagnostic reads the engine through; power sequencing, recovery escalation, faults, attach, HTTPS sequence and chunked response reads, CA provisioning, PDP drop (against `SimModem`); `+CGNSINF` parsing in both layouts (18 fields as a real SIM7080G sends them, replayed from the outdoor capture, and 21 fields) and fix gates, including the satellites-in-view fallback and acquisition over the captured sequence; civil time; single and batch JSON vs `serde_json`; `ConfigExtractor` (decoys, escapes, any chunking) and the strict config parser; `ModemSession` adapters (fix, upload and graceful power-off; `run_wake_cycle` driving the modem; multi-KiB answers in chunks; byte-packed batches; `409` with a config; PDP re-establishment; a dead modem parked off; an unavailable slot; token redaction; M5: `ModemSession::provision_ca_cert` from off, cellular and GNSS, bad input refused with no AT traffic, soft recovery after an AT failure, a hung modem power-cycled, a dead one parked off; M6: streaming `GET` of a multi-chunk binary image past the scan cap, byte-at-a-time reads and URCs, a static body into a `SliceSink`, an oversized body refused before reading, a sink that stops early, a PDP drop and a failed read mid-download, a corrupted byte delivered as such, invalid input refused before any I/O; `ModemSession::http_get_stream` from off and from GNSS, oversized, a PDP drop recovered by the next attempt, a modem hung mid-download power-cycled back to `Idle`, a bad path with no AT traffic); cellular RF handover (`AT+CFUN=0` before `BLDO2` and `AT+CGNSPWR=1`, the antenna never switched on when it fails, a 10 s `AT+CFUN` deadline, `AT+CFUN=1` before `AT+CPIN?`, a SIM re-initialising after `AT+CFUN=1` or never coming back, the real `+CPIN: NOT READY` before `OK`, GNSS starved in the simulator while cellular RF is on, and the full `ModemSession` GNSS-to-upload handover); GNSS engine set-up after `AT+CFUN=0` (`AT+CGNSMOD` read first and GPS + GLONASS written at most once, an unreadable setting rewritten; `+CGNSMOD` / `+CGNSXTRA` parsing; the stalled `+CGNSXTRA: -2` answered by `AT+CGNSCOLD` right after `AT+CGNSPWR=1`, no cold start without it, refused or silent set-up steps and cold starts never failing `start_gnss`, a dead link stopping it before `BLDO2`); the settle window (target accuracy, most accurate and newest fix kept, the timeout and a dead modem cutting it short, Run 2 and Run 5 sequences replayed); the simulator's stalled-XTRA model; the set-up made once per modem power-on, with warm starts sending no `AT+CGNSCOLD`; `AT+CSQ` asked again after `AT+SHCONN` when the attach got no answer; the `trace` line splitter and its token redaction; the serving cell (`+CENG` and `+CPSI` captures with synthetic identities, 1 to 8 neighbors, no service, unsettled placeholders, malformed and out-of-range values, the `AT+CPSI?` fallback, the late retry, its RSSI standing in for `AT+CSQ`, no identity in `Debug` or `SessionStats`, forgotten on detach, neighbors then the cell dropped from a small buffer); 23 of them `proptest` | 285 + 7 doctests (4 `compile_fail`) |
| `sim7080g/tests/protocol_vectors.rs` | The shared protocol vectors: exact bytes of every single and batch request vector (and the packed count), with and without a `cell`, batch and cell constants, the empty batch; `ConfigExtractor` on every upload response (whole, 7- and 1-byte chunks) and the exact `ConfigParseError` of every refused one; `parse_device_config_json` on every config and tracking mode; out-of-range fixes the firmware cannot even construct | 14 |
| `axp2101` unit tests | Register helpers (exhaustive single-bit RMW), every write guard and reserved-bit mask, BLDO1 disable without bus traffic, BLDO1 pinned at 1800 mV (3300 mV refused), bring-up sequence and idempotence; `IrqMask` bits, registers and `Display`; interrupt enable bytes, status reads, write-1-to-clear of only the pending bytes, the `IRQ` line, bus errors; the bring-up readback (read-only, DC3 and LDO decoders against the encoders, every baseline check, the register values read from a real board); `proptest` over random operation sequences including interrupt calls (DC1 never touched) | 54 + 1 doctest |
| `collar-app` tests | `tests/wake.rs`: the warm Live chain over `SimModem` and `SimNorFlash`: when the modem is parked and what ends the chain (no fix, a hard reset in the cycle or in the park, another mode, the button, 60 cycles), the wake ceiling fed only while the modem is parked, the state saved between cycles, hard resets counted once, the rails cut when the driver cannot switch them, the CA certificate synced once and deferred on a critical battery. `tests/self_test.rs`: every self-test the board runs at boot, and a failing one reported. `tests/provisioning.rs`: flash before build time, and every refusal. `tests/ca_sync.rs`: an upload that cannot be recorded, is refused or finds a damaged certificate. `tests/wifi_scan.rs`: the scan privacy filter (address bit, `_nomap`, SSIDs that cannot be read), one entry per access point, home matching, and no address or SSID in the log text | 16 + 20 + 6 + 4 + 13 |
| `host-sim` tests | Library units (partition table; HTTP client: base URLs, request headers, every status as an answer and broken or mistyped answers as errors, over a real socket; token redaction, mock backend battery and distance rules, `+CGNSINF` scripting, the scenario backend's `409` rule), multi-wake fault scenario (`tests/scenario.rs`), summary smoke tests, the full end-to-end flow against the mock backend plus an unreachable-backend failure (`tests/e2e_mock.rs`), the M4 boot path over simulated RTC memory (`tests/deep_sleep.rs`), and M5 provisioning (`tests/provisioning.rs`: the `provision` and `inspect-config` binary, every argument error, a flash-provisioned collar syncing its CA once and uploading with the flash token, a full console session, and every rendering, each asserting that neither the token nor any piece of it is printed); M6 (`tests/ota.rs`): an update downloaded over the simulated modem, verified, activated, confirmed and kept, and refused while the running image is unconfirmed; a failed gate rolled back; an image that hangs before its gate aborted after the watchdog reset; bad downloads (a `404`, bad magic, wrong SHA-256, oversized, a PDP drop, a byte corrupted in transit) never touching `otadata`; a bit flipped in flash failing the read-back; watchdog and brown-out resets keeping the `RtcState`, the queue and the `ConfigStore`; a brown-out torn into a queue write | 24 + 9 + 5 + 2 + 10 + 6 + 8 |
| `host-sim` VOPR (`src/vopr/`, `tests/vopr_mock.rs`) | Library units (cargo reports them together with the 24 above, 42 in all): xoshiro256** determinism and ranges, schedule determinism, geofence clearance, battery threshold crossings, patch validity, the proxy's batch parsing and its passthrough, storm and drop actions against the mock backend, oracle rules (stale points raise no alert, every transition one alert, unexplained disappearance and config regressions caught), CLI parsing. Integration (`tests/vopr_mock.rs`): all five profiles pass against the mock with their fault classes exercised; same seed, same trace hash; different seeds, different hashes; the oracle rejects injected violations (missing, fabricated and duplicate rows, a changed payload, a stored malformed fix, a regressed `config_version`, missing, duplicate and retyped alerts); the concurrency smoke; a failure prints its seed and replay command | 18 + 8 |

The `host-sim` scenario drives the real controller, queue and config store
over `SimNorFlash` through ten wakes. Each one boots through `SimChip`
(described below), so the board's own RTC bookkeeping counts the faults:

1. Two healthy uploads (`201`).
2. A backend outage (`503`): the fix is buffered and the backoff engages.
3. A batch the backend stores but whose acknowledgement is lost (`504`).
4. A power cut in the middle of a flash write. The next boot is a brown-out
   reset: it reopens the queue from the raw flash image and the RTC state
   from the last sleep, and counts the fault.
5. Recovery: `409` for the re-sent batch, `201` for the rest, queue drained,
   backoff reset.
6. A fix with a GPS week-rollover date, dropped after a `400`.
7. A critical battery (GNSS skipped, 3600 s sleep).
8. Three panics within two minutes (900 s sleep with zero peripheral
   accesses).
9. A charger connection.

It ends by checking that every durably queued fix reached the backend.

The M4 deep-sleep timeline (`host_sim::deep_sleep`) runs the board's boot
path on byte images: `SimChip` holds the two RTC images, the RTC timer and
the next reset cause. Its `boot`, `panic`, `deep_sleep` and
`boot_loop_sleep` call the board's own bookkeeping (`collar_app::rtc_image`)
over those images. Around the real
`run_wake_cycle` it plays fourteen boots:

1. An upload fails (`503`).
2. A button wake 40 s into the 300 s sleep is reconciled. The backoff still
   holds: no request, 79 s left.
3. The next timer wake uploads again.
4. Three crashes 5 s into consecutive boots: the breaker opens and the 900 s
   timer-only sleep follows. The cooldown wake is reconciled and runs
   normally.
5. A hang that ends in an unannounced watchdog reset is counted as
   `WDT_RESET`.
6. A power loss restarts from defaults.

At every boot the controller's clock equals the RTC timer, minus the 30 s
hang that nothing could record.

### End-to-end against the backend (`host-sim e2e`)

`host-sim e2e` runs the real firmware stack on the host against an HTTP
backend. Every wake reopens the `TelemetryQueue` and `ConfigStore` from raw
`SimNorFlash` bytes and decodes `RtcState` from its RTC-memory image. It
then runs `run_wake_cycle` with `ModemSession` driving the `Modem`
typestate over `SimModem`. This collar (`host_sim::collar`) is also the one
`host-sim vopr` drives; only what carries its uploads differs.

The simulated modem has no network, so each upload is **bridged**:

1. The batch body, the same bytes the modem sends, is POSTed to the backend
   over TCP with the device's bearer token.
2. The backend's real status and body are loaded into `SimModem`.
3. The adapter runs the full `AT+SHBOD` / `AT+SHREQ` / chunked `AT+SHREAD`
   sequence and extracts `"config"` with `ConfigExtractor`.

The bridge checks that the modem sent exactly the bytes the backend
received. What this does not exercise is the modem's real network, TLS and
timing: that needs hardware.

The flow takes the collar through these steps:

1. Register a device (one-time `ptk_` token) and a 150 m "Home Yard" safe
   zone.
2. Two healthy uploads (`201`).
3. Two wakes without coverage: the fixes are buffered in flash.
4. A power cut in the middle of a flash write; the next boot reopens
   everything from raw bytes.
5. A batch the backend stores but whose `201` is lost (`504`, injected by
   the bridge), so the backoff engages. The retry gets a real `409` and
   counts as an acknowledgement.
6. `PATCH /config` to `live`, adopted from the piggybacked `"config"` (v2)
   and persisted.
7. A geofence exit at 400 m, then low and critical battery (the last-gasp
   fix).
8. `PATCH` back to `normal` (v3) while charging.
9. A token rotation: `403`, a 1 h auth backoff, re-provisioning with the
   new token, then the buffered fixes drain.
10. A reconciliation: `GET /history` must hold exactly the fixes the
    collar durably queued (none missing, none duplicated). `GET /alerts`
    must hold exactly one `exited_safe_zone`, one `low_battery` and one
    `critical_battery`.

```sh
# No Docker: in-process model of the backend (also run by check-host.sh).
cargo run -p host-sim -- e2e --mock

# Live: the real Elixir/Phoenix + TimescaleDB backend. host-sim signs its
# throwaway owner in through POST /api/v1/auth/dev-session, which needs
# DEV_AUTH_ENABLED=true (development only; production refuses it).
cd backend
DEV_AUTH_ENABLED=true docker compose -p internet-of-dogs-e2e up -d --build --wait
cd ../firmware
cargo run -p host-sim -- e2e --backend-url http://localhost:8080
cd ../backend
docker compose -p internet-of-dogs-e2e down -v --rmi local
```

`backend/docker-compose.yml` pins `name: internet-of-dogs`. The `-p` flag gives
the run its own containers, image and database volume, so `down -v` cannot
wipe a development database of the default project. The run exits non-zero
on the first failed check.

### Deterministic fault simulation (`host-sim vopr`)

The architecture rationale, the determinism rules, and the design trade-offs
are in
[research/deterministic-fault-simulation.md](../research/deterministic-fault-simulation.md);
this section covers usage.

`host-sim vopr` is milestone V4 of [../ROADMAP.md](../ROADMAP.md): a seeded,
deterministic simulator in the style of TigerBeetle's VOPR. One `u64` seed
fixes a whole run. The collar is the same real stack as `host-sim e2e`:
`run_wake_cycle`, the `TelemetryQueue` (8 flash sectors, 2 in the eviction
profile) and `ConfigStore` reopened from raw `SimNorFlash` bytes every wake,
`RtcState` decoded from its RTC-memory image, and `ModemSession` over
`SimModem` with each upload bridged to real HTTP. The run has three parts:

1. **Schedule.** The whole fault phase is generated from the seed up front
   (`vopr/workload.rs`):
   - a battery random walk across the 20/10/25/15 % tier thresholds, with
     the charger;
   - positions either inside the 150 m Home zone (0 to 110 m) or outside it
     (200 to 500 m), never near the edge;
   - wakes without a fix, and malformed fixes (timestamps in 2096, which
     the backend refuses with `400`);
   - coverage outages and `5xx`/`429` storms;
   - power cuts armed at one of the first six telemetry-flash operations
     of a wake, or during the config save, in every tear mode (a cut the
     wake never reaches is counted as missed);
   - owner `PATCH`es of the configuration.
2. **Fault phase.** The collar hands every upload to the seeded `FaultProxy`
   (`vopr/proxy.rs`): a plain call, in process and on the same thread, not a
   server. What the proxy delivers reaches the backend as a real HTTP
   request. Per upload it picks one action:

   | Action | Effect |
   | --- | --- |
   | `forward` | Pass through. |
   | `drop` | Give no answer, without contacting the backend (a transport error on the collar). |
   | `lost504` | Forward; the backend commits, the collar gets `504`. |
   | `inject:N` | `500`, `502`, `503` or `429` without contacting the backend. Storm wakes use only this. |
   | `hold504->wN` | `504` now; the request reaches the backend 1 to 4 wakes later, usually after newer requests. |
   | `relay201->wN` | A relay-style `201` now and delivery 1 to 4 wakes later: out-of-order points that the backend must treat as stale for the geofence and the battery tier. Never used for a batch with a malformed fix. |
   | `dup-late->wN` | Forward, and replay the same body 1 to 4 wakes later (a `409`). |
   | `patch+forward` | `PATCH /api/v1/devices/:id/config` right before forwarding, or between two batches of one wake. |

3. **Recovery tail.** Wakes without faults (charging, at Home) continue
   until the queue is empty, the proxy holds nothing, and the collar runs
   the backend's latest configuration. The tail must converge within a
   bound computed when uploads resume:
   `6 + ceil(queued / (4 x max_batches - 1)) + 8 x malformed queued`
   wakes, counted from the first tail wake that is not waiting out an
   upload backoff (hard cap: 300 tail wakes).

A power cut ends the wake as a brown-out: RTC memory keeps the image of the
last sleep and the next boot reopens both stores from the torn flash image.

| Profile (`--profile`, `auto` = seed % 5) | Emphasis |
| --- | --- |
| `mix` (seed % 5 = 0) | Every fault class at a low rate, malformed fixes included. |
| `storm` (1) | Two or three `5xx`/`429` storms of 6 to 12 wakes, drops, owner and proxy patches. |
| `flash-cuts` (2) | Queue-flash cuts armed on 40 % of wakes, config-save cuts on 70 % of the wakes with an owner patch, in all three tear modes; frequent owner patches. |
| `reorder-config` (3) | Held, relayed and late-duplicated requests, patches before and between uploads; produces stale geofence and battery points. |
| `eviction-malformed` (4) | A 2-sector queue (204 fixes) pre-filled to 3 below capacity, then a 6 to 9 wake outage: the queue evicts a whole page (102 fixes). 15 % malformed fixes. |

An oracle (`vopr/oracle.rs`) replays every response the backend committed
through its own model of deduplication and the alert rules (written
independently of the mock backend, which also models them). It then checks
the backend's `GET /history`, `GET /alerts` and `GET /config`. A run fails
with one of these invariants:

- `telemetry-exactly-once`: every durably queued fix that was not evicted
  or dropped as malformed is stored exactly once.
- `no-fabricated-rows`, `row-payload`: no row the collar never queued; the
  stored coordinates and battery equal the queued fix.
- `malformed-isolation`: malformed fixes are never stored, only malformed
  fixes are dropped as malformed, and the count matches
  `RtcState::dropped_malformed`.
- `fifo-eviction`, `eviction-accounting`: evictions remove only the oldest
  fixes, as many as the push reported, and the total matches
  `RtcState::dropped_queue_full`.
- `power-cut-durability`, `flash-integrity`: a power cut removes no queued
  fix except through an eviction the push needed; no flash bit is ever
  written from 0 to 1 without an erase, and the queue is never
  reformatted.
- `config-monotonic`, `config-convergence`, `bounded-convergence`: the
  collar's `config_version` never decreases, never exceeds the backend's,
  and reaches the backend's latest (every field equal) within the bound.
- `alerts-exactly-once`: each real zone or battery tier transition has
  exactly one alert, and stale points raise none.
- `backend-model`, `backend-status`: the backend's `accepted`/`duplicates`
  counts and status codes match the model.
- `gnss-pipeline`, `token-redaction`: harness consistency checks.

Every run also hashes a logical trace with `storage::sha256`
(`vopr/trace.rs`). Only the xoshiro256** generator (`vopr/prng.rs`) is
written in-tree, so no crate update can change what a seed means. The trace
holds
wake numbers, time offsets from the epoch, statuses, actions and stored
rows, never ids, tokens or wall-clock time, so the same seed gives the same
hash against the mock and against the real backend.
`--check-determinism` runs the first seed twice and compares hashes.
`tests/vopr_mock.rs` pins the hashes of the five curated seeds x 50 wakes
(`GOLDEN_TRACE_HASHES`): a pure refactor must not change them.
`--concurrency-check` adds a separate smoke test outside the trace: 10
rounds of a `PATCH` racing a `POST`, released together by a barrier; each
upload must see config `r` or `r + 1`, and the backend must answer no
`5xx` and store every point once.

```sh
# No Docker (also run by check-host.sh): the five curated seeds x 50 wakes.
cargo run -p host-sim -- vopr --mock --check-determinism --concurrency-check

# Live, as in CI job vopr-e2e (with your own -p project and ports), with
# DEV_AUTH_ENABLED=true for the owner's POST /api/v1/auth/dev-session.
cd backend && DEV_AUTH_ENABLED=true docker compose -p internet-of-dogs-vopr up -d --build --wait && cd ..
cargo run --manifest-path firmware/Cargo.toml -p host-sim -- vopr \
  --backend-url http://localhost:8080 \
  --seeds 0x5eed0000,0x5eed0001,0x5eed0002,0x5eed0003,0x5eed0004 \
  --wakes 50 --check-determinism --concurrency-check
cd backend && docker compose -p internet-of-dogs-vopr down -v --rmi local && cd ..

# Random seeds (printed first), one profile, the full trace of each run.
cargo run -p host-sim -- vopr --mock --random-seeds 20 --wakes 60 \
  --profile reorder-config --dump-trace
```

Options: `--seed S`, `--seeds S1,S2,...` (hex or decimal), `--random-seeds N`,
`--wakes N` (default 50), `--profile`, `--epoch-unix T` (default
1775001600, 2026-04-01T00:00:00Z), `--dump-trace`. With no seed option the
five curated seeds run. Every request to the backend opens a new TCP
connection, so a local sweep of hundreds of seeds can run out of ephemeral
ports (sockets in `TIME_WAIT`, seen on macOS); run such sweeps in batches of
about 100 seeds. A failure prints the seed, profile, wake, invariant,
details, the last 30 trace lines and the replay command, then exits 1:

```text
[vopr] FAIL seed=0x5eed0003 profile=eviction-malformed wakes=50
  invariant: telemetry-exactly-once
  ...
  replay: cargo run --manifest-path firmware/Cargo.toml -p host-sim -- vopr --backend-url http://localhost:8080 --seed 0x5eed0003 --wakes 50 --profile eviction-malformed
```

In CI, job `vopr-e2e` in [ci.yml](../.github/workflows/ci.yml) runs the
five curated seeds against the Compose backend on every PR. It then checks
the database directly with `psql`: the exact row and device counts the run
reported (`[vopr] BACKEND rows=N devices=M`), no duplicate
`(device_id, recorded_at)`, and no future-dated row.
[vopr-nightly.yml](../.github/workflows/vopr-nightly.yml) runs 30 random
seeds x 60 wakes at 04:00 UTC. Run it by hand with `seeds_count`, `wakes`,
or `seed` and `profile` to replay one seed on CI. Its step summary lists
every seed, trace hash and failure block.

What VOPR does not cover: the modem's real network, TLS and timing (the
bridge, as in `host-sim e2e`); physical flash and RTC memory (`SimNorFlash`
and byte images); concurrency inside the trace (proxy patches are sequenced
deterministically; only the separate smoke test races requests).

### Provisioning

A collar needs its device UUID and one-time bearer token (both returned by
`POST /api/v1/devices`), the backend URL, optionally an APN, and, for an
`https://` backend, the backend's CA certificate inside the modem. Since M5
all of it lives in the `config` partition (**runtime provisioning**), so a
single generic image serves every collar. Two workflows write it: the USB
console on the collar, and a `config` image built on the host.

#### Precedence

At every boot, right after mounting the flash and before deciding how lean
the wake is (`collar_app::provisioning`):

1. **Flash**: the `ProvisioningData` record, re-checked against the modem
   driver's own rules (`HttpEndpoint::validate`, the APN quoting). The
   banner shows `provisioning: device ..., token <redacted, 68 chars> [from
   flash]`.
2. **Build time**, only when flash holds no record, the record cannot be
   read, or it is unusable (each case is logged; nothing panics): the
   `INTERNET_OF_DOGS_*` variables of [the build-time fallback](#build-time-fallback),
   validated by the same `ProvisioningData` rules. Shown as `[from
   build-time fallback]`.
3. Neither: bench mode. The radio stays off and the console answers.

A flash-provisioned collar is treated exactly like a build-time one,
including the lean deep-sleep wakes that skip the self-tests.

#### Workflow 1: the USB console

Plug in USB-C and open the serial port (`espflash monitor`, or any
terminal on the ESP32-S3's USB-Serial-JTAG port; the log shares it). The
console (`storage::console::ProvisioningConsole`, served by
`src/console_io.rs`) answers:

- in **bench mode** (no usable provisioning), between heartbeats; input
  is polled every 20 ms;
- on a **provisioned** collar, in a **maintenance window**: wake it with
  the user button while USB power is present (`vbus_good`). The window
  stays open until 60 s pass without input, then the wake continues. A
  button wake on battery does not open it.

| Command | Effect |
| --- | --- |
| `help` | Command summary. |
| `status` | Stored provisioning, CA certificate (and whether the modem holds it), configuration, and the staged values. The token is always `<redacted, 68 chars>`. |
| `set-device <uuid>` | Stage the device UUID. |
| `set-token <ptk_...>` | Stage the bearer token (`ptk_` + 64 lowercase hex). The reply is `OK: token staged (<redacted, 68 chars>)`. |
| `set-url <url>` | Stage `https://host[:port]` (or `http://...` for development). |
| `set-apn <apn>` | Stage the APN; `set-apn -` for network-assigned. |
| `set-ca-name <name>` | Stage the CA file name in the modem; `set-ca-name -` clears it (plain HTTP only). |
| `begin-ca` | Paste a PEM certificate (at most 3072 B); capture ends at `-----END CERTIFICATE-----`, `cancel` aborts. |
| `discard` | Drop every staged value. |
| `save` | Merge the staged values over the stored record, validate, and persist (the CA certificate first). Nothing is written if a value is missing or invalid. |
| `wipe confirm` | Erase the whole `config` partition: provisioning, CA certificate, sync record and configuration. |
| `reboot` | Reset, so the new provisioning is resolved from scratch. |

```text
set-device 5e7a3c10-9b2d-4f61-8a07-c43e52d1960f
set-token ptk_<64 hex digits>
set-url https://api.internet-of-dogs.example
set-apn iot.1nce.net
set-ca-name ca.pem
begin-ca
<paste the backend's CA certificate>
save
reboot
```

- **No secret ever comes back out.** Input is not echoed; replies never
  repeat a rejected value; the token is only ever shown as `<redacted, 68
  chars>`. Every field other than `set-token` refuses anything that looks
  like a token (`ptk_`, or 64 hex digits in a row), so a token pasted into
  the wrong command is never echoed or logged.
- Lines are capped at 256 bytes; longer ones are discarded whole. The
  3 KiB certificate buffer belongs to the caller (bench mode or the
  maintenance window), not to the console.
- `reboot`, or a maintenance window that closes after a successful `save`
  or `wipe`, resets the chip. A software reset is not counted as a crash
  by the boot-loop breaker.
- The console never blocks the collar: if no host reads the port, replies
  are dropped after 100 ms instead of stalling the wake.

#### Workflow 2: a `config` image from the host

For factory or bench provisioning without typing, `host-sim provision`
builds the `config` partition image:

```sh
cd firmware
export INTERNET_OF_DOGS_DEVICE_TOKEN=ptk_...   # or --token, which lands in the shell history
cargo run -p host-sim -- provision \
    --device-id 5e7a3c10-9b2d-4f61-8a07-c43e52d1960f \
    --backend-url https://api.internet-of-dogs.example \
    --apn iot.1nce.net --ca-cert-name ca.pem --ca-pem backend-ca.pem \
    --mode normal --out config.bin
cargo run -p host-sim -- inspect-config config.bin
cd boards/lilygo-t-sim7080g-s3 && espflash write-bin 0x610000 ../../config.bin
```

- `provision` validates with the firmware's own rules (`ProvisioningData`,
  plus `HttpEndpoint::validate` and the modem's APN quoting), writes the
  records through the real `ConfigStore` onto a model of the board's
  flash (4-byte words, 4 KiB sectors) in a 64 KiB image whose size and
  offset are checked against `partitions.csv`, reads everything back
  through a fresh store, and prints the `espflash write-bin` command.
- `--mode` also stores an initial `DeviceConfig` (version 0, so the
  backend's first config wins); without it the collar starts on the
  defaults.
- Errors name the option or field, never its value; a stray argument is
  reported by position only. The report prints the token redacted.
- `inspect-config` shows what an image holds (also one read back with
  `espflash read-flash 0x610000 0x10000 config.bin`), including whether the
  CA certificate passes its SHA-256 check and whether the modem holds it.
- `config.bin` holds the token in clear
  ([flash encryption](#flash-encryption-production) is not enabled): delete
  it after flashing. Writing it does not touch the app or the telemetry
  queue, and a normal app flash does not erase `config`.

#### CA certificate sync

On every provisioned `https://` wake, before `run_wake_cycle`
(`collar_app::ca_sync`, logged as `CA certificate sync: ...`):

- **already synced**: the stored certificate's name and SHA-256 match the
  record of the last successful upload. Nothing is sent: one small flash
  read, no AT traffic, the modem stays off.
- **synced**: the certificate changed or was never uploaded. It is
  reassembled from its chunks (SHA-256 verified) into a 3 KiB buffer local
  to the never-inlined sync future, uploaded with
  `ModemSession::provision_ca_cert` (`AT+CFSINIT`, `AT+CFSWFILE`,
  `AT+CFSTERM`, `AT+CSSLCFG="convert"`; the modem is brought to `Idle`
  through the typestate, recovered on failure, and a power cycle is counted
  in `modem_hard_resets`), then recorded. The wake continues on the same
  powered modem.
- **missing in flash**: the modem's own copy is used (installed out of
  band, or by a previous image).
- A different name than the endpoint's, an unreadable certificate or a
  failed upload is logged as a warning and the wake carries on; the next
  wake retries. The sync is skipped on a critical battery.

The sync record describes what was last written into the modem. If the
modem's file system is ever wiped or the module swapped, `wipe confirm` and
re-provisioning force a new upload.

#### Build-time fallback

The `INTERNET_OF_DOGS_*` variables of the **build environment** (`option_env!`
in `src/main.rs`, never from source) are used only when flash
holds no usable provisioning record. A build without them is a generic
image: unprovisioned until the console or a `config` image provisions it.

| Variable | Required | Meaning |
| --- | --- | --- |
| `INTERNET_OF_DOGS_DEVICE_ID` | yes | Device UUID (`id`) returned by `POST /api/v1/devices` |
| `INTERNET_OF_DOGS_DEVICE_TOKEN` | yes | Its one-time `device_token` (`ptk_` + 64 lowercase hex digits) |
| `INTERNET_OF_DOGS_BACKEND_URL` | yes | `https://host[:port]`, or `http://…` for development only |
| `INTERNET_OF_DOGS_CA_CERT_NAME` | with `https` | CA certificate file name in the modem file system |
| `INTERNET_OF_DOGS_APN` | no | Access point name; unset or empty means network-assigned |

Empty values count as unset. A partial or malformed set (a non-canonical
UUID, a bad token format, an invalid URL or APN) is reported at boot,
naming the variable but never its value, and, with nothing usable in
flash, the collar stays in bench mode. Cargo tracks these variables, so
changing one rebuilds the crate. A build-time token is inside the flashed
image, so a provisioned image is a secret. The production fleet needs
[flash encryption](#flash-encryption-production) either way.

A provisioned collar enters the collar loop only if the PMU bring-up
succeeded and both flash partitions mounted. Otherwise it stays in bench
mode with the radio off. To build a provisioned image, pass the variables
to the pinned toolchain image. `-e NAME` without a value forwards the
host's value, so the token stays off the command line:

```sh
cd firmware
docker run --rm \
    -e INTERNET_OF_DOGS_DEVICE_ID -e INTERNET_OF_DOGS_DEVICE_TOKEN -e INTERNET_OF_DOGS_BACKEND_URL \
    -e INTERNET_OF_DOGS_CA_CERT_NAME -e INTERNET_OF_DOGS_APN \
    -v "$PWD:/work" -w /work/boards/lilygo-t-sim7080g-s3 \
    docker.io/espressif/idf-rust:esp32s3_1.95.0.0@sha256:ee04f9c2bd68543b73ffcccb34c44c328fcadaa2ce3eaf99c17b06671372793a \
    bash /work/scripts/container-build.sh lilygo-t-sim7080g-s3 /work/target/esp32s3-provisioned
```

Delete `target/esp32s3-provisioned/` after flashing. The board's `target/`
directory also keeps a copy until the next unprovisioned build.
`build-esp32s3.sh` deliberately forwards no variables: `docker build`
arguments would be recorded in the image history.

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
   header, section sizes, SHA-256 hashes, and the `app.bin` and `.text` sizes
   against `main` (the baseline is in `scripts/container-build.sh`; a delta
   never fails the build). The cargo registry and `target/` use BuildKit cache
   mounts, so rebuilds compile only the workspace and board crates.
3. `artifact`: exports only the outputs to `firmware/target/esp32s3/`:
   - `lilygo-t-sim7080g-s3.elf`: flashable ELF with debug info
   - `lilygo-t-sim7080g-s3.app.bin`: app image for `app0`
   - `build-report.txt`

The bench feature images (see
[Bench features](#bench-features-unprovisioned-builds)) go through the same
steps, with `--features <list>` added to both cargo commands:

```sh
./firmware/scripts/build-esp32s3.sh --features bench-at-trace
./firmware/scripts/build-esp32s3.sh --features bench-deep-sleep,bench-panic-test
```

They are exported to `firmware/target/esp32s3-bench/<list>/` (`+` instead of
each comma), so a bench build never replaces the default image in
`firmware/target/esp32s3/`. The script prints the ELF path, and
`build-report.txt` names the features.

Sizes (`espflash save-image`, `app0` is 3,145,728 B). `.bss` is static RAM,
most of it the main task's future:

| Image | App image | Share of `app0` | `.text` | `.bss` |
| --- | --- | --- | --- | --- |
| Default (the fleet image) | 452,560 B | 14.39 % | 365,293 B | 16,464 B |
| `--features self-test` | 714,608 B | 22.72 % | 583,457 B | 52,688 B |
| `--features bench-at-trace` | 740,416 B | 23.54 % | 609,273 B | 52,688 B |
| `--features bench-modem-test` | 763,888 B | 24.28 % | 632,745 B | 52,688 B |
| `--features bench-wdt-test` | 715,456 B | 22.74 % | 584,309 B | 52,688 B |
| `--features bench-ota-rollback-test` | 714,560 B | 22.72 % | 583,405 B | 52,688 B |
| `--features bench-deep-sleep,bench-panic-test` | 715,360 B | 22.74 % | 584,205 B | 52,688 B |

The Wi-Fi images, measured on 2026-12-29 against a `self-test` build of the
same sources (727,888 B, `.text` 596,733 B, `.bss` 53,464 B):

| Image | App image | Against `self-test` | Share of `app0` | `.text` | `.bss` |
| --- | --- | --- | --- | --- | --- |
| `--features bench-wifi-scan` | 1,098,560 B | +370,672 B | 34.92 % | 896,681 B | 101,560 B |
| `--features bench-wifi-scan,bench-modem-test` | 1,160,400 B | +432,512 B | 36.89 % | 945,193 B | 101,560 B |

Their `.bss` includes 36 KiB of the radio's heap. The other 64 KiB are RAM
that the bootloader leaves behind, outside `.bss`.

Before the simulators left it, the default image was 720,064 B with
55,664 B of `.bss`.

Each slot can hold an image six times the size of the default one, so OTA
has ample headroom.

To re-resolve the board's `Cargo.lock` inside the pinned toolchain:

```sh
./firmware/scripts/build-esp32s3.sh --update-lockfile
```

To get an interactive shell in the toolchain:

```sh
docker build --target toolchain -t internet-of-dogs-fw-toolchain firmware
docker run --rm -it -v "$PWD/firmware:/work" \
    -w /work/boards/lilygo-t-sim7080g-s3 internet-of-dogs-fw-toolchain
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
add `--erase-parts otadata` so that the bootloader returns to `app0`. The
`config` and `telemetry` partitions are not erased by a normal flash, so the
queue and the configuration survive reflashing. Logs come out of the USB-C
port (USB-Serial-JTAG). The boot log shows, in order:

1. `watchdogs armed: phase (TIMG0 MWDT) 45 s, wake ceiling (RWDT) 300 s`,
   then the boot report: reset reason and wake cause, the pin that woke the
   collar, the RTC state (restored or defaults, boot count, clock, panic
   window, last panic code), the sleep record, the reconciled sleep, any
   counted watchdog or brown-out reset, and the breaker state. With the
   breaker open, the log ends with the 900 s cooldown sleep.
2. The flash mount (partition offsets), the `otadata` state
   (`OTA: running app0; otadata: ...`) and the provisioning resolution:
   the record in flash, or why the build-time fallback is used. The banner
   adds the firmware line (version, slot, `otadata`).
3. The pin map, the power domains, the RTC-memory layout and the
   provisioning with its source (token redacted). A provisioned collar's
   deep-sleep wakes print a one-line banner instead and skip the self-tests
   and the dry run.
4. The self-tests, ending with `self-tests (pure only): all passed`, or
   `(pure and simulated)` in a `self-test` build, or `at least one FAILED`.
   The fleet image runs only the ones that need no simulator (the record
   header, codecs, `+CGNSINF` → JSON, `"config"` extraction, clock, panic
   codes and breaker). A `self-test` build runs all of these:
   - M1: record header, RTC state CRC and bit flips, fix and config codecs.
   - M2: `+CGNSINF` → JSON, the simulated modem duty cycle, the simulated
     PMU bring-up.
   - M3: `"config"` extraction from a decoy-laden batch answer, and a
     `ModemSession` batch upload with chunked `AT+SHREAD` over the
     simulated modem.
   - M4: clock reconciliation and the `SleepMeta` codec, panic location
     codes, the breaker trip and cooldown recovery, and the AXP2101
     interrupt enable and write-1-to-clear on the simulated PMU.
   - M5: provisioning, a chunked CA certificate, its sync record and a
     config side by side on RAM flash (token redacted everywhere); a whole
     console session with tokens pasted into the wrong fields; the CA sync
     over the simulated modem (uploaded once, then skipped).
   - M6: the OTA lifecycle on RAM flash (write and verify, activate, roll
     back, re-activate, confirm), and an HTTPS `GET` from the simulated
     modem into an OTA slot (`AT+SHREAD` blocks, stream and read-back
     SHA-256, activation).
5. The real AXP2101 bring-up, the battery voltage, and the PMU interrupts
   pending at boot (cleared).
6. The stores read back: the stored config, the CA certificate (and
   whether the modem holds it) and the number of queued fixes.
7. The wake-cycle dry run (`self-test` builds), then the OTA boot gate
   (silent unless an image awaits verification: `OTA: image on appX verified
   and marked Valid`, or a rollback and reset).
8. Then one of:
   - **unprovisioned:** the console greeting, then a heartbeat every 10 s
     with the hysteresis-filtered battery tier, the console answering in
     between (or, with `bench-deep-sleep`, one line per 5 s wake and no
     console);
   - **provisioned:** after a button wake on USB power, the maintenance
     window; then the CA certificate sync result, the wake summary (tier,
     mode, GNSS, queue, flush, HTTP status, `AT+SHREAD` count, next sleep),
     any adopted config version, and a warning if the queue has evicted,
     skipped or erased fixes this boot.
9. Before each deep sleep: the PMU wake sources and cleared interrupts, each
   wake pin armed or skipped, the sleep duration, and
   `stack high-water observed: N B`.

[docs/hardware-bringup-boot-log.md](../docs/hardware-bringup-boot-log.md) has
the boot log of an earlier, unprovisioned build on a physical board, and
[docs/hardware-modem-upload-log.md](../docs/hardware-modem-upload-log.md) has
provisioned wakes. None of them is of the fleet image as it is now, without
the simulated self-tests.

## Toolchain and dependency versions

What each host-workspace crate depends on. The first five are `no_std` and
also go into the board image, which adds the `esp-*` and `embassy-*` crates
of the second table.

| Crate | Workspace crates | External crates | Tests only |
| --- | --- | --- | --- |
| `tracker-core` | none | **none** | `embassy-futures`, `proptest`, `serde_json` |
| `sim7080g` | `tracker-core` | `embedded-io-async` | `embassy-futures`, `proptest`, `serde_json` |
| `axp2101` | none | `embedded-hal-async` | `embassy-futures`, `proptest` |
| `storage` | `tracker-core` | `sequential-storage`, `embedded-storage-async`, `sha2`, `arrayvec` | `embassy-futures`, `proptest` |
| `collar-app` | `tracker-core`, `sim7080g`, `storage`; `axp2101` with `self-test` | `embedded-storage-async`, `log`; `arrayvec` with `self-test` | `embassy-futures` |
| `host-sim` (host only) | all five | `serde`, `serde_json`, `ureq`, `embassy-futures` | none |

Versions as locked in the two `Cargo.lock` files:

| Component | Version | Notes |
| --- | --- | --- |
| Xtensa toolchain | `esp` Rust 1.95.0.0, `xtensa-esp-elf-gcc` 15.2.0 | `espressif/idf-rust:esp32s3_1.95.0.0@sha256:ee04f9c2bd68…1372793a` |
| `esp-hal` | 1.2.3 | Features `esp32s3`, `log-04`, `unstable` (async UART `embedded-io-async` 0.7 impls) |
| `esp-rtos` | 0.4.0 | Features `embassy`, `esp32s3`, `log-04` |
| `esp-bootloader-esp-idf` | 0.6.0 | `esp_app_desc!()`; MD5-checked partition table reader and `PartitionTable::booted_partition` (`src/flash.rs`). Its `ota_updater` is not used: the board drives `storage::ota` |
| `esp-storage` | 0.10.0 | Raw SPI NOR access through the ROM routines; the version `esp-bootloader-esp-idf` 0.6 already uses. Its optional `embedded-storage` feature is not needed: `src/flash.rs` implements the async traits itself. M6 reads `flash_encryption()` to refuse the app slots when encryption is on |
| `esp-radio` / `esp-alloc` | 1.0.0-beta.1 / 0.11.0 | `bench-wifi-scan` only. Pinned: 1.0.0-beta.2 is yanked, and 1.0.0-rc.0 needs esp-hal 1.3 and Rust 1.100. Built at `opt-level = 3`, as its documentation requires |
| `embassy-sync` | 0.8.0 | Async mutex sharing the PMU between the battery reader and the modem rails (the version esp-rtos 0.4 already uses) |
| `esp-println` / `esp-backtrace` | 0.18.0 / 0.20.0 | `esp-backtrace` without `panic-handler`: only `Backtrace::capture`, for the board's own handler |
| `portable-atomic` | 1.15.0 | `default-features = false`; the `AtomicU8` that esp-hal implements `Persistable` for (RTC-memory images); the version esp-hal 1.2.3 already uses |
| `embassy-executor` / `embassy-time` | 0.10.0 / 0.5.2 | |
| `embedded-hal-async` | 1.0.0 | `axp2101` driver bus trait |
| `embedded-io-async` / `embedded-io` | 0.7.0 / 0.7.1 | `sim7080g` UART traits; the version esp-hal 1.2.3 implements for `Uart<'_, Async>` (it also implements 0.6) |
| `log` | 0.4.35 | `default-features = false` in `collar-app`: the facade alone; the board picks the backend (`esp-println`) |
| `serde` | 1.0.230 | `host-sim` only: `default-features = false`, `derive` and `std`; the typed bodies of the backend API |
| `serde_json` | 1.0.157 | Host only: `host-sim`, and JSON checks in the `tracker-core` and `sim7080g` tests |
| `ureq` | 3.6.0 | `host-sim` only: `default-features = false`, so plain HTTP without TLS, compression or cookies |
| `sequential-storage` | 8.0.2 | `default-features = false`; MSRV 1.87 |
| `embedded-storage-async` / `embedded-storage` | 0.4.2 / 0.3.2 | `NorFlash` traits (MSRV 1.87) |
| `sha2` | 0.11.3 | `default-features = false`; behind the `storage::sha256` facade. The board builds it with `--cfg sha2_backend_soft="compact"` (`.cargo/config.toml`): the default backend adds 12 KB of `.text` |
| `arrayvec` | 0.7.9 | `default-features = false`; `ArrayString` for the fixed-capacity text in `storage`, the board and the simulated self-tests |
| `proptest` | 1.12.0 | Host dev-dependency only: `default-features = false`, `std` |
| `embassy-futures` | 0.1.2 | `block_on` in host tests and `host-sim` |
| `espflash` (in image) | 4.4.0 | |

esp-hal 1.3.0 / esp-rtos 0.5.0 (released 2026-12-08) need Rust 1.100. The
newest official `idf-rust` image ships 1.95 (and `esp32s3_latest` still points
at 1.93), so the firmware stays on the 1.2 release train used by the matching
`esp-generate` 2.0.0 template. The portable crates declare
`rust-version = "1.95"` so they keep compiling with the pinned toolchain.

## Roadmap

What each milestone put into the firmware. [../ROADMAP.md](../ROADMAP.md) has
the acceptance criteria, with what has been shown on hardware and what is
still open for each.

| Milestone | Scope |
| --- | --- |
| M0 (done) | Workspace, portable `no_std` crates, strict lints, verified board map, partition table, Dockerized Xtensa build, Embassy heartbeat. |
| M1 (done) | Collar logic and persistence, hardware-agnostic: `DeviceConfig`, battery hysteresis, upload backoff, stationary duty cycle, CRC32 `RtcState` and boot-loop breaker, the async wake-cycle controller; `sequential-storage` telemetry queue and config store with compact record codecs; property tests and power-loss fault injection; `host-sim` multi-wake fault scenario; on-target self-tests and wake-cycle dry run. |
| M2 (done) | Drivers, verified against simulators: async SIM7080G AT/URC engine, PWRKEY/DC3 power sequencing and escalating recovery, ownership-preserving fallible typestate transitions, `+CGNSINF` parsing and fix acquisition, LTE-M/NB-IoT attach, HTTPS/TLS 1.2 via `AT+SH*`, backend JSON encoder within 960 B; guarded AXP2101 writes and `init_t_sim7080g_s3`; `SimModem` / `SimPmu`; `host-sim` driver runs; on-target driver self-tests. |
| M3 (code complete) | Backend protocol and hardware wiring:<br/>• Batch uploads to `POST /api/v1/telemetry/batch` with a bearer token; the `"config"` downlink streamed from chunked `AT+SHREAD`, adopted and persisted; partial-batch accounting and the last-gasp critical fix in the controller.<br/>• `ModemSession` port adapters.<br/>• The board `ModemControl` (PWRKEY GPIO41, DTR GPIO42, DC3 and BLDO2 through the shared PMU) and the async `UART1` on GPIO4/5.<br/>• `init_t_sim7080g_s3` on the real PMU; `esp-storage` under `TelemetryQueue` / `ConfigStore` through the partition table.<br/>• Build-time provisioning; the provisioned wake loop and the unprovisioned bench mode.<br/>• `host-sim e2e`, verified against `backend/docker-compose.yml` and an in-process mock.<br/>**Since shown on hardware:** the PMU bring-up, real fixes, and `201` uploads over LTE-M and TLS ([field walk](../docs/hardware-field-walk.md), [traced uploads](../docs/hardware-modem-upload-log.md)). |
| M4 (code complete) | **M4 code complete, verified on host + Docker Xtensa; the panic breaker, timer and button wakes and seven bench wakes [shown on hardware](../docs/hardware-bench-tests.md); the 1,000-wake soak, the PMU and modem wakes, and power profiling still to do.**<br/>• Duty cycle: `run_wake_cycle` once per boot, deep sleep for `WakeSummary::next_sleep_s`.<br/>• `RtcState` and `SleepMeta` in RTC slow memory; the clock reconciled with the RTC timer on every deep-sleep wake.<br/>• The board's panic handler records a location code before resetting; unannounced watchdog and brown-out resets are counted; the breaker runs before any peripheral.<br/>• Wake on timer, button (GPIO0), PMU IRQ (GPIO6) and modem RI (GPIO3), with the anti-wake-storm guard; AXP2101 interrupt enable and write-1-to-clear.<br/>• Modem pins isolated for sleep.<br/>• `bench-deep-sleep` / `bench-panic-test`; the `host-sim` deep-sleep timeline.<br/>**Still open, needs a board:** the 1,000-wake soak, the GPIO6 and GPIO3 wakes, and the sleep current against the budget in the root README (BLDO1 left on, the isolated pads). |
| M5 (code complete) | **M5 code complete, verified on host + Docker Xtensa; a flash-provisioned collar has run Live wakes over TLS against the production backend ([field walk](../docs/hardware-field-walk.md)).**<br/>• Runtime provisioning: `ProvisioningData` in the `config` partition, resolved flash first with the build-time variables as a fallback; a flash-provisioned collar gets the same lean deep-sleep wakes.<br/>• The USB-Serial-JTAG provisioning console: in bench mode, and in a 60 s maintenance window after a button wake on USB power.<br/>• `host-sim provision` / `inspect-config`: verified 64 KiB `config` images for `espflash write-bin 0x610000`.<br/>• The CA certificate stored in 384 B chunks with its SHA-256, synced to the modem through `ModemSession::provision_ca_cert` only when it changed.<br/>• Zero token leakage: every log, console reply, report, error and `Debug` prints `<redacted, 68 chars>`; token-like values are refused in every other field.<br/>• Remote mode changes take effect within one interval: the adopted config sizes the same wake's sleep.<br/>• Multi-record power-loss injection over the `config` partition.<br/>**Still open, needs a board:** a captured provisioning session over USB, the latency of a mode switch over cellular, and a Live cadence close to `live_interval_s`. |
| **M6** (this) | **M6 code complete, verified on host + Docker Xtensa; the phase watchdog reset [shown on hardware](../docs/hardware-bench-tests.md); the 72 h soak, the brown-out and OTA rollback demos, and the production flash encryption burn still to do.**<br/>• Two-layer hardware watchdog: TIMG0 MWDT 45 s phase watchdog fed at every progress boundary, RWDT 300 s hard wake ceiling that no wake cycle can feed (`ResetCore`, RTC memory kept), both disabled before deep sleep and before intentional resets.<br/>• Brown-out and watchdog resets classified and counted (`BROWNOUT_RESET`, `WDT_RESET`); every flash structure power-loss tested.<br/>• Dual-slot OTA (`app0`/`app1`/`otadata`) in the ESP-IDF format: `OtaWriter` (image magic, per-sector erase, SHA-256 on the stream and on a full flash read-back) and `OtaDataStore` (activation writing only the inactive copy, `Valid`/`Invalid` confirmation, the update guard); the boot gate confirms a new image only after every self-test of the build passed, the PMU came up and the stores mounted, or rolls it back; 84 `otadata` power-cut replays.<br/>• Streaming HTTPS `GET` (`Modem::http_get_with`, `ModemSession::http_get_stream`) for images of any size.<br/>• Stack high-water mark logged before every sleep.<br/>• `bench-wdt-test` / `bench-ota-rollback-test`; `host-sim` OTA and reset scenarios; a [flash encryption guide](#flash-encryption-production).<br/>**Still open, needs a board:** the 72 h soak (stack headroom, the wake ceiling against real coverage), the wake ceiling, brown-out and rollback demos, confirming the bootloader's rollback support, a backend firmware endpoint to wire `apply_ota_from_modem` into the wake, encrypted flash writes, and the production eFuse burn. |
