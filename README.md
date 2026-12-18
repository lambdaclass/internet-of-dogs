# pet-tracker

Open-source hardware and app for real-time GPS pet tracking.

> **Status: early development, not yet tested on physical hardware.** `main` has Rust `#![no_std]` collar firmware for the LILYGO T-SIM7080G-S3 dev kit (milestones M0-M3: wake-cycle logic, power-loss-safe storage, SIM7080G and AXP2101 drivers, and, from M3, the backend batch/config protocol and ESP32-S3 peripheral wiring), verified by host tests, a `host-sim e2e` run against the live Dockerized backend, and a Docker Xtensa build, but not yet on physical hardware; a Gleam + TimescaleDB + PostGIS backend with versioned migrations, the collar protocol (B0-B1), owner accounts and sessions with per-owner tenant isolation, and an opt-in community pet map API with per-pet sharing and explicit lost reports; a single collar-backend protocol specification with golden test vectors that both test suites check ([protocol/](protocol/README.md), V2); a TLA+ model of the upload protocol that TLC model-checks in CI within stated bounds, with deliberately broken variants that must fail ([formal/](formal/README.md), V5); an interactive OpenStreetMap PWA served by the backend (F0-F1), with sign-in and a community pet map; GitHub Actions CI; and hardware, firmware architecture, backend, location-privacy, commercial-comparison, and behavioral intelligence (JEPA) research under [`research/`](research/). Still pending: physical board bring-up, a custom PCB and production enclosure (so far there is only an unprinted dev-kit enclosure CAD draft, in [hardware/enclosure/prototype/](hardware/enclosure/prototype/README.md)), and field validation. [ROADMAP.md](ROADMAP.md) has what comes next, the trust model, and the known verification gaps; [CHANGELOG.md](CHANGELOG.md) has what has landed.

![Concept render of the dev-kit prototype enclosure for the LILYGO T-SIM7080G-S3 + 18650](hardware/enclosure/prototype/concept-render.jpg)

*Concept render, not a photograph, of the dev-kit prototype enclosure for the LILYGO T-SIM7080G-S3 and an 18650 cell: not yet printed, and to be replaced in milestone H2 by a custom PCB in a miniaturized enclosure (details in [hardware/enclosure/prototype/README.md](hardware/enclosure/prototype/README.md), CAD source in [pet-tracker-case.scad](hardware/enclosure/prototype/pet-tracker-case.scad)).*

## Why

Most GPS pet trackers on the market are closed systems: proprietary hardware, opaque firmware, a closed cloud service you cannot inspect, and a monthly subscription required for the device to do anything useful. If the vendor changes its pricing or shuts down its servers, the tracker stops working. Meanwhile, your pet's location history, which is effectively a map of where you live and walk every day, is handled with no visibility into how it is stored, processed, or shared.

pet-tracker aims to be an open alternative:

- **Transparent:** schematics, PCB layouts, enclosure files, firmware, backend, and app are all published as open source.
- **Privacy-first:** location data belongs to the owner. The backend code that stores and processes it is open source and open to review.
- **No lock-in:** open protocols, open data formats, and an open-source backend keep your data portable, with no mandatory subscription.
- **Hackable:** built to be understood, repaired, modified, and extended.

## Try the live simulation

No collar needed: a simulator drives the real backend and web map with several owners' pets. You need Docker with Compose v2 and Python 3 (standard library only, nothing to install). From the repository root:

1. Start the backend and TimescaleDB + PostGIS with demo mode on:

   ```sh
   cd backend
   DEMO_MODE=true docker compose up --build -d --wait
   ```

2. In the same `backend/` directory, start the community simulator. It seeds 5 demo owners with 10 pets in Buenos Aires and uploads a fix for every pet every 2 s until Ctrl+C:

   ```sh
   python3 scripts/simulate_community.py
   ```

