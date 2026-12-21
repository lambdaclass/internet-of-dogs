+++
title = "Internet of Dogs"
description = "Open-source hardware and app for real-time GPS pet tracking: a Rust collar firmware, an Elixir backend on TimescaleDB + PostGIS, and an OpenStreetMap web app, with no mandatory subscription and no lock-in."
template = "index.html"

[extra]
status_badge = "Active prototype · hardware bring-up underway"
headline = "An open GPS tracker for dogs, from collar to cloud"
lede = "Internet of Dogs is open-source hardware and software for real-time GPS pet tracking: Rust collar firmware, an Elixir backend on TimescaleDB + PostGIS, and an OpenStreetMap web app. No closed cloud, no mandatory subscription, and location data that belongs to the owner."
hero_caption = "Concept render, not a photograph: the dev-kit prototype enclosure for the LILYGO T-SIM7080G-S3 and an 18650 cell. It has not been printed yet, it differs from the CAD in places, and a custom PCB in a compact IP67 enclosure replaces it in milestone H2."
tech = ["Rust #![no_std] + Embassy", "ESP32-S3 · SIM7080G · AXP2101", "Elixir / Phoenix", "TimescaleDB + PostGIS", "OpenStreetMap PWA", "TLA+ · golden vectors", "MIT licensed"]
hero_image_alt = "Concept render of a black, rounded rectangular enclosure labeled “LILYGO T-SIM7080G-S3, 18650 battery, PETG case”, with a USB-C port, a light-gray square window, and strap slots."

[extra.features]
eyebrow = "Why Internet of Dogs"
title = "A tracker you can inspect, own, and repair"
lede = "Most GPS pet trackers are closed systems: proprietary hardware, opaque firmware, a cloud you cannot inspect, and a subscription the device needs to do anything useful. If the vendor changes its pricing or shuts down its servers, the tracker stops working, and your pet's location history is effectively a map of where you live and walk every day."

[extra.architecture]
eyebrow = "System architecture"
title = "Four parts, one open contract"
lede = "The collar wakes, takes a GNSS fix, and uploads JSON batches over HTTPS. The backend stores them, evaluates safe zones and battery levels, raises alerts, and returns the collar's current configuration on each response. The companion app shows it all on a map."
verification_title = "Verification & formal methods"
verification_lede = "Firmware and backend are separate codebases in different languages. Three layers, all running in GitHub Actions CI, keep them honest with each other."

# The data-flow figure. The template appends a link to protocol/ after `caption`.
[extra.architecture.flow]
collar = "Collar"
collar_parts = "GNSS · MCU + firmware · LTE-M / NB-IoT radio · battery + PMU"
collar_to_backend = "position + device telemetry"
backend_to_collar = "configuration updates"
backend = "Backend"
backend_parts = "Phoenix · TimescaleDB · PostGIS"
backend_to_app = "live location, history, alerts"
app_to_backend = "safe zones, device settings"
app = "Companion app"
app_parts = "OpenStreetMap PWA"
caption = "Responsibilities and data flow between the collar, the backend, and the companion app. The collar-to-backend wire contract is specified in"

[extra.cta]
title = "Help shape it early"
text = "Feedback on the architecture and open design questions, experience with low-power GNSS, cellular or LoRa radios and battery-powered wearables, use cases from pet owners, and prior art are all welcome."

[[extra.pillars]]
icon = "eye"
title = "Transparent"
text = "Firmware, backend, web app, wire protocol, formal model, and enclosure CAD are published as open source under the MIT License, which covers the hardware design files too."
detail = "Schematics, PCB layout, and a bill of materials are planned with the custom board in milestone H2."

[[extra.pillars]]
icon = "shield"
title = "Privacy-first"
text = "Location data belongs to the owner. Every dashboard endpoint requires an owner session and returns only that owner's devices, and sign-in is Google or Apple only, with no passwords."
detail = "Sharing on the community pet map is opt-in, defaults to “Lost only”, offers a ~150 m approximate position, and is served only from a separate public projection."

[[extra.pillars]]
icon = "unlock"
title = "No lock-in"
text = "An open protocol, open data formats, and an open-source backend keep your data portable. No vendor subscription is required to use the device or the software."
detail = "With a cellular radio you still need a data plan, from a carrier of your choice."

[[extra.pillars]]
icon = "wrench"
title = "Hackable"
text = "Built to be understood, repaired, modified, and extended. Firmware logic lives in portable Rust crates that build and test on an ordinary computer; only a thin board crate touches the ESP32-S3."
detail = "A community simulator drives the real backend and map, so you can try it with Docker and no collar."

[[extra.components]]
icon = "collar"
title = "Collar hardware"
role = "A small, weather-resistant device on the collar: GNSS receiver, microcontroller, wireless radio, battery, and charging."
today = "LILYGO T-SIM7080G-S3 dev kit (ESP32-S3, SIM7080G LTE-M/NB-IoT + GNSS, AXP2101 PMU). Bring-up on one physical board is underway; a custom PCB is planned for H2."
link = "hardware/enclosure/prototype/README.md"
link_label = "Enclosure draft"

