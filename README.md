# Internet of Dogs

Open-source hardware and app for real-time GPS pet tracking.

> **Status: active prototype. Initial hardware bring-up on a LILYGO T-SIM7080G-S3 dev kit is underway; field validation is pending.**
>
> - **Firmware** (software for M0–M6 landed; hardware acceptance from M3 on still open): Rust `#![no_std]` collar firmware with a wake-cycle state machine, power-loss-safe SPI flash storage, SIM7080G (LTE-M/NB-IoT/GNSS) and AXP2101 PMU drivers, the backend batch/config protocol, deep sleep with RTC slow memory, wake sources, panic capture and a boot-loop breaker, runtime provisioning (USB-Serial-JTAG console or a `config` partition image) with a CA certificate sync to the modem only when it changes, two-layer hardware watchdogs, brown-out accounting, dual-slot OTA with SHA-256 read-back and automatic rollback, streaming HTTPS `GET`, and stack high-water monitoring. Verified by host tests, a local Docker Xtensa build, and bench runs by hand on one physical board: boot and on-target self-tests, AXP2101 charging and register readback, SPI flash mount, a hardware watchdog reset, the boot-loop breaker, `RtcState` kept across deep sleep, a live LTE Cat-M1 attach with PDP activation, and a first outdoor GNSS fix (see [Hardware bring-up progress](#hardware-bring-up-progress)).
> - **Backend and web app** (B0–B1, B3, F0–F1, and privacy phase P0 done; B2 in progress): Elixir/Phoenix (Bandit, Ecto/Postgrex) + TimescaleDB + PostGIS with versioned migrations; the collar telemetry/config protocol; owner accounts that sign in with Google or Apple (no passwords), with per-owner tenant isolation; circle and polygon safe zones; external alert delivery through Web Push (RFC 8291/8292, VAPID) and HMAC-SHA256 webhooks from a transactional outbox; an opt-in community pet map with P0 location-privacy hardening (a materialized public projection, `lost_only` by default, an explicit Lost report with an expiry, static ~150 m anchors; checked in CI by `privacy_probe.py`); and an interactive OpenStreetMap PWA served by the backend.
> - **Verification** (V2, V4, V5): one collar-backend protocol specification with golden vectors that both test suites check ([protocol/](protocol/README.md)); a deterministic, seeded end-to-end fault simulator that runs the firmware logic on the host against the real Compose backend on every PR and nightly (`host-sim vopr`); and a TLA+ model of the upload protocol that TLC checks within stated bounds, with deliberately broken variants that must fail ([formal/](formal/README.md)). All three run in GitHub Actions CI.
> - **Research and CAD:** hardware, power budget, hybrid positioning, firmware architecture, deterministic fault simulation, backend and database, location privacy, commercial comparisons, and exploratory behavioral intelligence (JEPA) in [`research/`](research/); an unprinted dev-kit enclosure CAD draft in [hardware/enclosure/prototype/](hardware/enclosure/prototype/README.md).
> - **Still pending:** the provisioned cellular upload (HTTP/TLS) wake loop on silicon, an OTA update and rollback on silicon, the 1,000-wake and 72 h hardware soaks, deep-sleep power profiling, the rest of B2 (rate limiting, a CORS allowlist, a cutoff for token-less legacy collars), privacy phases P1 and P2, a custom PCB and production IP67 enclosure (H2), and field trials (H3).
>
> [ROADMAP.md](ROADMAP.md) has what comes next, the trust model, and the known verification gaps; [CHANGELOG.md](CHANGELOG.md) has what has landed.

![Concept render of the dev-kit prototype enclosure for the LILYGO T-SIM7080G-S3 + 18650](hardware/enclosure/prototype/concept-render.jpg)

*Concept render, not a photograph, of the dev-kit prototype enclosure for the LILYGO T-SIM7080G-S3 and an 18650 cell: not yet printed, and to be replaced in milestone H2 by a custom PCB in a miniaturized enclosure (details in [hardware/enclosure/prototype/README.md](hardware/enclosure/prototype/README.md), CAD source in [internet-of-dogs-case.scad](hardware/enclosure/prototype/internet-of-dogs-case.scad)).*

## Why

Most GPS pet trackers on the market are closed systems: proprietary hardware, opaque firmware, a closed cloud service you cannot inspect, and a monthly subscription required for the device to do anything useful. If the vendor changes its pricing or shuts down its servers, the tracker stops working. Meanwhile, your pet's location history, which is effectively a map of where you live and walk every day, is handled with no visibility into how it is stored, processed, or shared.

Internet of Dogs aims to be an open alternative:

- **Transparent:** schematics, PCB layouts, enclosure files, firmware, backend, and app are all published as open source.
- **Privacy-first:** location data belongs to the owner. The backend code that stores and processes it is open source and open to review.
- **No lock-in:** open protocols, open data formats, and an open-source backend keep your data portable, with no mandatory subscription.
- **Hackable:** built to be understood, repaired, modified, and extended.

## Current priorities

1. **GPS tracking device (and iOS & Android tracking system):** Complete end-to-end GPS collar tracking on hardware alongside the companion tracking system for iOS and Android.
2. **3D-printed enclosure:** Print and fit-check the prototype enclosure ([hardware/enclosure/prototype/](hardware/enclosure/prototype/README.md), [research/enclosure-3d-printers.md](research/enclosure-3d-printers.md)) and iterate toward a compact weatherproof housing.
3. **Complete Elixir backend:** Finish and harden the full Elixir/Phoenix backend (`backend/`)—telemetry ingestion, geofencing, OAuth, native push, and privacy/security controls.
4. **Admin panel:** Operator console (`/admin`) to inspect all users, devices, deliveries, and their operational status.
5. **Mobile app:** Native iOS and Android React Native app in `/mobile` ([docs/mobile-app-plan.md](docs/mobile-app-plan.md)).
6. **In-app eSIM purchase & device assignment:** Allow owners to purchase an eSIM and assign/provision it to their collar device directly from the mobile app.
7. **Formalization with `lambda-hdl`:** Formalize and verify hardware/protocol components using [lambda-hdl](https://github.com/lambdaclass/lambda-hdl).

## Try the live simulation

No collar needed: a simulator drives the real backend and web map with several owners' pets. You need Docker with Compose v2 and Python 3 (standard library only, nothing to install). From the repository root:

1. Start the backend and TimescaleDB + PostGIS with demo mode and development sign-in on (the simulator creates its demo accounts through `POST /api/v1/auth/dev-session`, which only exists with `DEV_AUTH_ENABLED=true`):

   ```sh
   cd backend
   DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d --wait
   ```

2. In the same `backend/` directory, start the community simulator. It seeds 5 demo owners with 10 pets in Buenos Aires and uploads a fix for every pet every 2 s until Ctrl+C:

   ```sh
   python3 scripts/simulate_community.py
   ```

3. Open <http://localhost:8080/app> and click a demo owner, for example Sofía, to sign in with one click (a passwordless demo login that only exists with `DEMO_MODE=true`). Real accounts sign in only with Google or Apple, and the first sign-in creates the account; there are no passwords. To configure the providers, see [docs/oauth-setup.md](docs/oauth-setup.md). Use **Switch user** in the account bar to compare each owner's view:
   - **Own pets:** safe zones, GPS trails, per-pet sharing controls (`Community`, `Lost only`, `Private`, and `~150 m` approximate location; new pets are `Lost only`), and a **Report Lost** / **Mark as Found** control, separate from the private `Live` tracking mode. The account bar also has an optional **Community handle**.
   - **Other owners' shared pets:** a teal pin inside a dashed ~150 m halo, or an exact teal pin, labeled with the pet's name and the owner's community handle if they set one. `Private` pets, and `Lost only` pets that are not reported lost, stay hidden.
   - **Lost pet reports:** Coco's owner reports it lost in every cycle (about once a minute) and marks it found 10 ticks later, and Lola, a `Lost only` pet, is reported lost too, appearing on other owners' maps only then. While reported lost, a pet shows as a pulsing red pin at its exact location and raises a Lost pet alert.

For a quick bounded check instead, `python3 scripts/simulate_community.py --interval 0 --verify` runs 17 ticks, checks every owner's view through the API and the community WebSocket frames, and exits 0 on success. Stop the stack with `docker compose down -v`, which also deletes the demo database. The demo account table and the lost-report timing flags are in [backend/README.md](backend/README.md#community-map-demo) (`--help` lists every flag), and the single-collar simulator is in [Collar simulator](backend/README.md#collar-simulator).

For a full walkthrough, the demo account table, custom ports, and troubleshooting, see [docs/live-demo.md](docs/live-demo.md).

## Architecture

The system has four parts: the collar hardware, its firmware, a backend telemetry service, and a companion app. The diagram below describes responsibilities; the table links each part to its current implementation. The prototype's choices (dev kit, firmware stack, backend stack, web client) are made, while the production radio, custom PCB, and app platform are still open (see [Open design questions](#open-design-questions)).

```mermaid
flowchart LR
    subgraph collar["Collar device"]
        gnss["GNSS receiver"]
        mcu["MCU + firmware"]
        radio["Wireless radio"]
        power["Battery + power management"]
        gnss --> mcu
        power --> mcu
        mcu <--> radio
    end

    backend["Backend / telemetry service"]
    app["Companion app"]

    radio -- "position + device telemetry" --> backend
    backend -. "configuration updates" .-> radio
    backend -- "live location, history, alerts" --> app
    app -- "safe zones, device settings" --> backend
```

| Component | Responsibility | Current implementation |
| --- | --- | --- |
| **Collar hardware** | Small, lightweight, weather-resistant device worn on the collar. Combines a GNSS receiver, microcontroller, wireless radio, battery, and charging circuitry. | LILYGO T-SIM7080G-S3 dev kit (ESP32-S3, SIM7080G LTE-M/NB-IoT + GNSS, AXP2101 PMU), described in [firmware/README.md](firmware/README.md#hardware-lilygo-t-sim7080g-s3). An early dev-kit prototype enclosure (OpenSCAD CAD draft and concept render, not yet printed or fit-checked) is in [hardware/enclosure/prototype/](hardware/enclosure/prototype/README.md); the custom PCB and the miniaturized production enclosure are planned for H2 in [ROADMAP.md](ROADMAP.md). Bring-up on one physical dev kit is underway (see [Hardware bring-up progress](#hardware-bring-up-progress)). Trade-offs in [research/hardware-research.md](research/hardware-research.md). |
| **Firmware** | Acquires position fixes, manages power states, buffers data while offline, and reports location and device telemetry (battery level, signal quality) to the backend. | Rust `#![no_std]` with Embassy. The software for milestones M0-M6 has landed, verified on the host, against simulators, and by a local Docker Xtensa build. Initial bring-up on a physical LILYGO T-SIM7080G-S3 covers boot and self-tests, the AXP2101, SPI flash, the hardware watchdog, the panic breaker, deep sleep, an LTE Cat-M1 attach, outdoor GNSS fixes, and the provisioned wake loop uploading them over HTTPS ([Hardware bring-up progress](#hardware-bring-up-progress)); OTA and the long soaks have not run on silicon yet. See [firmware/README.md](firmware/README.md). |
| **Backend / telemetry service** | Ingests and stores location data, evaluates geofences, triggers alerts, and exposes an API for clients. Hosted by the project, with an open-source codebase. | Elixir on the BEAM (Phoenix + Bandit + Ecto/Postgrex) with TimescaleDB + PostGIS. Every dashboard REST and WebSocket endpoint requires an owner session and only ever returns that owner's devices (tenant isolation). Safe zones are circles or polygons (PostGIS `GEOGRAPHY(POLYGON)`), and alerts are also delivered outside the app, through Web Push (RFC 8291/8292, VAPID) and HMAC-SHA256-signed webhooks, from a transactional outbox. An opt-in community pet map API shares other owners' pets at an approximate (~150 m) position or, while explicitly reported lost, at their exact position, read only from a materialized public projection (hardening phase P0 of [research/location-privacy.md](research/location-privacy.md)). See [backend/README.md](backend/README.md). |
| **Companion app** | Shows live location and history on a map, manages safe zones, delivers notifications, and configures the device. | A web PWA served by the backend, with Sign in with Google and Apple ([setup](docs/oauth-setup.md)), live location, history, circle and polygon safe-zone editing, alerts, and a read-only community pet map. No native app, and no service worker yet, so the page does not subscribe to Web Push and shows nothing with the tab closed. See [backend/README.md](backend/README.md#live-map). |

The wire contract between the collar and the backend (telemetry requests, upload responses with the piggybacked configuration, configuration bounds, battery tiers, and status codes) is specified once, in [protocol/README.md](protocol/README.md). Its golden vectors in `protocol/vectors/` are read by both the firmware's `cargo test` and the backend's `mix test` (run by `docker build -f backend/Dockerfile --target test .` from the repository root), so neither side can change the contract alone.

### Hardware bring-up progress

The firmware has started running on one physical LILYGO T-SIM7080G-S3, by hand and not in CI. Each log keeps the verbatim serial capture, its provenance, and what the run did not verify:

- **[First boot](docs/hardware-bringup-boot-log.md)** (2026-12-17): every M1–M6 on-target self-test passed, the real AXP2101 (chip id `0x4a`) initialized and charged an 18650 cell from USB, the SPI flash partitions mounted, and `RtcState` survived a console `reboot`.
- **[Bench feature tests](docs/hardware-bench-tests.md)** (2026-12-17): the `TIMG0` MWDT hardware watchdog reset an induced hang; three panics within 120 s put the board into the 900 s boot-loop sleep; six consecutive 5 s deep sleeps kept `RtcState`, with timer and `GPIO0` button wakes reconciled against the RTC timer; and the stack high-water mark on a full bench wake was 42,192 B.
- **[Modem diagnostic](docs/hardware-modem-diagnostic.md)** (2026-12-18): AXP2101 register readback; LTE Cat-M1 registration on a Movistar Argentina SIM (band 28; 36.6 s indoors, 1.7 s outdoors) and PDP context activation (369 ms and 442 ms); and the first outdoor GNSS fix (TTFF 28.0 s, 6 satellites in view, HPA down to 15.9 m). The runs also caught two wrong assumptions, both fixed in code since: BLDO1 sits at 1800 mV, not 3300 mV, and the SIM7080G sends an 18-field `+CGNSINF` line, not a 21-field one.
- **[Field walk](docs/hardware-field-walk.md)** (2026-12-21): the first untethered run, a 34-minute walk on battery in Live mode against the production backend. The default provisioned image took 9 GNSS fixes with the production `acquire_fix` (HPA 3.5 to 8.3 m) and `ModemSession` uploaded all 9 over LTE Cat-M1 and HTTPS (TLS 1.2), each stored with `201 Created`. No serial console was attached, so this log is reconstructed from the stored telemetry, not a serial capture. The walk found three gaps, fixed in code since: a warm GNSS timeout too short after deep sleep (45 s, now 75 s), Live fixes every 71 to 86 s instead of 30 s (a Live collar now keeps its modem warm between cycles), and no signal strength on any fix (now read after the data session is up and stamped on each upload).
- **[Traced upload](docs/hardware-modem-upload-log.md)** (2026-12-22): the redacted AT transcript and HTTP exchange of one production wake, from GNSS fix to `201 Created`, captured over USB with `bench-at-trace`. It has the first HTTP/TLS timings (`AT+SHCONN` 2.78 s, `AT+SHREQ` 718 ms, `AT+SHREAD` 77 ms for 657 B) and the first signal strength stored from real silicon (-67 dBm). It also shows why warm Live cycles did not hot start: the modem's stalled `+CGNSXTRA: -2` never clears, so the driver sent `AT+CGNSCOLD` on every start. It now does so once per modem power-on. In a [follow-up capture](docs/hardware-modem-upload-log.md#follow-up-capture-2026-12-23-post-atshconn-rssi-and-warm-live-cycles-on-silicon) on 2026-12-23, a warm Live cycle without `AT+CGNSCOLD` had its first qualifying fix after 25.4 s, against 69.0 s and 89.3 s for the two cold starts that got one, and `AT+CSQ` after `AT+SHCONN` gave a signal strength (-69 dBm) on two fast attaches (2 s) out of two.
- **[Benchmarks](docs/BENCHMARKS.md)** (first entry 2026-12-29): the project's measured benchmark results, starting with a GNSS antenna pilot of 13 forced cold starts at one outdoor spot. An external active patch had a fix in 9 of 9 runs (median TTFF 22.0 s at 0°); the stock patch had one in 3 of 3 runs at 0° (median 36.0 s) and none in its single run at 90°. With at most 3 runs per configuration, it does not settle the antenna choice. Unlike the logs above, it has no serial capture, because the raw lines carry the position.

Still open from the follow-up capture: after a quick GNSS-only restart (5 s off, no upload in between), the modem repeated its previous fix with a new time and the driver accepted it ([stale fix](docs/hardware-modem-upload-log.md#stale-fix-on-a-quick-gnss-restart); seen once, no guard yet). Not yet run on silicon: a second untethered walk on battery, with the production build, that measures the Live cadence and the 75 s warm timeout, an OTA update or rollback, power profiling, physical power cuts during flash writes, and the 1,000-wake and 72 h soaks.

### Prototype enclosure

The **concept render** at the top of this README (not a photograph) shows the first dev-kit prototype enclosure for the LILYGO T-SIM7080G-S3 and an 18650 cell (about 117 x 39 x 46 mm from the CAD parameters). The enclosure is for bench work and early trials before the electronics move to a custom PCB in a compact IP67 housing (milestone H2 in [ROADMAP.md](ROADMAP.md)), and it has not been printed or fit-checked on physical hardware. The source is [internet-of-dogs-case.scad](hardware/enclosure/prototype/internet-of-dogs-case.scad), and [hardware/enclosure/prototype/README.md](hardware/enclosure/prototype/README.md) has its parameters, where the render differs from the CAD, and the CAD gaps to fix before a first print.

### Open design questions

The dev-kit prototype settles these provisionally; they remain open for the production design. Input is welcome (see [Contributing](#contributing)).

- **Connectivity:** cellular (e.g. LTE-M or NB-IoT), LoRaWAN, BLE, or a combination. The trade-offs are range, coverage, power consumption, and recurring cost: cellular requires a SIM and data plan, while LoRaWAN depends on gateway coverage.
- **Microcontroller and GNSS module:** power profile, time to first fix, availability, and openness of the toolchain.
- **Power budget:** battery chemistry and capacity versus size and weight, and target battery life at a given reporting interval.
- **Device protocol:** the prototype sends JSON batches over HTTPS (`POST /api/v1/telemetry/batch`). M3 aligned the firmware's batch wire format with the backend and verified it end to end on the host; V2 now specifies the format once, in [protocol/README.md](protocol/README.md), and enforces it on both sides with shared golden test vectors (`protocol/vectors/`), although the Rust and Elixir types are still written by hand. V5 adds a TLA+ model of the upload protocol, model-checked with TLC within stated bounds ([formal/](formal/README.md)). Still open: a more compact encoding for constrained links, and protocol versioning. (The backend stack is chosen; see [Backend and database](#backend-and-database). The transport rationale is in [Firmware](#firmware).)
- **App platform:** native versus cross-platform, and whether a web client should come first.
- **Enclosure:** size, weight, ingress protection, collar attachment, and ease of manufacturing.

## Repository layout

| Path | Contents |
| --- | --- |
| [`firmware/`](firmware/README.md) | Rust collar firmware: portable `no_std` crates (`tracker-core`, `storage`, `sim7080g`, `axp2101`), the LILYGO board crate, and `host-sim` (host simulator, end-to-end runs, and the V4 fault simulator). |
| [`backend/`](backend/README.md) | Elixir/Phoenix API (Bandit, Ecto/Postgrex, ExUnit tests), versioned SQL migrations, the web PWA (`priv/static/`), the Docker Compose stack, and the collar and community simulators and verification scripts. |
| [`protocol/`](protocol/README.md) | The collar-backend wire contract and its golden vectors. |
| [`formal/`](formal/README.md) | The TLA+ model of the upload protocol, its TLC configuration, and the deliberately broken variants. |
| [`hardware/`](hardware/enclosure/prototype/README.md) | The dev-kit prototype enclosure: OpenSCAD CAD draft and concept render. |
| [`docs/`](docs/) | The live demo guide, the Google and Apple sign-in setup guide, the hardware bring-up logs, and the [benchmark results](docs/BENCHMARKS.md). |
| [`research/`](research/) | Design research behind the hardware, firmware, backend, and privacy choices. |
| [ROADMAP.md](ROADMAP.md), [CHANGELOG.md](CHANGELOG.md) | What comes next (milestones, trust model, verification gaps) and what has landed. |

## Research

Phase 1 findings and trade-offs behind the hardware, firmware, and backend choices. Each subsection below summarizes a research document in the `research/` directory.

### Hardware

Early Phase 1 findings and component trade-offs used to inform hardware selection and power budgeting. For the full analysis—including datasheet power tables, battery-life math, regional cellular caveats, antenna/enclosure constraints, and prototyping dev kits—see [research/hardware-research.md](research/hardware-research.md). For the phase-by-phase wake-cycle energy model, battery-sizing matrix, peak-current/brownout budget, and monthly cellular data estimate, see [research/power-budget.md](research/power-budget.md). For how BLE, Wi-Fi BSSID scanning, and cellular positioning would back up GNSS indoors and on a moving collar (a proposal, not implemented), see [research/hybrid-positioning.md](research/hybrid-positioning.md). For the proposed five-day bench plan that compares a u-blox MAX-M10S and an external active antenna with the dev kit's integrated GNSS, see [research/max-m10s-active-antenna-plan.md](research/max-m10s-active-antenna-plan.md). For how these targets compare with commercial trackers (Tractive, Fi, PitPat, Garmin, AirTag) on weight, battery, cost, and lock-in, see [research/COMPARISONS.md](research/COMPARISONS.md). For which 3D printers suit the PETG dev-kit enclosure and the ASA/ABS and TPU parts of the H2 IP67 enclosure, with a dated Argentine price snapshot, see [research/enclosure-3d-printers.md](research/enclosure-3d-printers.md).

#### Target collar constraints

- **Weight & size:** ~25–45 g total (narrow PCB <= 25–30 mm wide to sit cleanly along the collar strap).
- **Battery:** single-cell 3.7 V LiPo, typically 300 mAh (cats / small dogs) to 500–1000 mAh (medium / large dogs).
- **Durability:** IP67/IP68 weatherproofing, sealed charging (magnetic pogo pins or gasketed port), and shock resistance.

#### Connectivity candidates

| Option | Reference hardware | Power & footprint | Coverage & recurring cost | Main trade-off |
| --- | --- | --- | --- | --- |
| **LTE-M / NB-IoT** | Nordic nRF9151 SiP (MCU + modem + GNSS) | Best (~2.7 uA PSM, single-chip) | Strong in US/EU; fragmented roaming in LATAM | Best efficiency and size where LTE-M is verified, but global IoT SIM roaming is uneven in South America. |
| **LTE Cat-1 bis** | Quectel EG800Q / EG915U, u-blox LENA-R8, SIMCom A7670 + external MCU | Moderate (~60 uA–1 mA sleep, higher TX peaks) | Works on standard 4G LTE towers worldwide | Universal coverage (including LATAM with local or global SIMs) without depending on LTE-M rollout or 2G. |
| **LoRa / LoRaWAN** | Semtech SX1262 or LR1110 + nRF52840 | Ultra-low (<2 uA sleep) | No SIM or carrier plan | Depends on gateway coverage or a dedicated receiver; unsuitable as the sole radio in most cities. |
| **BLE / Wi-Fi scan** *(companion)* | nRF52840 / nRF5340 / nRF7002 | Very low (passive scan) | Short range (home / owner proximity) | Detects "at home" to keep GNSS and cellular off, plus enables last-meter finding (RSSI + buzzer/LED). |

#### Power & tracking strategy

Continuous 1 Hz GNSS tracking (~6–30 mW for wearable-class L1 receivers, ~65–120 mW for older modules) combined with cellular reporting limits a 500 mAh LiPo to roughly **1–1.5 days** (~2 days over LoRaWAN). To reach **1–3+ weeks** of battery life, the collar should default to **duty-cycled tracking**—sleeping at <0.5 mW when stationary (via an ultra-low-power accelerometer) or at home (via known Wi-Fi/BLE), taking periodic A-GNSS hot fixes while moving—and reserve continuous tracking for an on-demand **live / lost-pet mode**.

#### Phase 2 prototyping paths

- **LTE-M + GNSS + Wi-Fi/BLE:** Nordic Thingy:91 X or nRF9151 DK.
- **LTE Cat-1 bis (immediate 4G testing in LATAM/global):** Quectel EG915U or SIMCom A7670SA dev board + u-blox MAX-M10S + nRF52840 / ESP32-C6.
- **LoRa / modular:** RAKwireless WisBlock (RAK4631 + GNSS + accelerometer).

### Firmware

The collar firmware is Rust `#![no_std]` on **`esp-hal` + `esp-rtos` with the Embassy executor**. It has no heap and no `unsafe`, and the panic-family lints are denied. All domain and driver logic lives in portable crates that build and test on the host; only a thin board crate touches ESP32-S3 peripherals.

- **Transport:** telemetry goes to `POST /api/v1/telemetry/batch` as **JSON batches over HTTPS (TLS 1.2)**, and the backend's current configuration rides back on each response. The SIM7080G shares one RF front end between GNSS and LTE, and the collar sleeps between wakes, so a persistent MQTT session would not survive a wake anyway. Request/response keeps remote mode switching free of a broker.
- **Offline storage:** fixes are kept in the **internal SPI NOR flash with `sequential-storage`**, not on a microSD card: a drop-oldest queue and a key-value config store, both power-loss safe and wear-leveling.
- **Sleep and recovery:** every boot runs one wake cycle and returns to deep sleep, keeping a small CRC-protected state in RTC slow memory. Two hardware watchdogs bound each wake (a 45 s phase watchdog and a 300 s wake ceiling that no provisioned wake can feed), and a panic handler feeds a boot-loop breaker.
- **Updates:** dual-slot OTA in the ESP-IDF layout (`app0`, `app1`, `otadata`). A new image's SHA-256 is checked on the stream and again on a full flash read-back, and the image is confirmed only after its first boot passes the boot gate (self-tests, PMU, stores); otherwise it is rolled back.

For the decision records, hardware safety invariants, wake cycle, and the field failure-modes matrix, see [research/firmware-architecture.md](research/firmware-architecture.md). For why the seeded end-to-end fault simulator (V4) drives the real firmware and backend and how it stays reproducible, see [research/deterministic-fault-simulation.md](research/deterministic-fault-simulation.md).

### Backend and database

The Phase 1 / MVP backend stack is **Elixir on the BEAM** (Phoenix + Bandit + Ecto/Postgrex) with **PostgreSQL / TimescaleDB + PostGIS**. TimescaleDB + PostGIS was chosen over ClickHouse, QuestDB, InfluxDB, and VictoriaMetrics because it keeps append-heavy time-series telemetry (hypertables), geodetic geofencing (PostGIS `GEOGRAPHY` on WGS 84), and ACID relational state (devices, safe zones, zone state, and alerts) in a single database, so telemetry ingestion, deduplication, geofence evaluation, and alert creation run in one transaction. The BEAM's lightweight processes and OTP supervision suit concurrent telemetry ingestion and live WebSocket fan-out. The stack is validated in the containerized [`backend/`](backend/README.md) prototype, which has since added owner authentication and tenant isolation, circle and polygon safe zones, Web Push and webhook alert delivery, and P0 community-map privacy hardening. The collar's JSON-over-HTTPS contract is pinned in [protocol/](protocol/README.md) (V2); a compact encoding, protocol versioning, and scaling remain open. For the full database comparison, runtime evaluation, and open questions, see [research/backend-and-database.md](research/backend-and-database.md).

### Location privacy

The community pet map must not reveal where owners live. [research/location-privacy.md](research/location-privacy.md) audits the original community map (including a SQL `LIMIT` oracle on the real location and the coupling of Live tracking to exact sharing), proposes a defense-in-depth design (home privacy zones, decoupled Lost mode, outside-home obfuscation, and a materialized community projection), and defines an adversarial verification matrix. The backend implements its first phase, P0: opt-in sharing (`lost_only` by default), an explicit lost report with an expiry that is independent of `tracking_mode`, a materialized public projection that the community API reads exclusively, static owner-keyed ~150 m anchors, change-only updates, and an optional community handle instead of the account's display name. `backend/scripts/privacy_probe.py --verify` checks P0 in CI. Home privacy zones (P1) and anti-scraping measures (P2) are not implemented yet; see [backend/README.md](backend/README.md#sharing-and-the-community-map) for what is.

### Behavioral intelligence (JEPA)

Tracking answers *"Where is the dog?"*; behavioral intelligence would also try to answer *"What is typical for this dog, and what has changed?"* [research/jepa-behavior-intelligence.md](research/jepa-behavior-intelligence.md) is an exploratory, post-MVP proposal for a temporal JEPA (Joint Embedding Predictive Architecture) model over windowed IMU + GNSS data, aimed at activity representation, personalized routine baselines, and change detection. It treats JEPA as a hypothesis to validate: a JEPA-style model is adopted only if it beats conventional baselines (engineered IMU features plus a small classifier) on the same data. Training and inference would run on the backend or a workstation, not on the ESP32-S3, and any owner-facing insight would flag behavioral change, never a veterinary diagnosis. None of it is implemented: the collar has no IMU yet, no sensor dataset exists, and the GPS tracking MVP does not depend on it.

## Features

"Prototype" means implemented in this repository and exercised by tests and simulators, not yet validated in the field. Physical hardware status is in [Hardware bring-up progress](#hardware-bring-up-progress).

| Feature | Status |
| --- | --- |
| **Real-time GPS tracking:** live position on a map with a configurable reporting interval. | **Prototype.** Works end to end with simulated collars; the physical collar has a first GNSS fix but has not uploaded one yet. |
| **Geofencing and safe zones:** define areas such as your home or yard and get alerted when your pet leaves or returns. | **Prototype.** Circle and polygon zones in the backend and the web editor. |
| **Location history:** review past positions and routes over time. | **Prototype.** |
| **Alerts outside the app:** notifications when the page is not open. | **Partial.** The backend sends Web Push and signed webhooks; the web page does not subscribe to push yet (no service worker). |
| **Community pet map:** opt-in sharing at an approximate position, and explicit lost-pet reports. | **Prototype** (privacy phase P0). Home privacy zones and anti-scraping measures (P1, P2) are planned. |
| **Battery monitoring:** battery level reporting and low-battery alerts. | **Prototype.** Battery tiers and alerts work end to end with simulated collars; the firmware has read battery voltage and charge from the real AXP2101 on the bench board. |
| **Power-efficient design:** duty cycling, low-power sleep states, and adaptive reporting (for example, reporting less often while the pet is at rest) to maximize battery life. | **Partial.** Implemented in the firmware, and deep sleep has run on the bench board; no current has been measured, so battery life is still a model estimate ([research/power-budget.md](research/power-budget.md)). |
| **Open hardware:** schematics, PCB layout, bill of materials, and enclosure design files published alongside the code. | **Planned** (H2). So far, only an unprinted dev-kit enclosure CAD draft. |
| **Open-source backend:** hosted by the project for convenience, with the full server codebase published openly. | **Partial.** The full code is here; there is no project-hosted deployment yet. |
| **No mandatory subscription:** no vendor subscription is required to use the device or software. If a cellular radio is chosen, you would still need a data plan from a carrier of your choice. | **Design principle.** |

## Roadmap

[ROADMAP.md](ROADMAP.md) is the single source for what comes next: milestones and acceptance criteria for each track (verification, firmware, backend, web app, hardware), the trust model, and the current verification gaps.
[CHANGELOG.md](CHANGELOG.md) records what has landed on `main`, with test counts, image sizes, and whether each number was measured or quoted.
This README does not duplicate their contents.

## References

### Other products

- **Aura Ring**
  - https://x.com/heypcbai/status/2134759771001761927
  - https://x.com/GZhan57/status/2134858659238998361

## Contributing

The project is at an early stage, which makes this the best time to shape its direction. We are especially interested in:

- Feedback on the architecture and the open design questions above
- Experience with low-power GNSS, cellular or LoRa radios, and battery-powered wearables
- Use cases and feature requests from pet owners
- Prior art and related open-source projects worth learning from

To share ideas, ask questions, or start an architecture discussion, open an issue at [github.com/lambdaclass/internet-of-dogs/issues](https://github.com/lambdaclass/internet-of-dogs/issues). To work on the code, start with [backend/README.md](backend/README.md) and [firmware/README.md](firmware/README.md), which explain how to build, test, and run each component, and [protocol/README.md](protocol/README.md) for the contract between them; then pick up a `Next` item from [ROADMAP.md](ROADMAP.md). There is no formal contribution guide yet.

The project was called `pet-tracker` until the repository was renamed to `internet-of-dogs`; GitHub redirects the old URLs. Serial logs captured before the rename (in [docs/](docs/)) still print the old name, and stacks created before it keep their old Compose project and database names ([backend/README.md](backend/README.md#upgrading-a-stack-created-before-the-rename)).

## License

This project is licensed under the MIT License. The license applies to the entire project, including hardware design files, firmware, backend, and companion app.
