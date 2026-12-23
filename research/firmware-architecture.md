# Firmware Architecture Research and Design

Architecture and design rationale for the `internet-of-dogs` collar firmware: the constraints a collar imposes, the decisions behind the firmware stack, transport, and storage, the hardware invariants the code enforces, the wake cycle, and how field failures are contained.

> **Status:** working architecture and design-rationale document for the collar firmware in [`firmware/`](../firmware/README.md). It targets the **LILYGO T-SIM7080G-S3** dev kit first, while keeping the core portable to a future custom PCB ([hardware-research.md](hardware-research.md)).
>
> **Verification:** milestones M0–M3 are code-complete on `main` (`9379c1d`). They are verified by host tests (`cargo test --workspace`), by a live host-to-backend end-to-end run (`host-sim e2e` against the Dockerized [`backend/`](../backend/README.md)), and by a pinned Docker Xtensa cross-compile. **Nothing has run on physical ESP32-S3 silicon or a live cellular network yet.** The M3 hardware bring-up is still open.
>
> **Related documents:**
>
> - [firmware/README.md](../firmware/README.md): how to build, test, and flash, plus the complete pin, register, and partition tables.
> - [ROADMAP.md](../ROADMAP.md): the trust model, open verification gaps, and the remaining milestones.
> - [backend-and-database.md](backend-and-database.md): the server side of the collar protocol.
> - [COMPARISONS.md](COMPARISONS.md): how the battery targets compare with commercial trackers.
>
> **Where the figures come from.** Constants and behavior are read from the code on `main`. Test counts were measured on the host. Live E2E results and image sizes are quoted from [PR #13](https://github.com/lambdaclass/internet-of-dogs/pull/13). Vendor figures are labelled as such. Power and battery-life figures are estimates or targets, not measurements.

## 1. Collar firmware requirements and constraints

A collar runs unattended on a small battery, on an animal that cannot press a reset button, in places radios cannot reach. Each constraint below drives a decision later in this document.

| Constraint | Why it holds on a collar | Firmware consequence | See |
| --- | --- | --- | --- |
| **Multi-week battery goal** | [hardware-research.md](hardware-research.md#4-sensors-pmic-and-two-mode-power-strategy) estimates an average draw of about 2–8 mW, which gives about 1–3 weeks on a 500 mAh LiPo in Normal mode. These figures are datasheet-derived and unmeasured. | GNSS and cellular are off by default. Each wake is one bounded pass and every phase has a timeout. Fixes are batched so that one TLS handshake carries several of them. | §2.2, §4 |
| **Zero physical-reset assumption** | Nobody can press reset or plug in USB once the collar is on the pet. A wedged collar stays wedged until its battery dies. | The firmware never aborts on a recoverable error: the panic-family lints are denied and `run_wake_cycle` cannot fail. Modem recovery escalates. A boot-loop breaker exists, and watchdogs come in M6. | §2.1, §5 |
| **Indoor, canopy, and canyon RF blackouts** | GNSS fails indoors and in urban canyons. Cellular coverage disappears in basements, rural areas, and wherever LTE-M/NB-IoT roaming is not available ([hardware-research.md](hardware-research.md#regional-coverage-caveat-latin-america-vs-useu)). | GNSS and network attach have bounded timeouts. Fixes are stored and forwarded through a flash queue. Upload backoff delays uploads only, never the fix cadence. | §5, rows 2–3 |
| **Arbitrary power loss, including mid-write** | The battery can be pulled, a cellular TX burst can cause a brownout on a weak cell, or the battery can discharge completely. Any of these can happen in the middle of a flash write. | Storage is log-structured and power-loss safe. After a cut at any write or erase, the state must equal either the state before the operation or the state after it. | §2.3 |
| **Deterministic memory, no fragmentation** | The collar runs for months between resets, and an out-of-memory condition in the field cannot be recovered by hand. | No heap and no `alloc`. Every buffer has a size fixed at compile time. The board crate denies `clippy::large_stack_frames`. | §2.1 |
| **Portability across hardware revisions** | H1 may replace LTE-M/NB-IoT with LTE Cat-1 bis, and the H2 custom PCB may use a different MCU or modem (for example the nRF9151 in [hardware-research.md](hardware-research.md#2-connectivity-trade-offs)). | Domain logic and driver logic live in portable crates behind traits. Only the board crate touches registers. | §2.4, §7 |
| **A lost or stolen collar holds secrets** | The bearer token and months of location history are on the device. | The token is redacted from every log and `Debug` output, and it is wiped from the AT command buffer on drop. Provisioning will move to runtime in M5, and flash encryption comes in M6. | §3, §7 |

## 2. Architecture decision records and trade-offs

Each record states the options, the decision, why it won, the known costs, and when it should be revisited.

### 2.1 Embedded Rust stack: `esp-hal` + `esp-rtos` / Embassy, `#![no_std]`

| Option | Runtime and memory model | Boot path on every wake | Compile-time safety | Portability of core logic | Ecosystem |
| --- | --- | --- | --- | --- | --- |
| **Rust `#![no_std]`: `esp-hal` 1.2.3 + `esp-rtos` 0.4.0 + Embassy (chosen)** | One async executor and a single collar task. No heap. Every buffer has a fixed size. | Bare-metal init: esp-hal and the Embassy executor, with no RTOS or IDF components to start. Expected to be short; unmeasured until M4. | `unsafe_code = "forbid"`, panic-family lints denied, typestates for RF exclusivity and protected rails. | The portable crates depend only on the `embedded-*-async` traits and build and test on the host. | Smallest of the three. No `std` networking or TLS, so the firmware uses the modem's AT TLS stack. |
| Rust `std`: `esp-idf-svc` (ESP-IDF + FreeRTOS) | FreeRTOS tasks and a heap. `std` collections allocate, and a failed allocation aborts. | ESP-IDF application start-up (heap, FreeRTOS scheduler, components) on every wake. | Rust safety on top of ESP-IDF C code. Out-of-memory remains a runtime failure. | Possible if logic is kept out of `std`, but nothing enforces it. | Large: `std`, plus the IDF HTTP, MQTT, and mbedTLS components. |
| C/C++: ESP-IDF or Arduino | FreeRTOS and a heap. | Full IDF start-up, plus the Arduino core where used. | Memory safety rests on review and testing. | Only by discipline. | Largest: the vendor examples (LilyGO, XPowersLib), TinyGSM, and the IDF components. |

**Decision:** Rust `#![no_std]` on `esp-hal` + `esp-rtos` with the Embassy executor, with no allocation anywhere in the firmware.

**Why it won:**

- **Simple wake path.** From M4 on, the collar boots once per wake. A bare-metal executor starts only what the wake uses: there is no scheduler, heap, or component start-up. The benefit is expected, not measured; M4 publishes the charge consumed per wake.
- **Deterministic static memory.** No crate links `alloc`, and the firmware's own crates do not use `heapless` collections. Every buffer is a plain array whose size is fixed at compile time, so worst-case RAM is known at link time and nothing can fragment over months. The buffers are:
  - a 512 B AT line buffer;
  - a 128 B UART receive chunk;
  - a 320 B command buffer;
  - the 960 B batch body;
  - a 512 B `"config"` buffer;
  - an 8-fix batch window (`MAX_BATCH_FIXES`).
- **Hardware safety invariants checked at compile time.** GNSS and LTE cannot be active at the same time, DC1 cannot be named, and the GPIO map is checked by `const` assertions (§3.3).
- **Never abort.** `[workspace.lints]` sets `unsafe_code = "forbid"` and denies `clippy::unwrap_used`, `expect_used`, `panic`, `indexing_slicing`, `unreachable`, `todo`, `unimplemented`, and `dbg_macro`, plus `missing_docs`. The board crate also denies `mem_forget` and `large_stack_frames`. The policy was checked once by injecting `unwrap()`, slice indexing, and `unsafe` into scratch copies ([firmware/README.md](../firmware/README.md#robustness-policy)); CI does not repeat that check yet (ROADMAP gap 5, V3).
- **A core that does not depend on the silicon.** `tracker-core`, `sim7080g`, `axp2101`, and `storage` depend only on `embedded-io-async` 0.7, `embedded-hal-async` 1.0, and `embedded-storage-async` 0.4. Embassy and these traits also run on Nordic nRF and STM32 parts, and esp-hal supports the ESP32-C6. A custom PCB built on any of them therefore needs a new board crate, not a rewrite ([hardware-research.md](hardware-research.md#6-candidate-development-kits-phase-2-prototyping)). No second target has been built yet.

**Known trade-offs:**

- **Pinned toolchain.** The board uses `esp-hal` 1.2.3 and `esp-rtos` 0.4.0 on Rust 1.95, the toolchain in `espressif/idf-rust:esp32s3_1.95.0.0`. `esp-hal` 1.3.0 and `esp-rtos` 0.5.0 (released 2026-12-08) need Rust 1.100, which no official `idf-rust` image ships yet, so upgrading waits on Espressif.
- **Smaller ecosystem for higher-level protocols.** There is no `std` TCP, TLS, HTTP, or MQTT client. The firmware relies on the SIM7080G's built-in TLS 1.2 and HTTP stack (`AT+SH*`). The JSON encoder and the `"config"` parser are hand-written and checked against `serde_json` in host tests. The vendor reference code (LilyGO examples, XPowersLib) is Arduino C++, so every register sequence had to be re-derived from it and cited.
- **An Xtensa LLVM backend caveat.** The pinned Rust 1.95 Xtensa backend cannot lower a runtime choice between two float constants: LLVM turns it into a constant-pool load that fails with `Cannot select: XtensaISD::PCREL_WRAPPER`. `sim7080g` avoids the pattern in two places. `gnss::decimal` takes its digit count as a const generic, and the JSON number writer rounds `abs()` instead of adding a sign-dependent ±0.5. Host builds never hit this, so only the Docker Xtensa build catches a regression, and that build is not in CI yet (ROADMAP gap 3, V1).
- **Accepted `unsafe` in one macro.** The `#[esp_rtos::main]` expansion contains `unsafe`. It is accepted because rustc does not report `unsafe_code` for code generated by external macros. The board's own code cannot use `unsafe`.
- **Blocking flash erases.** `esp-storage` calls the ROM flash routines, so an erase blocks the executor for tens of milliseconds. This is acceptable because the collar runs a single task.

### 2.2 Device-to-backend transport: HTTPS (TLS 1.2) + JSON over the SIM7080G `AT+SH*` stack

| Option | Session model | Downlink (backend to collar) | Backend impact | Fit with a GNSS/LTE-sharing, deep-sleeping collar |
| --- | --- | --- | --- | --- |
| **HTTPS (TLS 1.2) + JSON, `POST /api/v1/telemetry/batch` (chosen)** | Stateless: one request per batch, and the response carries the downlink. | A `"config"` member piggybacked on every `201` and `409` response. | Uses the existing HTTP endpoints and the same token check as the rest of collar ingestion. No new service. | The connection exists only inside the cellular phase of a wake, so nothing has to stay alive across GNSS or sleep. |
| MQTT over TLS | A persistent broker session: CONNECT, keep-alive pings, subscriptions. | The broker pushes to a subscribed topic, but only while the collar is connected. | Needs a broker, a bridge into the backend's ingest path, and a second authentication model. | The session drops at every GNSS window and every sleep. Each wake pays for TCP, TLS, and MQTT CONNECT, and receives queued or retained messages only after reconnecting. |
| CoAP over DTLS (+ CBOR) | UDP request and response with compact headers. | A piggybacked response, or CoAP Observe. | Needs a UDP listener, DTLS, and a CBOR codec on the backend. | Fewer bytes on air and no TCP. NAT bindings expire during sleep, so server push does not survive a sleep either. |

**Decision:** HTTPS with TLS 1.2 and JSON, sent through the modem's own HTTP client (`AT+SH*`). Collars use only `POST /api/v1/telemetry/batch` with `Authorization: Bearer ptk_<64 lowercase hex>`.

**The deciding hardware interaction.** The SIM7080G has one RF front end shared by GNSS and LTE-M/NB-IoT. LilyGO's README says it "cannot connect to cellular network and GPS positioning at the same time". Between wakes, the collar sleeps. A wake is therefore strictly GNSS first, then cellular, then off.

MQTT's two advantages, a long-lived session and server push, both need a connection that stays up. This modem cannot keep one up through a GNSS fix, and a sleeping collar does not keep one up between wakes. Each wake would reconnect (TCP, TLS, MQTT CONNECT) before receiving anything. That is the same latency as a configuration piggybacked on the upload response, plus a broker to run.

**Remote configuration without a broker.** Every `201` (stored) and `409` (all duplicates) answer to a batch upload carries a top-level `"config"` member: the device's current `DeviceConfig`. The firmware adopts it only if it passes three checks:

- it is valid;
- it is addressed to this device;
- its `config_version` is strictly newer than the running one.

An adopted configuration is persisted through `ConfigStore` before the collar sleeps. This gives the owner remote mode switching (Normal, Live, Eco) and interval and timeout tuning with one protocol.

The cost is latency. An update arrives with the next successful upload and takes effect from the following wake, so a `PATCH` can wait up to two sleep intervals of the previous mode, plus any active upload backoff. M5 measures the latency from a `PATCH` to the first Live-cadence fix over cellular.

**Constraints of the SIM7080G HTTP stack and how the code meets them:**

| Constraint | Code |
| --- | --- |
| `AT+SHCONF="BODYLEN"` and `AT+SHBOD` accept at most **1024 B** of request body (`MAX_HTTP_BODY_BYTES`). | Batches are built to `SAFE_BATCH_BODY_BYTES = 960`, a 64 B margin enforced by a `const` assertion. The envelope names `device_id` once (`{"device_id":"<uuid>","points":[...]}`) and packs as many fixes as fit: at least 4 worst-case points, about 5 typical full GNSS fixes, at most 11 minimal ones. Several fixes therefore share one TLS handshake. |
| `AT+SHCONF="HEADERLEN"` allows at most 350 B of headers. | URL, path, token, and certificate name are length- and character-checked before any I/O. |
| `AT+SHREQ="<path>",<type>` selects the method with a number: `1` = GET, `2` = PUT, `3` = POST. | `HttpMethod::Post.shreq_code()` sends `3`. The modem answers `+SHREQ: "POST",<status>,<len>`. |
| The response must be read back with `AT+SHREAD=<offset>,<len>`, and a `201` batch answer is routinely several KiB (every stored row, geofence status, and alerts are echoed before `"config"`). | 512 B reads are streamed through a 128 B receive buffer into a `BodySink`. At most 16 KiB are scanned (`MAX_RESPONSE_SCAN_BYTES`). `ConfigExtractor`, a JSON lexical state machine, copies only the root-level `"config"` into a 512 B buffer and ignores `"config"` inside echoed rows or alert text. RAM stays bounded whatever the response size. |

**Known trade-offs:**

- **One TLS connection per request.** `AT+SHDISC` runs before and after every request, so draining a backlog costs up to `max_batches_per_wake` (default 8) handshakes in one wake. JSON adds bytes per fix compared with CBOR. Data volume per month is unmeasured; [COMPARISONS.md](COMPARISONS.md#assumptions) flags it as an assumption.
- **TLS lives in the modem.** Certificate validation depends on the SIM7080G firmware's TLS 1.2 implementation and on a CA certificate stored in the modem's file system. The driver has `provision_ca_cert`, but the board does not call it yet (M5).
- **No server push.** Live mode starts only after the next upload, as described above.
- **The contract is duplicated by hand.** The Rust firmware and the backend each define the wire format. M3 aligned the batch envelope and verified it end to end on the host, but nothing shared stops future drift (ROADMAP gap 2, milestone V2).

**When to revisit:**

- M4 or H1 measurements show that TLS handshakes or bytes per wake dominate the energy or data budget. A compact binary or CBOR payload over CoAP/DTLS, or a gateway, is the candidate ([backend-and-database.md](backend-and-database.md#5-scaling-path-and-open-backend-questions)).
- H1 selects LTE Cat-1 bis, or H2 selects a modem with a different IP stack, so the AT-level HTTP client has to be replaced anyway.
- A LoRaWAN variant is pursued ([hardware-research.md](hardware-research.md#2-connectivity-trade-offs)). LoRaWAN uplinks carry at most a few hundred bytes, and far less at long-range data rates, so JSON over HTTPS cannot work there.
- V2's `protocol/` specification and golden vectors would make any transport change a contained change on both sides.

### 2.3 Offline persistence: internal SPI NOR flash with `sequential-storage`, not microSD

| Option | Power | Mechanical | Behavior on sudden power loss | Capacity |
| --- | --- | --- | --- | --- |
| **Internal 16 MiB SPI NOR, `sequential-storage` 8 on dedicated partitions (chosen)** | No extra rail; the flash is already powered for code. | Inside the ESP32-S3 module; no connector. | Log-structured, with per-item CRC and a page state machine. After a cut at any write or erase, the state equals the state before or after the operation; checked by simulation. | `telemetry` 1 MiB (about 26,000 typical fixes, roughly three months at one fix per 5 min) and `config` 64 KiB. About 8.9 MiB is unallocated. |
| microSD (FAT) on ALDO3 | An extra rail, plus the card controller's own current whenever powered. | Spring-contact socket, exposed to collar shock, vibration, moisture, and corrosion. | FAT metadata (allocation table, directory entries) is not updated atomically, and the card's controller can lose or corrupt data when power drops. | Gigabytes, far beyond need. |

**Decision:** keep microSD unpowered (`init_t_sim7080g_s3` switches ALDO3 off at every boot). Store telemetry and configuration in the internal NOR flash with `sequential-storage` 8.0.2, on the `telemetry` and `config` partitions of [`partitions.csv`](../firmware/boards/lilygo-t-sim7080g-s3/partitions.csv). Those partitions sit next to two 3 MiB OTA slots (`app0`, `app1`).

**Why microSD stays off:**

- **Power:** it adds a powered rail and a card controller to every wake.
- **Mechanical reliability:** a spring socket on a collar is a contact-reliability risk.
- **Corruption under brownout:** a weak cell can sag during a cellular TX burst, which is exactly when FAT and the card's controller are most likely to be mid-update.
- **Capacity is not the bottleneck:** 1 MiB of NOR already holds months of fixes.

**Why NOR with `sequential-storage` won:**

- **Drop-oldest FIFO that keeps the newest positions.** `TelemetryQueue` runs on `sequential-storage`'s `QueueStorage`. When the region is full it evicts the oldest fixes and reports the exact count (`RtcState::dropped_queue_full`). After weeks offline, the collar still holds the most recent positions, which are the ones that matter for finding a pet.
- **Self-healing.** Records that no longer decode are removed instead of blocking the queue. If `sequential-storage` reports corruption it cannot repair, the region is erased and the event counted (`QueueStats::formats`): the collar loses its buffer but keeps working.
- **Key-value configuration.** `ConfigStore` runs on `MapStorage`, and a loaded configuration must pass `DeviceConfig::validate()`.
- **Cyclic wear leveling.** Writes go sequentially around the ring, so each 4 KiB sector is erased about once per lap.
- **Integrity at two levels:**
  - `sequential-storage` keeps a per-item CRC.
  - Each record has a 6 B header (magic `PT`, format version, kind, length). The decoders reject trailing bytes, reserved flag bits, and out-of-range values, and never panic (property-tested).
  - The storage cache is disabled, so no RAM state can disagree with the flash after a reset.
- **Power-loss safety is tested.** `SimNorFlash` models 4 KiB sectors, 4-byte writes, and NOR's AND-only write semantics. `storage/tests/power_loss.rs` cuts power at each of the 2,234 writes and erases of a 690-operation workload, in three tear modes: 6,702 crash replays, run once with 1-byte and once with 4-byte read granularity.
- **Coexists with OTA and reflashing.** A normal `espflash` flash writes `app0` and leaves `config` and `telemetry` untouched.

**Known trade-offs:**

- **Real flash behavior is unverified.** Nobody knows yet whether `SimNorFlash` matches the real ESP32-S3 SPI flash under power loss. M3's hardware half requires at least 20 physical power cuts during flash writes.
- **Erases block the executor** for tens of milliseconds (§2.1).
- **Plaintext storage.** Queued positions and the stored configuration are not encrypted until flash encryption lands (M6).
- **More flash reads.** With the cache disabled, each operation reads more from flash. The energy cost is unmeasured.

### 2.4 Host-first modular workspace and Dockerized Xtensa toolchain

| Crate | Kind | Role |
| --- | --- | --- |
| `crates/tracker-core` | `#![no_std]` lib | Wake-cycle controller, `DeviceConfig`, battery hysteresis, backoff, stationary policy, CRC32 `RtcState`, and the five port traits |
| `crates/sim7080g` | `#![no_std]` lib | AT/URC engine, the `Modem` typestate, GNSS, LTE-M/NB-IoT attach, HTTPS, the JSON encoders, the `"config"` extractor, `ModemSession`, and `SimModem` (feature `sim`) |
| `crates/axp2101` | `#![no_std]` lib | Guarded AXP2101 driver, the board bring-up, and `SimPmu` (feature `sim`) |
| `crates/storage` | `#![no_std]` lib | `TelemetryQueue`, `ConfigStore`, record codecs, and `SimNorFlash` |
| `crates/collar-app` | `#![no_std]` lib | The collar application over small platform traits: one wake and the warm Live chain, provisioning, CA sync, OTA install, RTC bookkeeping, and the self-tests |
| `tools/host-sim` | `std` bin + lib | Multi-wake fault scenario, driver runs, partition-table checks, and `e2e` against the real backend or an in-process mock |
| `boards/lilygo-t-sim7080g-s3` | `#![no_std]` bin, separate Cargo workspace | The only crate that touches ESP32-S3 peripherals: pin map, power rails, flash partitions, modem lines, watchdogs, deep sleep, and the boot sequence. Xtensa only. |

**Decision:**

- The five portable crates and `host-sim` form the host workspace (`cargo test --workspace`).
- The board crate is a separate workspace that builds only for `xtensa-esp32s3-none-elf`, inside `espressif/idf-rust:esp32s3_1.95.0.0` pinned by digest.
- `espflash` runs on the host, and only for USB flashing.

**Why it won:**

- **Everything except register access runs on a laptop.** The whole suite runs in seconds without hardware (361 tests and doctests at `9379c1d`, measured).
- **The simulators inject faults hardware cannot reproduce on demand.** `SimNorFlash` cuts power at exactly the n-th write. `SimModem` provides hung firmware, `+CME ERROR`, URC interleaving, and a PDP context dropped mid-request. `SimPmu` flags any write that touches DC1.
- **The board workspace is kept separate,** so the Xtensa target, `esp-hal`, and its lockfile stay out of the host build.
- **The Docker build is reproducible.** It installs nothing on the host and runs natively on Apple Silicon. It runs `clippy -D warnings`, a `--release --locked` build that fails on any warning, an `espflash save-image` check that the image fits in `app0`, and a report with SHA-256 hashes.
- **Flashing stays on the host** because Docker on macOS cannot reach USB serial devices.

**Known trade-offs:**

- **The Xtensa build is not in CI.** The board crate is only `rustfmt`-checked there, and image sizes come from local builds (ROADMAP gap 3, V1).
- **Toolchain mismatch.** Host CI uses the latest stable Rust while the crates declare `rust-version = "1.95"` (gap 4).
- **Simulator fidelity is unconfirmed.** The simulators encode our reading of datasheets and vendor code. Only hardware confirms them (M3 hardware half).
- **Two lockfiles to keep in sync.** A provisioned image must be built with `docker run -e …`, not `build-esp32s3.sh`, so that the bearer token stays out of the Docker image history ([firmware/README.md](../firmware/README.md#build-time-fallback)).

## 3. Verified hardware profile and safety invariants (LILYGO T-SIM7080G-S3)

Pin and rail data come from the vendor repository [`Xinyuan-LilyGO/LilyGo-T-SIM7080G`](https://github.com/Xinyuan-LilyGO/LilyGo-T-SIM7080G): the README tips and the `LILYGO_ESP32S3_CAM_SIM7080G` block of `examples/*/utilities.h`. Register details come from the vendor PMU library [`lewisxhe/XPowersLib`](https://github.com/lewisxhe/XPowersLib). The complete tables are in [firmware/README.md](../firmware/README.md#hardware-lilygo-t-sim7080g-s3) (pinout, power domains, flash layout), and the authoritative copy is `boards/lilygo-t-sim7080g-s3/src/board.rs`. This section lists only the invariants the architecture depends on.

### 3.1 Critical pins and rails

| Subsystem | Pins / rail | Setting | Invariant and reason |
| --- | --- | --- | --- |
| ESP32-S3 core | AXP2101 **DC1** | 3.3 V | **Never modify or disable.** The vendor README says not to adjust DC1 in software. DC1 has no variant in `ControllableRail`, and its voltage register `0x82` has no `Register` variant. |
| ESP32-S3 module | ESP32-S3-WROOM-1-N16R8: 16 MiB quad SPI flash, 8 MiB octal PSRAM | n/a | GPIO 26–34 (in-package flash/PSRAM bus) and 35–37 (octal PSRAM) are reserved. GPIO 19–20 are USB-Serial-JTAG (flashing and logs). `board.rs` rejects all of them at compile time. |
| AXP2101 PMU | I2C `0x34`: SDA 15, SCL 7, IRQ 6 (active low) | n/a | **Disable TS-pin (NTC) measurement at every boot.** The board has no NTC, and the charger refuses to charge until TS detection is off (vendor README tip 3). The battery voltage is a 13-bit ADC value read like XPowersLib's `readRegisterH5L8`: `((0x34 & 0x1F) << 8) \| 0x35`, in mV. |
| UART level shifter | **BLDO1** | 1800 mV | **Locked on.** The vendor README warns that ESP32-S3 and SIM7080G cannot communicate if BLDO1 is off. BLDO1 feeds the SIM7080G (1.8 V I/O) side of the shifter: a real board reads `0x96 = 0x0d` (1800 mV), a value no firmware here writes ([hardware-modem-diagnostic.md](../docs/hardware-modem-diagnostic.md)); this table said 3300 mV until that readback. The driver refuses, before any I2C traffic, to disable BLDO1 or set it to any voltage but 1800 mV. See below for gating during sleep. |
| SIM7080G | UART RX 4 / TX 5 (115200 baud), PWRKEY 41, DTR 42, RI 3; supply **DC3** | 3000 mV (window 2700–3400 mV, 100 mV grid) | DC3 is off at boot, with its voltage already set, and is on only during a modem session. `Dc3VoltageMv` rejects values outside the window or off the grid. PWRKEY goes through an inverting transistor, so asserting it drives GPIO41 high. DTR is held low during a session so the modem UART never sleeps. RI (a strapping pin) becomes a wake source in M4. |
| Active GNSS antenna | **BLDO2** | 3300 mV | On only during the GNSS window. `start_gnss` switches it on once `AT+CFUN=0` has taken the RF front end away from LTE, and `stop_gnss` sends `AT+CGNSPWR=0` and then cuts it. If a modem power-off cannot be confirmed, the board loop cuts DC3 and BLDO2 directly. |
| microSD | CMD 39, CLK 38, DATA 40; **ALDO3** | off | Unused. ALDO3 is switched off at every boot (§2.3). |
| User button | GPIO 0 (BOOT, active low, strapping pin) | n/a | Read in bench mode; becomes a wake source in M4. |
| Motion sensing | none on the board | n/a | There is no IMU. When no camera is fitted, camera-connector data pins GPIO 13 (D6) and GPIO 21 (D5) are free, and LilyGO's README uses them as its I2C example (SDA 13, SCL 21). They are the candidate bus for an external accelerometer (§7). |

**BLDO1 during deep sleep.** LilyGO's `MinimalDeepSleepExample` keeps BLDO1 **on** through deep sleep. It disables BLDO1 along with the unused channels, immediately re-enables it, and cuts only DC3 and BLDO2 before sleeping. Whether gating BLDO1 while the modem is fully unpowered saves measurable current is an open M4 question. Answering it would require a deliberate change to the `axp2101` guard, which today refuses to disable BLDO1 at all.

### 3.2 Physical constraints of the SIM7080G

- **One RF front end.** GNSS and LTE cannot run at the same time (vendor README tip 1). The typestate (§3.3) and the GNSS-then-cellular wake order (§4) follow from this. The modem boots with cellular RF on (`+CFUN: 1`), so `start_gnss` sends `AT+CFUN=0` before powering GNSS, and `attach_cellular` sends `AT+CFUN=1` before checking the SIM. With cellular RF left on, a real SIM7080G gave no usable fix in ten outdoor GNSS windows.
- **LTE Cat-M1 and NB-IoT only.** There is no 2G, 3G, or standard LTE (Cat-1/Cat-4) fallback. The driver selects LTE only (`AT+CNMP=38`) and Cat-M, NB-IoT, or both (`AT+CMNB`). LTE-M/NB-IoT roaming in Latin America is fragmented ([hardware-research.md](hardware-research.md#regional-coverage-caveat-latin-america-vs-useu)); H1 measures it, and Cat-1 bis is the fallback.
- **A small HTTP stack.** Request bodies are capped at 1024 B by `AT+SHBOD`, headers at 350 B, POST is method code `3` in `AT+SHREQ`, and the response is read back in chunks with `AT+SHREAD` (§2.2).
- **About 360 µA deep-sleep current, a vendor reference.**
  - **Source:** LilyGO's README reports an average of about 360 µA for `MinimalDeepSleepExample` (DC3 and BLDO2 off, BLDO1 on). It does not state its test conditions further. **This project has not measured it**; M4 does.
  - **What it implies:** at a nominal 3.7 V, 360 µA is about 1.3 mW, or about 8.6 mAh per day. That is above the < 0.5 mW sleep figure assumed in [hardware-research.md](hardware-research.md#4-sensors-pmic-and-two-mode-power-strategy).
  - **Consequence:** power figures measured on the dev kit will not carry over directly to the rev 1 battery-life estimate.

### 3.3 Compile-time and structural safety guards

**RF exclusivity typestate (`sim7080g::Modem<T, C, S>`).** GNSS and cellular are reachable only from `Idle`, so a program that attaches to the network while GNSS runs, or starts GNSS during a data session, does not compile.

```mermaid
stateDiagram-v2
    [*] --> PoweredOff
    PoweredOff --> Idle: power_on
    Idle --> GnssActive: start_gnss (AT+CFUN=0, BLDO2 on)
    GnssActive --> Idle: stop_gnss (BLDO2 off)
    Idle --> CellularActive: attach_cellular (AT+CFUN=1)
    CellularActive --> Idle: detach_cellular
    Idle --> PoweredOff: power_off
```

- **Ownership-preserving transitions.** Every transition is async and fallible. A failure returns `TransitionError { modem, error }`, so the UART and control lines are never lost and the modem is left in a defined state:
  - a failed `power_on` leaves it `PoweredOff` with all rails cut;
  - a failed `start_gnss` leaves it `Idle` with the antenna off;
  - a failed `attach_cellular` leaves it `Idle`.
- **Escalating recovery from any state.** `recover_to_idle` and `force_power_off` reach a safe state from wherever the modem is.
- **Four `compile_fail` doctests guard the rule:**
  - Two are in `lib.rs`: no `attach_cellular` on `GnssActive`, and no `start_gnss` on `CellularActive` (`E0599`).
  - Two were added in M3 in `session.rs`: a `ModemSlot` variant cannot hold a modem in another state (`E0308`), and a modem taken out of the `Cellular` variant cannot start GNSS (`E0599`).

**`ModemSession`.** `run_wake_cycle` borrows its GNSS port and its uplink port at the same time, but both are the same modem. The modem therefore lives in a `RefCell<ModemSlot>` with one variant per typestate:

- The slot is accessed only through `try_borrow_mut`, and never across an `.await`.
- A future dropped half-way leaves the slot `InUse`, and later calls report `Unavailable` instead of touching a modem whose state is unknown.
- A failed transition falls back to `recover_to_idle`. If that also fails, the modem is parked powered off.

**`axp2101` write guard.**

- **What it can address:** DC1 is absent from both `ControllableRail` and `Register`, and every write goes through one private read-modify-write path.
- **What that path refuses:** an `0x80` value whose DC1 enable bit differs from the value just read, and any attempt to disable BLDO1. The BLDO1 check runs before any I2C traffic.
- **What it preserves:** it skips writes that would change nothing and keeps reserved bits.
- **Bring-up:** the chip ID is checked before the first write.
- **Tests:** a property test runs random operation sequences on random register files and checks that DC1 never changes, `0x82` is never written, and BLDO1 is never disabled.

**`board.rs` and boot order.**

- **Compile-time checks:** `const` assertions reject a GPIO that does not exist, a GPIO assigned twice, or a reserved GPIO. They also require that every rail has a role, that the level-shifter rail is protected, and that the modem voltage is 3000 mV.
- **Boot-time check:** `main.rs` verifies that the peripherals it claims match the map.
- **Bring-up order:** the PMU bring-up, including the TS-pin disable, runs before anything touches the modem. If it fails or exceeds 500 ms, the image stays in bench mode with the radio off.

**Workspace lint policy.** `unsafe_code = "forbid"` and the panic family are denied (§2.1), and clippy runs with `-D warnings` on both the host workspace and the Xtensa build.

## 4. Deterministic wake-cycle architecture and operating profiles

`tracker_core::run_wake_cycle` runs once per wake over five ports: `PositionSource`, `TelemetryUplink`, `TelemetryQueuePort`, `BatteryReader`, and `WakeClock`. It never returns an error: every port failure is recorded in the returned `WakeSummary` and handled in place.

The board loop wraps it. After each cycle, the loop powers the modem off, persists any adopted configuration, and sleeps for `WakeSummary::next_sleep_s`. Until M4, that sleep is an `embassy_time` timer, not deep sleep.

```mermaid
stateDiagram-v2
    [*] --> BootInit
    BootInit --> BootLoopGuard: boot_count + 1, RtcState loaded (CRC32)
    BootLoopGuard --> DeepSleep: 3 or more panics within 120 s, sleep 900 s, no port touched
    BootLoopGuard --> BatteryCheck: otherwise
    BatteryCheck --> GnssPhase: Normal or Low tier
    BatteryCheck --> GnssPhase: entering Critical, one last-gasp fix
    BatteryCheck --> CellularDecision: still Critical, GNSS skipped
    GnssPhase --> QueueWrite: 2 consecutive qualifying fixes
    GnssPhase --> CellularDecision: no fix in 75 s warm or 90 s cold
    QueueWrite --> CellularDecision: fix durably queued
    CellularDecision --> CellularPhase: backoff expired and queue not empty
    CellularDecision --> ModemOff: backoff active or queue empty
    CellularPhase --> FlushQueue: attached over LTE-M or NB-IoT
    CellularPhase --> RecordBackoff: attach or transport failure
    FlushQueue --> ParseDownlink: 2xx or 409, pop fixes_sent
    FlushQueue --> FlushQueue: 400, isolate and drop the malformed fix
    FlushQueue --> RecordBackoff: 401 403 404 410, or 5xx 429 no status
    ParseDownlink --> FlushQueue: fixes left and request budget left
    ParseDownlink --> ModemOff: drained or budget spent
    RecordBackoff --> ModemOff
    ModemOff --> DeepSleep: Normal, Live or Eco interval
    ModemOff --> CriticalSleep: Critical tier, 3600 s or longer backoff
    DeepSleep --> [*]
    CriticalSleep --> [*]
```

Notes on the diagram:

- **Modem power.** `GnssPhase` powers the modem on if needed, starts GNSS, stops it, and parks the modem `Idle`. `CellularPhase` attaches on the first upload request. `ModemOff` is the board's `ModemSession::power_off`, which falls back to cutting DC3 and BLDO2 directly.
- **Configuration.** `ParseDownlink` checks the candidate configuration of every response that carries one. The board persists an accepted configuration to `ConfigStore` between `ModemOff` and sleep.
- **Sleep.** Until M4, `DeepSleep` and `CriticalSleep` are timers, and the next wake is the next loop iteration, not a reboot.

### 4.1 `RtcState` and the boot-loop breaker

**What `RtcState` holds.** `RtcState` is 59 B, protected by the magic `PTRT`, a version byte, and an IEEE CRC32. Any mismatch falls back to the defaults. Every one of the 472 possible single-bit flips is detected (property-tested). It carries:

- the boot count;
- the panic window (count, start time, last panic code);
- the last battery tier;
- the upload backoff;
- the last anchor fix and the stationary streak;
- the last known UTC and the monotonic clock;
- counters for queue evictions, malformed drops, and modem hard resets.

**Where it lives.** From M4, `RtcState` lives in RTC memory (the ESP32-S3's RTC slow RAM). There it survives deep sleep, panics, and watchdog and brownout resets, but not a power cycle. Until then, the provisioned board loop keeps it in ordinary RAM, where it resets with the chip. `host-sim` already round-trips it through an RTC-memory byte image on every wake.

**Boot-loop breaker.** If 3 or more panics fell within 120 s, the wake sleeps 900 s without touching any port, not even the PMU. On a collar this prevents a crash loop from draining the battery or hammering the network. The logic is tested on the host. On hardware it becomes active only with M4's panic-reason capture into RTC memory.

### 4.2 Operating profiles

The owner selects a tracking mode (Normal, Live, or Eco) through the backend, and it arrives on the downlink. Battery protection then applies on top (`effective_mode`) and can only lower the energy budget: the Low tier turns Live into Normal, and the Critical tier forces Eco.

| Profile | Entered when | Cadence (defaults, valid range) | GNSS | Uploads |
| --- | --- | --- | --- | --- |
| **Normal** (default) | `tracking_mode = normal` | 300 s (60–3600). **Stationary backoff:** from the second consecutive fix within `stationary_radius_m` (25 m) of the anchor, the interval doubles (`normal × 2^(streak−1)`) up to `stationary_max_interval_s` (1800 s); movement resets it. | Every wake; 75 s warm / 90 s cold timeout | Up to `max_batches_per_wake` (8) requests once the backoff has expired |
| **Live / lost pet** | The owner `PATCH`es `live`, and the collar adopts it from the downlink | 30 s (15–300) | Every wake | As Normal |
| **Eco** | The owner `PATCH`es `eco`, or the Critical tier forces it | 900 s (300–7200) | Every wake | As Normal |
| **Low battery tier** | Enter at ≤ 20 %, leave at ≥ 25 % (hysteresis) | Live is demoted to Normal; Normal and Eco are unchanged | As the effective mode | As the effective mode |
| **Critical battery tier** | Enter at ≤ 10 %; leave for Low at ≥ 15 %, for Normal at ≥ 25 % | 3600 s, or longer if the upload backoff needs it | Skipped, except **one last-gasp fix on the wake that enters the tier** | At most **one** request per wake |

More rules that apply to every profile:

- **External power** always means the Normal tier.
- **Sleep bounds:** every sleep is clamped to 15–7200 s.
- **Why the last-gasp fix exists:** it carries `battery_pct <= 10` and the last position, which the backend needs to raise its `critical_battery` alert. Without it, the owner would never learn that the collar is about to die.
- **Distance without `libm`:** the stationary check uses an equirectangular approximation with a polynomial cosine and an integer square root. It needs no `libm`, cannot produce NaN, and stays within 1 m + 0.1 % of haversine for |latitude| < 60° and distances up to 2 km (property-tested).

### 4.3 Upload accounting and configuration adoption

**Partial batches.** The cycle reads up to 8 fixes, but the encoder may fit fewer into 960 B. `UplinkResponse::fixes_sent` reports how many the request actually carried. Only those are popped; the rest go in the next request.

**Status classification:**

| Backend answer | `UploadOutcome` | Action |
| --- | --- | --- |
| `2xx` | `Accepted` | Pop the batch, reset the backoff. |
| `409` | `DuplicateAccepted` | Same as `Accepted`: an idempotent re-upload after a lost acknowledgement. |
| `400`, `413`, `415`, `422` | `MalformedRejected` | Retry the batch one fix at a time to find the offender; drop only that fix and count it. No backoff. |
| `401`, `403`, `404`, `410` | `AuthOrDeviceRejected` | Keep the data; back off 3600 s (±15 %). |
| anything else, or no status | `TransientFailure` | Keep the data; exponential backoff. |

**Monotonic configuration adoption.** `DeviceConfig::check_update` accepts a candidate only if it is valid, carries this device's `device_id`, and has a strictly newer `config_version`. An echo of the running version is ignored, and any other rejection is counted in `WakeSummary::config_updates_rejected`.

The board persists an accepted update with `ConfigStore::save` before it sleeps. If the save fails, the error is logged and the collar recovers on its own, because the backend repeats the configuration in every response. A stored configuration that fails validation is replaced by the defaults for that wake.

## 5. Failure modes and mitigations matrix

Status legend:

- **Host-verified (M0–M3):** implemented on `main` and exercised by host tests, simulators, or `host-sim e2e`. Never exercised on hardware.
- **Planned (Mx):** not implemented yet.

| # | Failure mode | Detection | Mitigation | Status |
| --- | --- | --- | --- | --- |
| 1 | **Hung SIM7080G or unresponsive UART** | Per-command deadlines. Overlong lines are discarded, and the engine resyncs on the next command so a late `OK` is never taken as the next answer. | `recover_to_idle` escalates: soft AT (3 probes, reconfigure, normalize RF), then a PWRKEY toggle, then a hard power cycle (DC3 off for 2 s, cold boot). A hard reset is counted in `RtcState::modem_hard_resets`. If recovery fails, the modem is parked powered off and the upload counts as a transport failure, which triggers backoff and sleep. The board cuts DC3 and BLDO2 directly if power-off cannot be confirmed. | **Host-verified:** `SimModem` hangs (until PWRKEY, until a power cycle, forever), per-command `ERROR` or silence, and boot garbage. Real AT timings: M3 hardware. |
| 2 | **No cellular coverage, indoors** | `AT+CEREG?` polled every 2 s for up to 180 s; a denied registration fails at once. PDP activation waits up to 30 s. | The fix is already in NOR flash. Upload backoff follows `120 s × 2^(n−1)`, capped at 1800 s, with ±15 % jitter derived deterministically from the boot count. It is never 0 and cannot overflow (property-tested). It delays uploads only; fixes continue at the normal cadence. | **Host-verified:** slow registration in `SimModem`, the outage in the `host-sim` scenario, and two no-coverage wakes in `host-sim e2e`. Real attach and roaming: M3 hardware, H1. |
| 3 | **No GNSS fix, indoors** | 75 s warm / 90 s cold timeout (the warm default was 45 s until the [field walk](../docs/hardware-field-walk.md)). A fix needs 2 consecutive reports, each with HDOP ≤ 3.5, accuracy ≤ 50 m, and at least 4 satellites. | `stop_gnss` sends `AT+CGNSPWR=0` and cuts BLDO2 at once. The wake continues and still flushes older queued fixes. | **Host-verified** (fix gates, timeouts, controller tests). TTFF distributions: H1. |
| 4 | **Link drops right after the backend commits a `POST`** | The response is lost (timeout, `504`, or no status). | At-least-once delivery: fixes stay queued until acknowledged. The retry gets `409 Conflict` from `PRIMARY KEY (device_id, recorded_at)`, which the firmware treats as an acknowledgement (`DuplicateAccepted`). Partial duplicates return `201` with counts. | **Host-verified:** the `host-sim` scenario's lost `504`, and in `host-sim e2e` an injected lost `201` followed by a real backend `409`. Not model-checked (V5). |
| 5 | **Malformed payload (`400`), or auth/not found (`401`, `403`, `404`)** | Status classification (§4.3). | `400`, `413`, `415`, `422`: a multi-fix batch is retried one fix at a time, and only the rejected fix is dropped and counted in `dropped_malformed`. Nothing blocks the head of the queue, and no backoff applies. `401`, `403`, `404`, `410`: queued fixes are kept, and uploads back off for 3600 s (±15 %). | **Host-verified:** the `host-sim` scenario drops a week-rollover fix after a `400`. `host-sim e2e` rotates the token, gets `403`, backs off 1 h, re-provisions, and drains the buffered fixes. |
| 6 | **Invalid clock or timestamp** | `+CGNSINF` UTC is converted from the civil date and time, and dates before 2026-01-01 (GPS week rollover, epoch resets) are rejected. | A rejected report produces no fix, so nothing is queued or sent. If a bad timestamp reaches the backend anyway, it answers `400` and row 5 applies. | **Host-verified** (parser and civil-time tests, the scenario's `400` drop). |
| 7 | **Low or critical battery, deep discharge** | AXP2101 fuel-gauge percentage with tier hysteresis. A failed read keeps the previous tier. | Three tiers with hysteresis (§4.2). On entering Critical: one last-gasp fix, at most one upload, then 3600 s sleeps until the level recovers to 15 % or external power is connected (external power always means the Normal tier). The backend raises `low_battery` and `critical_battery`. | **Host-verified:** the `host-sim` scenario, and `host-sim e2e` checks both alerts with `GET /alerts`. Fuel-gauge accuracy on a real cell: unverified (needs hardware). Brownout behavior: M6. |
| 8 | **Software hang or panic in the field** | Panic count in the CRC32 `RtcState`. | The boot-loop breaker sleeps 900 s, touching nothing, after 3 or more panics within 120 s. | **Host-verified** (controller logic). Panic-reason capture in RTC memory: **planned (M4)**. Watchdogs (ESP32-S3 TWDT/RWDT) and brownout handling: **planned (M6)**. |
| 9 | **Parasitic current during sleep** | n/a until measured. | After every wake the modem is powered off (`AT+CPOWD=1`; rails are cut even without `NORMAL POWER DOWN`), with a direct DC3 and BLDO2 cut as a fallback. ALDO3 is off from boot. | **Implemented (M3)** for the awake loop. Real deep sleep, cutting BLDO2, DC3, and ALDO3 and isolating the UART and control GPIOs before esp-hal's `Rtc::sleep_deep`, evaluating BLDO1 gating (§3.1), and the current measurement: **planned (M4)**. |
| 10 | **A request exceeds the 1024 B `AT+SHBOD` limit** | The batch encoder counts bytes exactly and never writes past 960 B. `http_post_json_with` rejects anything over `MAX_HTTP_BODY_BYTES` (1024 B) before any I/O. | Batches are capped at `SAFE_BATCH_BODY_BYTES = 960` (a `const` assertion keeps it below 1024). The encoder reports how many fixes it packed, and the rest go in the next request. | **Host-verified:** `proptest` (`batches_are_valid_maximal_and_within_budget`) checks size, validity, and maximality. Real modem acceptance of 960 B bodies: M3 hardware. |

## 6. Four-tier verification strategy and remaining hardware gates

Until a board and SIM are in hand, four tiers of verification stand in for hardware. The measured figures are at `9379c1d`.

1. **Host unit tests and property suites.** `cargo test --workspace --locked` runs 353 tests and 8 doctests: 361 passed, 0 failed, measured with rustc 1.99.1. The doctests include the 4 `compile_fail` RF-exclusivity checks. 45 of the tests are `proptest` suites (19 `tracker-core`, 18 `sim7080g`, 7 `storage`, 1 `axp2101`). CI runs them in the `firmware-host` job through [`check-host.sh`](../firmware/scripts/check-host.sh), together with `clippy -D warnings` and `rustfmt`.
2. **Fault injection.**
   - `SimNorFlash`: 6,702 power-loss crash replays at each of two read granularities.
   - `SimModem`: hangs, errors, silence, overlong lines, one-byte reads, URC interleaving, slow registration, a missing SIM, and a PDP drop mid-request.
   - `SimPmu`: a register file that logs writes and flags any DC1 change.
   - The 10-wake `host-sim` scenario combines these with the real controller and stores.
3. **Live end-to-end integration.** `host-sim e2e` runs the real `tracker-core`, `storage`, and `sim7080g` code over `SimModem` and bridges each upload to an HTTP backend. The bridge checks that the bytes the modem would send equal the bytes the backend received. The modem's real network, TLS, and timing are not exercised.
   - **Against the Dockerized backend and TimescaleDB** (`--backend-url`): [PR #13](https://github.com/lambdaclass/internet-of-dogs/pull/13) reports a local pass over 19 wakes (`201` ×10, `409` ×1, `403` ×1 plus recovery). All 16 durably queued fixes were reconciled through `GET /history`, and `exited_safe_zone`, `low_battery`, and `critical_battery` were found through `GET /alerts`. **This run is not in CI.**
   - **Against an in-process mock** (`e2e --mock`): runs in CI `firmware-host`.
4. **Pinned Docker Xtensa build.** A `--release --locked` build inside the digest-pinned `espressif/idf-rust:esp32s3_1.95.0.0`, with `clippy -D warnings`, followed by an `espflash save-image` check that the image fits in `app0`. [PR #13](https://github.com/lambdaclass/internet-of-dogs/pull/13) reports 463,856 B (14.75 % of the 3 MiB `app0`) from a local build. **This build is not in CI** (V1).

[ROADMAP.md](../ROADMAP.md#trust-model-and-verification-matrix) is the single source for the trust model and the open verification gaps:

- no hardware run;
- the protocol contract duplicated by hand (V2);
- the Xtensa build missing from CI (V1);
- no fail-closed bug-injection gate (V3);
- no seeded, fault-injecting end-to-end run in CI (V4);
- no formal model of the upload protocol (V5).

It also defines the hardware gates: the M3 hardware half (boot log, PMU readback, physical power cuts, first real fix and upload, AT timing comparison), M4 (deep sleep, RTC memory, measured power), M5 (modes and runtime provisioning over cellular), M6 (watchdogs, brownout, OTA rollback, 72 h soak), and H1–H3 (bench validation, custom PCB, field trials).

## 7. Extensibility and open firmware questions

- **Motion and home detection without refactoring `tracker-core`.** Stationary detection uses GNSS today, so every stationary wake still powers the receiver ([COMPARISONS.md](COMPARISONS.md#31-multi-week-battery-comes-from-keeping-gnss-and-cellular-off)). The plan is a `MotionDetector` port trait next to the existing five, which would gate GNSS in the controller. It could be backed by:
  - an external I2C accelerometer on the camera-connector pins (for example GPIO 13/21, §3.1) with a PMU or GPIO wake interrupt; or
  - passive Wi-Fi BSSID home detection on the ESP32-S3, which the firmware does not use yet.

  The rev 1 PCB would carry a dedicated accelerometer ([hardware-research.md](hardware-research.md#supporting-silicon)). Either sensor, the external I2C one or a rev 1 IMU, could later also supply windowed motion data for the exploratory backend behavioral research in [jepa-behavior-intelligence.md](jepa-behavior-intelligence.md); model inference would stay off the collar.
- **An alternative radio driver if H1 selects LTE Cat-1 bis.** The SIM7080G has no Cat-1 bis mode. A Cat-1 bis module (for example from [hardware-research.md](hardware-research.md#6-candidate-development-kits-phase-2-prototyping)) would get its own driver crate implementing `PositionSource` and `TelemetryUplink`. The controller, storage, and protocol logic would not change. If that module has a separate GNSS receiver, the RF-exclusivity typestate would no longer apply, and M4's power numbers would have to be measured again.
- **Runtime provisioning (M5).** The device ID, token, backend URL, CA certificate name, and APN are baked in at build time from `INTERNET_OF_DOGS_*` variables. M5 moves them into `ConfigStore` and wires `provision_ca_cert`, so one image serves every collar and the token stops living in the firmware image.
- **Diagnostics without a GNSS fix.** Today an upload needs a queued fix, so a collar that stays indoors for days reports nothing new. An open question is a heartbeat or diagnostic record (battery, RSSI, reset counters, `dropped_*` counts, `modem_hard_resets`) sent on a slow cadence. It would need a protocol addition, defined first in V2's `protocol/`.
- **Field hardening:**
  - BLDO1 gating during sleep (§3.1), evaluated with measurements in M4.
  - Flash encryption (M6), which protects the provisioned token, queued positions, and stored configuration on a lost collar.
  - Dual-slot OTA (`app0`/`app1`) with automatic rollback when the new image fails its boot gate (self-tests, PMU, stores) before being marked valid (M6).

## Sources

- In-repo:
  - [firmware/README.md](../firmware/README.md) and the crates under `firmware/` on `main` at `9379c1d`;
  - [ROADMAP.md](../ROADMAP.md) and [CHANGELOG.md](../CHANGELOG.md) for status and provenance.
- [PR #13](https://github.com/lambdaclass/internet-of-dogs/pull/13): M3 implementation, the live `host-sim e2e` run, and the Xtensa image size (quoted, not reproduced here).
- LILYGO T-SIM7080G vendor repository: <https://github.com/Xinyuan-LilyGO/LilyGo-T-SIM7080G> (README tips 1, 3, 6, and 14; README "DeepSleep Current"; `examples/MinimalDeepSleepExample`; `utilities.h` block `LILYGO_ESP32S3_CAM_SIM7080G`). Checked 2026-12-15.
- X-Powers AXP2101 register access as implemented in XPowersLib: <https://github.com/lewisxhe/XPowersLib>.
