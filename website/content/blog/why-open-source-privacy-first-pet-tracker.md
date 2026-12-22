+++
title = "Why we are building an open-source, privacy-first GPS pet tracker"
description = "Most GPS pet trackers are closed systems that stop working when the vendor changes course. Here is why Internet of Dogs is open from the collar firmware to the backend, and what “privacy-first” means in the code today."
date = 2026-12-19
[taxonomies]
tags = ["project", "privacy", "open-hardware"]
+++

A GPS tracker on a dog's collar answers one urgent question: *where is my dog right now?* The answer has to arrive when it matters, and it reveals far more than the dog's position. Internet of Dogs is an open-source alternative to closed trackers: open hardware, open firmware, an open backend, and an open app. This post explains why, and what that means in the repository today.

<!-- more -->

## The problem with closed trackers

Most GPS pet trackers on the market are closed systems. The hardware is proprietary, the firmware is opaque, the cloud service cannot be inspected, and a monthly subscription is required before the device does anything useful.

That design has two consequences that owners rarely see up front:

- **The device depends on the vendor.** If the vendor changes its pricing or shuts down its servers, the tracker stops working.
- **Your location history is handled out of sight.** A pet's location history is effectively a map of where you live and where you walk every day, and closed services give you no visibility into how it is stored, processed, or shared.

## Four principles

Internet of Dogs is built around four principles. Each one is a design constraint, not a slogan, and each one already shapes the code.

### Transparent

Schematics, PCB layouts, enclosure files, firmware, backend, and app are all meant to be published as open source, and the MIT License covers the whole project, hardware design files included.

Today that means the Rust collar firmware, the Elixir backend, the web app, the collar-backend [protocol specification](https://github.com/lambdaclass/internet-of-dogs/blob/main/protocol/README.md), a TLA+ model of the upload protocol, the design research, and an unprinted [dev-kit enclosure CAD draft](https://github.com/lambdaclass/internet-of-dogs/blob/main/hardware/enclosure/prototype/README.md). Schematics, a PCB layout, and a bill of materials are planned with the custom board in milestone H2.

### Privacy-first

Location data belongs to the owner, and the backend code that stores and processes it is open to review. Concretely, the backend:

- signs owners in with Google or Apple only, with no passwords;
- isolates tenants: every dashboard REST and WebSocket endpoint requires an owner session and only ever returns that owner's devices;
- makes the community pet map **opt-in**, with new pets set to `Lost only`, so they appear to other owners only while explicitly reported lost.

The community map got particular scrutiny. Our [location-privacy research](https://github.com/lambdaclass/internet-of-dogs/blob/main/research/location-privacy.md) audited the original version and found real problems, including a SQL `LIMIT` oracle on the real location and the coupling of Live tracking to exact sharing. The first hardening phase, P0, is implemented:

- an explicit Lost report with an expiry, independent of the tracking mode;
- a materialized public projection that the community API reads exclusively;
- static, owner-keyed ~150 m anchors for approximate sharing, with change-only updates;
- an optional community handle instead of the account's display name.

A probe script, `privacy_probe.py --verify`, checks P0 in CI. Home privacy zones (P1) and anti-scraping measures (P2) are not implemented yet, and we would rather say so than imply otherwise.

### No lock-in

Open protocols, open data formats, and an open-source backend keep your data portable. The collar talks to the backend with JSON batches over HTTPS (`POST /api/v1/telemetry/batch`), and that wire contract is specified once, with golden test vectors both sides must pass.

No vendor subscription is required to use the device or the software. One honest caveat: if the final design uses a cellular radio, you still need a data plan, from a carrier of your choice. The backend is meant to be hosted by the project for convenience, with its full code published; there is no project-hosted deployment yet.

### Built to inspect and extend

The project is built to be understood, repaired, modified, and extended. The firmware is Rust `#![no_std]` with no heap and no `unsafe`, and all of its domain and driver logic lives in portable crates that build and test on an ordinary computer. Only a thin board crate touches the ESP32-S3's peripherals.

You do not need a collar to try the system. A community simulator drives the real backend and web map with several owners' pets; you need Docker with Compose v2 and Python 3:

```sh
cd backend
DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d --wait
python3 scripts/simulate_community.py
```

Then open `http://localhost:8080/` and click a demo owner. The [live demo guide](https://github.com/lambdaclass/internet-of-dogs/blob/main/docs/live-demo.md) walks through what each owner sees.

## Where the project stands

Internet of Dogs is an **active prototype**. In the README’s feature table, “prototype” means implemented in the repository and exercised by tests and simulators, not yet validated in the field.

- Real-time tracking, safe zones (circles and polygons), location history, battery alerts, and the community map are implemented and exercised with **simulated** collars.
- The firmware for milestones M0–M6 has landed in software, and bring-up on one physical LILYGO T-SIM7080G-S3 dev kit has started, including an LTE Cat-M1 attach and a first outdoor GNSS fix. The physical collar has **not** uploaded a fix to the backend yet.
- Battery life is still a model estimate: no current has been measured on hardware.
- The custom PCB, the production IP67 enclosure, and field trials are still ahead.

[ROADMAP.md](https://github.com/lambdaclass/internet-of-dogs/blob/main/ROADMAP.md) has what comes next, and [CHANGELOG.md](https://github.com/lambdaclass/internet-of-dogs/blob/main/CHANGELOG.md) has what has landed.

## How to help

The project is at an early stage, which makes this the best time to shape it. We are especially interested in feedback on the architecture and the open design questions (connectivity, power budget, app platform, enclosure), experience with low-power GNSS, cellular or LoRa radios and battery-powered wearables, use cases from pet owners, and prior art worth learning from.

[Open an issue](https://github.com/lambdaclass/internet-of-dogs/issues) to start a discussion.
