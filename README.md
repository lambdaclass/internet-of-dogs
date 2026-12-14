# pet-tracker

Open-source hardware and app for real-time GPS pet tracking.

> **Status: early development (work in progress).** This repository does not contain hardware designs, firmware, or app code yet. We are defining the architecture and evaluating components. Expect everything here, including this README, to change.

## Why

Most GPS pet trackers on the market are closed systems: proprietary hardware, opaque firmware, a closed cloud service you cannot inspect, and a monthly subscription required for the device to do anything useful. If the vendor changes its pricing or shuts down its servers, the tracker stops working. Meanwhile, your pet's location history, which is effectively a map of where you live and walk every day, is handled with no visibility into how it is stored, processed, or shared.

pet-tracker aims to be an open alternative:

- **Transparent:** schematics, PCB layouts, enclosure files, firmware, backend, and app are all published as open source.
- **Privacy-first:** location data belongs to the owner. The backend code that stores and processes it is open source and open to review.
- **No lock-in:** open protocols, open data formats, and an open-source backend keep your data portable, with no mandatory subscription.
- **Hackable:** built to be understood, repaired, modified, and extended.

## Architecture

The planned system has four parts: the collar hardware, its firmware, a backend telemetry service, and a companion app. Concrete technology choices (microcontroller, GNSS module, radio, backend stack, app framework) are still being evaluated, so the diagram below describes responsibilities rather than specific implementations.

```mermaid
flowchart LR
    subgraph collar["Collar device"]
        gnss["GNSS receiver"]
        mcu["MCU + firmware"]
        radio["Wireless radio"]
        power["Battery + power management"]
        gnss --> mcu
        power --> mcu
        mcu --> radio
    end

    backend["Backend / telemetry service"]
    app["Companion app"]

    radio -- "position + device telemetry" --> backend
    backend -. "configuration updates" .-> radio
    backend -- "live location, history, alerts" --> app
    app -- "safe zones, device settings" --> backend
```

| Component | Responsibility |
| --- | --- |
| **Collar hardware** | Small, lightweight, weather-resistant device worn on the collar. Combines a GNSS receiver, microcontroller, wireless radio, battery, and charging circuitry. |
| **Firmware** | Acquires position fixes, manages power states, buffers data while offline, and reports location and device telemetry (battery level, signal quality) to the backend. |
| **Backend / telemetry service** | Ingests and stores location data, evaluates geofences, triggers alerts, and exposes an API for clients. Hosted by the project, with an open-source codebase. |
| **Companion app** | Shows live location and history on a map, manages safe zones, delivers notifications, and configures the device. |

### Open design questions

These are the main decisions to settle in Phase 1. Input is welcome (see [Contributing](#contributing)).

- **Connectivity:** cellular (e.g. LTE-M or NB-IoT), LoRaWAN, BLE, or a combination. The trade-offs are range, coverage, power consumption, and recurring cost: cellular requires a SIM and data plan, while LoRaWAN depends on gateway coverage.
- **Microcontroller and GNSS module:** power profile, time to first fix, availability, and openness of the toolchain.
- **Power budget:** battery chemistry and capacity versus size and weight, and target battery life at a given reporting interval.
- **Device protocol and backend stack:** transport and message format between device and server, and storage for time-series location data.
- **App platform:** native versus cross-platform, and whether a web client should come first.
- **Enclosure:** size, weight, ingress protection, collar attachment, and ease of manufacturing.

## Research

Phase 1 findings and trade-offs behind the hardware and backend choices. Each subsection below summarizes a research document in the `research/` directory.

### Hardware

Early Phase 1 findings and component trade-offs used to inform hardware selection and power budgeting. For the full analysis—including datasheet power tables, battery-life math, regional cellular caveats, antenna/enclosure constraints, and prototyping dev kits—see [research/hardware-research.md](research/hardware-research.md). For how these targets compare with commercial trackers (Tractive, Fi, PitPat, Garmin, AirTag) on weight, battery, cost, and lock-in, see [research/COMPARISONS.md](research/COMPARISONS.md).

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

### Backend and database

The Phase 1 / MVP backend stack is **Gleam on the BEAM** with **PostgreSQL / TimescaleDB + PostGIS**. TimescaleDB + PostGIS was chosen over ClickHouse, QuestDB, InfluxDB, and VictoriaMetrics because it keeps append-heavy time-series telemetry (hypertables), geodetic geofencing (PostGIS `GEOGRAPHY` on WGS 84), and ACID relational state (devices, safe zones, zone state, and alerts) in a single database, so telemetry ingestion, deduplication, geofence evaluation, and alert creation run in one transaction. The BEAM's lightweight processes and OTP supervision suit concurrent telemetry ingestion and live WebSocket fan-out, and Gleam adds static typing plus a native PostgreSQL driver (`pog`). The stack is validated in the containerized [`backend/`](backend/README.md) prototype; the device ingress protocol, authentication, and scaling remain open. For the full database comparison, runtime evaluation, and open questions, see [research/backend-and-database.md](research/backend-and-database.md).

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

### Phase 1: Architecture and hardware selection

- [ ] Define requirements: battery life, size and weight, range, and location accuracy
- [ ] Evaluate connectivity options and choose an approach
- [ ] Select the microcontroller, GNSS module, and power components
- [ ] Define the device-to-backend protocol and data model
- [ ] Document architecture decisions and their trade-offs

### Phase 2: Hardware prototype and firmware MVP

- [ ] Build a prototype from development kits
- [ ] Design and assemble the first custom PCB revision
- [ ] Implement firmware for position acquisition, power management, and data reporting
- [ ] Measure power consumption and validate battery life estimates

### Phase 3: Backend and companion app MVP

- [ ] Implement telemetry ingestion and storage
- [ ] Implement geofencing and alerting
- [ ] Build the companion app: live map, location history, safe zone management, and notifications
- [ ] Deploy and operate the hosted backend service

### Phase 4: Field testing, enclosure, and initial release

- [ ] Design the enclosure, including weatherproofing and collar attachment
- [ ] Field-test with real pets across different environments
- [ ] Publish hardware design files, bill of materials, and a build guide
- [ ] Tag the first release

## Contributing

The project is in its early design phase, which makes this the best time to shape its direction. We are especially interested in:

- Feedback on the architecture and the open design questions above
- Experience with low-power GNSS, cellular or LoRa radios, and battery-powered wearables
- Use cases and feature requests from pet owners
- Prior art and related open-source projects worth learning from

To share ideas, ask questions, or start an architecture discussion, open an issue at [github.com/lambdaclass/pet-tracker/issues](https://github.com/lambdaclass/pet-tracker/issues). Contribution guidelines will be added once there is code to contribute to.

## License

This project is licensed under the MIT License. The license applies to the entire project, including hardware design files, firmware, backend, and companion app.