[[extra.components]]
icon = "chip"
title = "Rust firmware"
role = "Acquires fixes, manages power states, buffers data offline, and reports location and device telemetry."
today = "Rust #![no_std] on esp-hal + esp-rtos with the Embassy executor: no heap, no unsafe. Deep sleep, a power-loss-safe SPI flash queue, two hardware watchdogs, and dual-slot OTA with automatic rollback (not yet run on silicon)."
link = "firmware/README.md"
link_label = "firmware/"

[[extra.components]]
icon = "server"
title = "Backend"
role = "Ingests and stores telemetry, evaluates geofences, raises alerts, and serves the API."
today = "Elixir on the BEAM (Phoenix, Bandit, Ecto) with TimescaleDB + PostGIS: ingestion, deduplication, geofence evaluation, and alert creation in one transaction. Web Push and signed webhooks deliver alerts."
link = "backend/README.md"
link_label = "backend/"

[[extra.components]]
icon = "map"
title = "Companion PWA"
role = "Shows live location and history on a map, manages safe zones, and delivers notifications."
today = "A web app on OpenStreetMap, served by the backend: live location, history, circle and polygon safe-zone editing, alerts, and a read-only community pet map. No service worker yet."
link = "backend/README.md#live-map"
link_label = "Live map docs"

[[extra.verification]]
code = "V2"
title = "Shared protocol golden vectors"
text = "The collar-backend wire contract is specified once. Its golden vectors are read by both the firmware's cargo test and the backend's mix test, so neither side can change the contract alone."
link = "protocol/README.md"

[[extra.verification]]
code = "V4"
title = "Deterministic fault simulator"
text = "A seeded, reproducible end-to-end simulation runs the firmware logic on the host against the real Compose backend, on every pull request and nightly (host-sim vopr)."
link = "firmware/README.md#deterministic-fault-simulation-host-sim-vopr"

[[extra.verification]]
code = "V5"
title = "TLA+ model of the upload protocol"
text = "TLC model-checks the upload protocol within stated bounds, and deliberately broken variants must fail, showing the checks are not vacuous."
link = "formal/README.md"

[extra.status]
eyebrow = "Current status & bring-up"
title = "An active prototype, verified step by step"
lede = "“Prototype” here means implemented in the repository and exercised by tests and simulators, not yet validated in the field. Hardware bring-up runs by hand on one physical LILYGO T-SIM7080G-S3, not in CI."
# The template renders: note_roadmap ROADMAP.md(link) note_changelog CHANGELOG.md(link).
note_roadmap = "Milestones and acceptance criteria live in"
note_changelog = "; what has landed is in"
works = [
  "Firmware milestones M0–M6 in software: wake-cycle state machine, SIM7080G and AXP2101 drivers, deep sleep, dual-slot OTA with SHA-256 read-back and rollback, verified on the host, in simulators, and by a Docker Xtensa build.",
  "Bench bring-up on one physical board, by hand: on-target self-tests, AXP2101 charging and register readback, SPI flash mount, a hardware watchdog reset, the boot-loop breaker, and state kept across deep sleep.",
  "A live LTE Cat-M1 attach with PDP context activation, and a first outdoor GNSS fix (TTFF 28.0 s, 6 satellites in view).",
  "The backend and web app: Google and Apple sign-in, per-owner tenant isolation, circle and polygon safe zones, Web Push and HMAC-signed webhooks.",
  "An opt-in community pet map with P0 location-privacy hardening, plus a community simulator you can run with Docker and no collar.",
  "Golden vectors, the fault simulator, and the TLA+ model, all running in GitHub Actions CI.",
]
pending = [
  "The provisioned cellular upload (HTTP/TLS) wake loop on silicon: the physical collar has a GNSS fix but has not uploaded one yet.",
  "An OTA update and rollback on silicon.",
  "Deep-sleep power profiling, and the 1,000-wake and 72 h hardware soaks.",
  "The rest of backend milestone B2: rate limiting, a CORS allowlist, and a cutoff for token-less legacy collars.",
  "Location-privacy phases P1 (home privacy zones) and P2 (anti-scraping).",
  "A custom PCB and a production IP67 enclosure (H2).",
  "Field trials (H3).",
]
+++

### Try it without a collar

A simulator drives the real backend and web map with several owners' pets. You need Docker with Compose v2 and Python 3 (standard library only, nothing to install). From the repository root:

```sh
cd backend
DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d --wait
python3 scripts/simulate_community.py
```

Then open `http://localhost:8080/` and click a demo owner to sign in with one click (a demo login that exists only with `DEMO_MODE=true`). Stop the stack with `docker compose down -v`, which also deletes the demo database. The [live demo guide](https://github.com/lambdaclass/internet-of-dogs/blob/main/docs/live-demo.md) has the full walkthrough.
