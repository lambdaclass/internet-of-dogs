+++
title = "Keeping collar and backend in sync: golden vectors, fault simulation, and TLA+"
description = "The collar firmware is Rust, the backend is Elixir, and they share one wire contract. Three layers keep them honest with each other: shared golden vectors, a seeded end-to-end fault simulator, and a model-checked TLA+ specification of the upload protocol."
date = 2026-12-21
[taxonomies]
tags = ["verification", "protocol", "formal-methods", "firmware", "backend"]
+++

A GPS tracker is a distributed system with one very unreliable node. The collar sleeps between wakes, loses coverage, runs on a battery, and can lose power at any moment. The backend has to make sense of whatever arrives. In Internet of Dogs, those two halves are written in different languages: the collar firmware is Rust `#![no_std]`, and the backend is Elixir on the BEAM. This post covers how we keep them in agreement.

<!-- more -->

## One contract, two implementations

The collar reports to the backend with **JSON batches over HTTPS** (`POST /api/v1/telemetry/batch`), and the backend's current configuration rides back on each response. Request and response keep remote mode switching simple, with no message broker. A persistent MQTT session would not survive the collar's deep sleep anyway.

Around that exchange sits a lot of shared detail: the shape of telemetry requests, upload responses with the piggybacked configuration, configuration bounds, battery tiers, and status codes. If the firmware and the backend ever disagree on any of it, a collar in the field could send data the backend rejects, or misread a configuration it should have applied.

When the collar cannot reach the backend, it keeps fixes in a power-loss-safe queue in its SPI NOR flash, which drops the oldest fix when full, and uploads them later. On the other side, the backend runs telemetry ingestion, deduplication, geofence evaluation, and alert creation in a single database transaction.

Three verification layers cover this contract, and each answers a different question:

| Layer | Question it answers | Runs |
| --- | --- | --- |
| **V2:** shared golden vectors | Do both sides agree on the bytes? | Both test suites, in CI |
| **V4:** deterministic fault simulator | Does the whole system behave under faults, end to end? | Every pull request and nightly |
| **V5:** TLA+ model | Is the upload protocol itself sound, across every behavior within the model's bounds? | CI |

## V2: one specification, golden vectors on both sides

The wire contract is specified **once**, in [protocol/README.md](https://github.com/lambdaclass/internet-of-dogs/blob/main/protocol/README.md). Next to it, `protocol/vectors/` holds golden test vectors: concrete examples of requests and responses with their expected interpretation.

Both implementations read the same vector files. The firmware's `cargo test` checks them in Rust, and the backend's `mix test` checks them in Elixir:

```sh
# Firmware host tests, including the protocol vectors
cd firmware && cargo test --workspace

# Backend tests (mix test) in the Dockerfile's test stage, from the repository root
docker build -f backend/Dockerfile --target test .
```

The effect is that **neither side can change the contract alone**. Changing a bound or a status code on one side fails that side's tests until the specification and the vectors change too, and then the other side's tests fail until it catches up.

One limitation is worth naming: the Rust and Elixir types are still written by hand. The vectors catch drift between them, but they do not generate either implementation.

## V4: a deterministic, seeded fault simulator

Golden vectors check single messages. They say nothing about what happens over many wakes, with a live database, when things go wrong. That is the job of the V4 fault simulator, `host-sim vopr`.

It runs the **firmware logic on the host** against the **real backend**, running in its Docker Compose stack, and injects faults along the way. This is possible because of how the firmware is structured: all domain and driver logic lives in portable crates that build and test on an ordinary computer, and only a thin board crate touches the ESP32-S3. The simulator exercises the same code that runs on the collar, not a re-implementation of it.

The simulation is **seeded and deterministic**, so a run is reproducible: the same seed replays the same run, which turns a rare failure into a bug you can investigate. It runs on every pull request and nightly in GitHub Actions. The reasoning behind the design, including why it drives the real firmware and backend and how it stays reproducible, is in [research/deterministic-fault-simulation.md](https://github.com/lambdaclass/internet-of-dogs/blob/main/research/deterministic-fault-simulation.md).

## V5: a TLA+ model of the upload protocol

Tests and simulations sample behaviors. A model checker explores them exhaustively, within limits. The V5 milestone adds a [TLA+ model of the upload protocol](https://github.com/lambdaclass/internet-of-dogs/blob/main/formal/README.md) that **TLC**, the TLA+ model checker, checks within stated bounds.

Two details make this more than a box to tick:

- **The bounds are explicit.** A model-checking result holds for the configuration that was checked, not for every possible size. Stating the bounds says exactly what was verified.
- **Deliberately broken variants must fail.** Alongside the real model are variants with known flaws, and the check passes only if TLC rejects each of them. A property that never fails might be vacuous; a property that catches a planted bug is doing real work.

## What this does not cover

These layers make the collar-backend contract hard to break by accident, but they are not the whole story:

- None of them runs on the physical collar. Hardware bring-up is a separate, manual track, and the provisioned cellular upload over HTTP/TLS has not run on silicon yet (see the [bring-up post](@/blog/first-bench-bring-up-lte-gnss.md)).
- The protocol itself still has open questions: a more compact encoding for constrained links, and protocol versioning.
- [ROADMAP.md](https://github.com/lambdaclass/internet-of-dogs/blob/main/ROADMAP.md) keeps a list of the known verification gaps, next to the trust model.

If you have experience with model checking, deterministic simulation, or protocol design for constrained devices, we would like to hear from you. [Open an issue](https://github.com/lambdaclass/internet-of-dogs/issues) to start a discussion.