3. Open <http://localhost:8080/> and click a demo owner, for example Sofía (local demo password `demo-pet-tracker`), to perform a real login. Use **Switch user** in the account bar to compare each owner's view:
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
| **Collar hardware** | Small, lightweight, weather-resistant device worn on the collar. Combines a GNSS receiver, microcontroller, wireless radio, battery, and charging circuitry. | LILYGO T-SIM7080G-S3 dev kit (ESP32-S3, SIM7080G LTE-M/NB-IoT + GNSS, AXP2101 PMU), described in [firmware/README.md](firmware/README.md#hardware-lilygo-t-sim7080g-s3). An early dev-kit prototype enclosure (OpenSCAD CAD draft and concept render, not yet printed or fit-checked) is in [hardware/enclosure/prototype/](hardware/enclosure/prototype/README.md); the custom PCB and the miniaturized production enclosure are planned for H2 in [ROADMAP.md](ROADMAP.md). Trade-offs in [research/hardware-research.md](research/hardware-research.md). |
| **Firmware** | Acquires position fixes, manages power states, buffers data while offline, and reports location and device telemetry (battery level, signal quality) to the backend. | Rust `#![no_std]` with Embassy; logic and drivers verified on the host and against simulators, not yet on a board. See [firmware/README.md](firmware/README.md). |
| **Backend / telemetry service** | Ingests and stores location data, evaluates geofences, triggers alerts, and exposes an API for clients. Hosted by the project, with an open-source codebase. | Gleam on the BEAM with TimescaleDB + PostGIS. Every dashboard REST and WebSocket endpoint requires an owner session and only ever returns that owner's devices (tenant isolation); an opt-in community pet map API shares other owners' pets at an approximate (~150 m) position or, while explicitly reported lost, at their exact position, read only from a materialized public projection (hardening phase P0 of [research/location-privacy.md](research/location-privacy.md)). See [backend/README.md](backend/README.md). |
| **Companion app** | Shows live location and history on a map, manages safe zones, delivers notifications, and configures the device. | A web PWA served by the backend, with owner sign-in, live location, history, safe zones, alerts, and a read-only community pet map; no native app. See [backend/README.md](backend/README.md#live-map). |

The wire contract between the collar and the backend (telemetry requests, upload responses with the piggybacked configuration, configuration bounds, battery tiers, and status codes) is specified once, in [protocol/README.md](protocol/README.md). Its golden vectors in `protocol/vectors/` are read by both the firmware's `cargo test` and the backend's `gleam test`, so neither side can change the contract alone.

### Prototype enclosure

The **concept render** at the top of this README (not a photograph) shows the first dev-kit prototype enclosure for the LILYGO T-SIM7080G-S3 and an 18650 cell (about 117 x 39 x 46 mm from the CAD parameters). The enclosure is for bench work and early trials before the electronics move to a custom PCB in a compact IP67 housing (milestone H2 in [ROADMAP.md](ROADMAP.md)), and it has not been printed or fit-checked on physical hardware. The source is [pet-tracker-case.scad](hardware/enclosure/prototype/pet-tracker-case.scad), and [hardware/enclosure/prototype/README.md](hardware/enclosure/prototype/README.md) has its parameters, where the render differs from the CAD, and the CAD gaps to fix before a first print.

### Open design questions

The dev-kit prototype settles these provisionally; they remain open for the production design. Input is welcome (see [Contributing](#contributing)).

- **Connectivity:** cellular (e.g. LTE-M or NB-IoT), LoRaWAN, BLE, or a combination. The trade-offs are range, coverage, power consumption, and recurring cost: cellular requires a SIM and data plan, while LoRaWAN depends on gateway coverage.
- **Microcontroller and GNSS module:** power profile, time to first fix, availability, and openness of the toolchain.
- **Power budget:** battery chemistry and capacity versus size and weight, and target battery life at a given reporting interval.
- **Device protocol:** the prototype sends JSON batches over HTTPS (`POST /api/v1/telemetry/batch`). M3 aligned the firmware's batch wire format with the backend and verified it end to end on the host; V2 now specifies the format once, in [protocol/README.md](protocol/README.md), and enforces it on both sides with shared golden test vectors (`protocol/vectors/`), although the Rust and Gleam types are still written by hand. V5 adds a TLA+ model of the upload protocol, model-checked with TLC within stated bounds ([formal/](formal/README.md)). Still open: a more compact encoding for constrained links, and protocol versioning. (The backend stack is chosen; see [Backend and database](#backend-and-database). The transport rationale is in [Firmware](#firmware).)
- **App platform:** native versus cross-platform, and whether a web client should come first.
- **Enclosure:** size, weight, ingress protection, collar attachment, and ease of manufacturing.

## Research

Phase 1 findings and trade-offs behind the hardware, firmware, and backend choices. Each subsection below summarizes a research document in the `research/` directory.

### Hardware

Early Phase 1 findings and component trade-offs used to inform hardware selection and power budgeting. For the full analysis—including datasheet power tables, battery-life math, regional cellular caveats, antenna/enclosure constraints, and prototyping dev kits—see [research/hardware-research.md](research/hardware-research.md). For the phase-by-phase wake-cycle energy model, battery-sizing matrix, peak-current/brownout budget, and monthly cellular data estimate, see [research/power-budget.md](research/power-budget.md). For how these targets compare with commercial trackers (Tractive, Fi, PitPat, Garmin, AirTag) on weight, battery, cost, and lock-in, see [research/COMPARISONS.md](research/COMPARISONS.md).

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

For the decision records, hardware safety invariants, wake cycle, and the field failure-modes matrix, see [research/firmware-architecture.md](research/firmware-architecture.md). For why the seeded end-to-end fault simulator (V4) drives the real firmware and backend and how it stays reproducible, see [research/deterministic-fault-simulation.md](research/deterministic-fault-simulation.md).

### Backend and database

The Phase 1 / MVP backend stack is **Gleam on the BEAM** with **PostgreSQL / TimescaleDB + PostGIS**. TimescaleDB + PostGIS was chosen over ClickHouse, QuestDB, InfluxDB, and VictoriaMetrics because it keeps append-heavy time-series telemetry (hypertables), geodetic geofencing (PostGIS `GEOGRAPHY` on WGS 84), and ACID relational state (devices, safe zones, zone state, and alerts) in a single database, so telemetry ingestion, deduplication, geofence evaluation, and alert creation run in one transaction. The BEAM's lightweight processes and OTP supervision suit concurrent telemetry ingestion and live WebSocket fan-out, and Gleam adds static typing plus a native PostgreSQL driver (`pog`). The stack is validated in the containerized [`backend/`](backend/README.md) prototype, which has since added owner authentication and tenant isolation; the device ingress protocol and scaling remain open. For the full database comparison, runtime evaluation, and open questions, see [research/backend-and-database.md](research/backend-and-database.md).

### Location privacy

The community pet map must not reveal where owners live. [research/location-privacy.md](research/location-privacy.md) audits the original community map (including a SQL `LIMIT` oracle on the real location and the coupling of Live tracking to exact sharing), proposes a defense-in-depth design (home privacy zones, decoupled Lost mode, outside-home obfuscation, and a materialized community projection), and defines an adversarial verification matrix. The backend implements its first phase, P0: opt-in sharing (`lost_only` by default), an explicit lost report with an expiry that is independent of `tracking_mode`, a materialized public projection that the community API reads exclusively, static owner-keyed ~150 m anchors, change-only updates, and an optional community handle instead of the account's display name. `backend/scripts/privacy_probe.py --verify` checks P0 in CI. Home privacy zones (P1) and anti-scraping measures (P2) are not implemented yet; see [backend/README.md](backend/README.md#sharing-and-the-community-map) for what is.

### Behavioral intelligence (JEPA)

Tracking answers *"Where is the dog?"*; behavioral intelligence would also try to answer *"What is typical for this dog, and what has changed?"* [research/jepa-behavior-intelligence.md](research/jepa-behavior-intelligence.md) is an exploratory, post-MVP proposal for a temporal JEPA (Joint Embedding Predictive Architecture) model over windowed IMU + GNSS data, aimed at activity representation, personalized routine baselines, and change detection. It treats JEPA as a hypothesis to validate: a JEPA-style model is adopted only if it beats conventional baselines (engineered IMU features plus a small classifier) on the same data. Training and inference would run on the backend or a workstation, not on the ESP32-S3, and any owner-facing insight would flag behavioral change, never a veterinary diagnosis. None of it is implemented: the collar has no IMU yet, no sensor dataset exists, and the GPS tracking MVP does not depend on it.

## Planned features

- **Real-time GPS tracking:** live position on a map with a configurable reporting interval.
- **Geofencing and safe zones:** define areas such as your home or yard and get alerted when your pet leaves or returns.
- **Location history:** review past positions and routes over time.
- **Power-efficient design:** duty cycling, low-power sleep states, and adaptive reporting (for example, reporting less often while the pet is at rest) to maximize battery life.
- **Battery monitoring:** battery level reporting and low-battery alerts.
- **Open hardware:** schematics, PCB layout, bill of materials, and enclosure design files published alongside the code.
- **Open-source backend:** hosted by the project for convenience, with the full server codebase published openly.
- **No mandatory subscription:** no vendor subscription is required to use the device or software. If a cellular radio is chosen, you would still need a data plan from a carrier of your choice.

## Roadmap

[ROADMAP.md](ROADMAP.md) is the single source for what comes next: milestones and acceptance criteria for each track (verification, firmware, backend, web app, hardware), the trust model, and the current verification gaps.
[CHANGELOG.md](CHANGELOG.md) records what has landed on `main`, with test counts, image sizes, and whether each number was measured or quoted.
This README does not duplicate their contents.

## Contributing

The project is at an early stage, which makes this the best time to shape its direction. We are especially interested in:

- Feedback on the architecture and the open design questions above
- Experience with low-power GNSS, cellular or LoRa radios, and battery-powered wearables
- Use cases and feature requests from pet owners
- Prior art and related open-source projects worth learning from

To share ideas, ask questions, or start an architecture discussion, open an issue at [github.com/lambdaclass/pet-tracker/issues](https://github.com/lambdaclass/pet-tracker/issues). To work on the code, start with [backend/README.md](backend/README.md) and [firmware/README.md](firmware/README.md), which explain how to build, test, and run each component, and [protocol/README.md](protocol/README.md) for the contract between them; then pick up a `Next` item from [ROADMAP.md](ROADMAP.md). There is no formal contribution guide yet.

## License

This project is licensed under the MIT License. The license applies to the entire project, including hardware design files, firmware, backend, and companion app.
