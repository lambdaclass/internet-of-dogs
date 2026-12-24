# Deterministic Fault Simulation (V4) Research and Design

Design rationale for `host-sim vopr`, the seeded end-to-end fault simulator of milestone V4: why it drives the real firmware and the real backend through a fault proxy, how it stays bit-for-bit reproducible against a live database, how its faults and invariants avoid passing vacuously, and how it sits between the V2 protocol vectors and the V5 TLA+ model.

> **Status:** design-rationale document for a delivered milestone. V4 is `Done` in [ROADMAP.md](../ROADMAP.md). This document records why the simulator looks the way it does; it is not a user guide.
>
> **Verification:** code facts are read from `main` at `345ec91` (`firmware/tools/host-sim/src/vopr/`, `tests/vopr_mock.rs`, `.github/workflows/ci.yml`, `.github/workflows/vopr-nightly.yml`). V4 landed in [PR #23](https://github.com/lambdaclass/internet-of-dogs/pull/23) (merge `5f8f646`). [PR #26](https://github.com/lambdaclass/internet-of-dogs/pull/26) (`178098a`) gave `host-sim` an owner session after the owner-authentication work of [PR #20](https://github.com/lambdaclass/internet-of-dogs/pull/20) and turned CI `vopr-e2e` green. V5 landed in [PR #28](https://github.com/lambdaclass/internet-of-dogs/pull/28). Timings, hashes and sweep counts are quoted from [CHANGELOG.md](../CHANGELOG.md), where they were measured locally; they are not re-measured here. The proxy was a TCP server on 127.0.0.1 at that commit; Phase 6 of the firmware simplification moved it in process without changing any trace. Sections 1, 2.2, 2.3, 2.4 and 4 describe the simulator as it is now.
>
> **Related documents:**
>
> - [firmware/README.md](../firmware/README.md#deterministic-fault-simulation-host-sim-vopr): how to run `host-sim vopr`, the proxy actions, the five fault profiles, every invariant, the CLI options, the failure output, and what VOPR does not cover. None of that is repeated here.
> - [formal/README.md](../formal/README.md): the V5 TLA+ model, its bounds, fairness assumptions F1-F8, and the spec-to-code mapping.
> - [firmware-architecture.md](firmware-architecture.md): the firmware decisions VOPR exercises (flash queue, wake cycle, upload accounting, configuration adoption).
> - [ROADMAP.md](../ROADMAP.md): the trust model, gap 6 (closed by V4, plus the firmware finding filed under it), and the V4 and V5 acceptance criteria.

## 1. Architecture: real stack, fault proxy, independent oracle

```mermaid
flowchart LR
    seed["Seed (u64)"] --> prng["Seeded PRNG<br/>SplitMix64 + xoshiro256**<br/>Rng::derive(seed, stream, index)"]
    prng --> sched["Workload and fault schedule<br/>workload.rs, generated up front"]
    sched --> collar["Real firmware stack<br/>tracker-core run_wake_cycle<br/>storage over SimNorFlash<br/>RtcState image, ModemSession"]
    collar -->|"batch bodies and answers, in process"| proxy["Seeded fault proxy<br/>proxy.rs"]
    prng --> proxy
    proxy -->|"real HTTP/1.1 over TCP:<br/>forward, delay, duplicate, PATCH"| backend["Real backend<br/>Elixir + TimescaleDB + PostGIS<br/>or MockBackend with --mock"]
    sched --> api["BackendApi<br/>provisioning, owner PATCHes, reads"]
    api --> backend
    collar -->|"flash scans, RtcState counters"| oracle["Independent reference oracle<br/>oracle.rs"]
    proxy -->|"commit log in backend order"| oracle
    api -->|"GET history, alerts, config"| oracle
    oracle --> verdict["Invariants and<br/>SHA-256 trace hash, trace.rs"]
```

### 1.1 Why drive the real cross-language boundary

Before V4, the firmware's view of the backend in CI was `host-sim e2e --mock`, an in-process model written in Rust on the firmware side, and the backend's view of the collar was `simulate_collar.py`. Each side was checked against a model of the other written by the same team that wrote the code under test. V4 instead sends firmware-encoded batches (`sim7080g` encoder, `ModemSession`, `run_wake_cycle`) as real HTTP/1.1 requests over TCP into the backend service, which decodes them and commits them in PostgreSQL transactions. That path contains failure classes no in-process mock reproduces faithfully:

- **Serialization and framing.** JSON shapes, number formatting, HTTP framing, and the piggybacked `"config"` member are parsed by the other language's real parser. [PR #13](https://github.com/lambdaclass/internet-of-dogs/pull/13) had to align the batch envelope (`{"device_id", "points"}`) between the two sides, which is exactly the kind of drift a same-language mock hides.
- **Database semantics.** `PRIMARY KEY (device_id, recorded_at)` is what turns a retry into a `409`; the device row lock (`FOR NO KEY UPDATE`, now in `backend/lib/internet_of_dogs/db/devices.ex`) serializes ingestion against configuration updates; PostGIS `GEOGRAPHY` decides the geofence; the domain layer rejects `recorded_at` more than 5 minutes in the future. A mock can only restate these rules.
- **API contract drift.** When [PR #20](https://github.com/lambdaclass/internet-of-dogs/pull/20) put `POST /api/v1/devices` behind an owner session while V4 was in review, `vopr-e2e` went red with `401` on `5f8f646`. The mock had no notion of owner sessions at that point (they were added to `mock_backend.rs` by [PR #26](https://github.com/lambdaclass/internet-of-dogs/pull/26)), so only the live job could see the change.

CI then re-checks the database with `psql`, below the API: if `GET /history` ever deduplicated on read, the oracle could be fooled, but a row count that differs from the run's report could not.

The cost is that the backend is no longer under the simulator's control (section 2), and that the remaining simulated parts (the modem's network, TLS and timing; physical flash and RTC memory) stay simulated, as listed in the firmware README.

### 1.2 Why the oracle is independent of `MockBackend`

`vopr/oracle.rs` never imports `mock_backend`. It replays the proxy's commit log (every batch that reached the backend, in backend order, with the backend's real status) through its own model of the backend's `ingest.ex` (deduplication on `recorded_at`, points sorted oldest first within a batch) and its own geofence and battery-tier state machine, and it learns what was durably queued from flash scans of the raw `SimNorFlash` bytes, not from the firmware's own report.

If the oracle reused the mock's logic, a `--mock` run would compare the mock against itself: a rule both got wrong would pass silently. Keeping three independent statements of the backend's rules (the backend code, `MockBackend`, and the oracle) means a mock-only run still compares two independent models, and a live run compares the oracle with the real backend code. The price is maintenance: a change to a deduplication or alert rule must be made in all three, plus the TLA+ model. A missed update shows up as a failing VOPR run, which is the intended failure mode.

### 1.3 Why every dashboard call goes through `BackendApi`

Provisioning (owner registration, device and safe-zone creation), the schedule's owner `PATCH`es, and the final `GET /history`, `GET /alerts` and `GET /config` all go through the typed `BackendApi` client. When owner sessions arrived, [PR #26](https://github.com/lambdaclass/internet-of-dogs/pull/26) put most of its change into `backend_api.rs` and `mock_backend.rs`. The simulator core only threaded the session through. The one exception was the proxy, then a TCP server with its own HTTP code: it issues `PATCH`es at exact request boundaries (section 2.4), and therefore had to carry the owner session as well. Now that it runs in process, it forwards batches and sends its `PATCH`es through `BackendApi` too. The evidence that the boundary held is the trace: at #26's branch commit the five curated seeds produced the same trace hashes as before (CHANGELOG), because the session token never left `BackendApi` and the proxy's `Authorization` header (today, `BackendApi` alone). `vopr_different_seeds_produce_different_trace_hashes` also asserts that no trace line contains `ptk_`, `pts_` or `device_id`.

## 2. Bit-identical determinism against a live database

TigerBeetle's VOPR owns the whole world: network, storage and clock are simulated inside one process, so determinism holds by construction. Here the backend is a BEAM VM and a PostgreSQL server in other processes. Their clocks, schedulers, UUID generation and connection pools cannot be seeded. V4 therefore does not try to make the backend deterministic. It makes the *trace* contain only what the seed and the code under test determine, and it constrains the harness so that the backend's nondeterminism cannot change what the trace observes. Four rules do this.

### 2.1 A fixed logical epoch, never the wall clock

Every collar timestamp is an offset from `DEFAULT_EPOCH_UNIX = 1_775_001_600` (2026-04-01T00:00:00Z). The value satisfies both sides at once:

- **Firmware floor.** `sim7080g::MIN_VALID_UNIX_TIME` (2026-01-01) rejects earlier GNSS times as rollover artifacts. `Runner::start` refuses an `--epoch-unix` less than one day after that floor.
- **Backend ceiling.** The backend rejects `recorded_at` more than 5 minutes ahead of its own clock. An epoch in the past keeps every valid generated fix valid whenever the run happens. Malformed fixes use the opposite trick: `FUTURE_FIX_BASE = 4_000_000_000` (2096-10-02) is rejected with `400` on any realistic wall clock.

`SystemTime::now()` appears in VOPR only to make hardware ids unique on a shared database, to pick random seeds, and to report elapsed time. None of these enters the trace.

### 2.2 Canonical normalization of the trace

Trace lines are ASCII, in event order, and logical only: wake numbers, time offsets (`t=<recorded_at - epoch>`), statuses, proxy actions, patches, releases, and at the end the stored rows and alerts read back from the backend. Rows are sorted by `recorded_at` with coordinates as integer microdegrees (`proxy::microdegrees`), so floating-point formatting from PostgreSQL and from the mock cannot differ. Alerts are sorted by the triggering point's `recorded_at` and type. What the backend assigns per run is never recorded: device, zone and alert UUIDs, the `ptk_` device token, the owner account and its `pts_` session token, `received_at`, `created_at`.

Measured consequences (CHANGELOG):

- In #23, the five curated seeds gave **identical hashes against `--mock` and against the live Compose backend**.
- [PR #26](https://github.com/lambdaclass/internet-of-dogs/pull/26) (harness-only auth change) left the hashes unchanged.
- [PR #22](https://github.com/lambdaclass/internet-of-dogs/pull/22) changed the firmware under test (sleep after an adopted config, multi-record `ConfigStore`) and produced new hashes.

The hash therefore works as a fingerprint of firmware and backend behavior under a seed, not of the environment. Since Phase 6 of the firmware simplification, the hashes of the five curated seeds at 50 wakes are pinned in `GOLDEN_TRACE_HASHES` (`tests/vopr_mock.rs`), so `cargo test` fails when one changes. A pure refactor must leave them alone; the table is updated only when the new behavior is intended. The hashes of other seeds are gated only by the determinism re-run.

### 2.3 Deterministic primitives

`vopr/prng.rs` (`#![forbid(unsafe_code)]`) implements SplitMix64 seeding (checked against reference outputs), `xoshiro256**`, and Lemire's unbiased bounded integers. The trace is hashed with `storage::sha256`, the firmware's own SHA-256 (the `sha2` crate, checked against the NIST vectors). Two choices matter:

- **Independent decision streams.** `Rng::derive(seed, stream, index)` builds a fresh generator per decision (`SCHEDULE`, `PROXY` per request sequence number, `BACKLOG`). Changing how many numbers one consumer draws, for example by adding a proxy action, never shifts the schedule another consumer sees.
- **No external crate for the random numbers.** A general-purpose RNG crate does not promise a stable output stream across versions (`rand`'s `StdRng` documents that it is not reproducible across releases), so a dependency bump could silently change every seed's run. Writing the generator in-tree (under 200 lines) pins the stream to the repository's own history. SHA-256 is a fixed function, so a crate is safe there. `host-sim` as a whole is not dependency-free: it uses `serde` and `serde_json` for the backend's JSON and `ureq` for HTTP, and neither affects what a seed means.

Along the same line, `src/vopr/` uses only `BTreeMap` and `BTreeSet`, never `HashMap` or `HashSet`, whose iteration order is randomized per process.

### 2.4 Deterministic interleaving inside the trace, real contention outside it

The proxy runs in process, on the collar's own thread: an upload is a call that returns once the proxy has picked its action and, if it forwards, the backend has answered. Only that hop to the backend is a socket. Delays are counted in wakes (`hold504->wN`, `relay201->wN`, `dup-late->wN`), released at wake boundaries, never by timers. There is no `thread::sleep` in `src/vopr/`. Configuration `PATCH`es that race uploads are placed at fixed request boundaries: right before forwarding a batch, or between two batches of one wake. The order of every event is a function of the seed.

True concurrency cannot be hashed: which of two simultaneous requests wins PostgreSQL's row lock is decided by the OS scheduler. `run_concurrency_smoke` (`--concurrency-check`) therefore runs separately, on its own device: 10 rounds in which a `PATCH .../config` and a one-point `POST` are released together by a `std::sync::Barrier`. The check accepts either order (the upload must see version `r` or `r + 1`) and fails on any `5xx` or lost or duplicated point. Which side won is reported as a count, never hashed. The trade-off is explicit in ROADMAP: inside the hashed run, interleavings are sampled only at request granularity. Exhaustive interleavings of one owner change against uploads come from V5, within its bounds.

## 3. Fault modeling and anti-vacuity

### 3.1 Accounting invariants that cannot pass at zero

`eviction-accounting` and `malformed-isolation` compare counters (`RtcState::dropped_queue_full`, `dropped_malformed`) with what the oracle saw. If no eviction and no malformed fix ever happens, both pass at `0 == 0` and prove nothing. A wake queues at most one fix, so a 50- or 60-wake run cannot fill the default 8-sector queue on its own (2 sectors already hold 204 fixes). One profile is therefore shaped to force the event: a 2-sector partition is pre-filled with a backlog to just below capacity, then an outage makes the queue evict a whole page. Malformed fixes are real backend rejections (2096 timestamps answered with `400`), not harness labels, so `malformed-isolation` exercises the firmware's one-fix-at-a-time isolation path.

The anti-vacuity check is itself a test: `vopr_all_five_profiles_pass_against_mock` asserts that, across the curated seeds, every proxy action fired, evictions and malformed drops are non-zero in both the oracle and `RtcState`, every tear mode was hit, stale geofence and battery points and `409` duplicates occurred, and alerts were raised. Power cuts the wake never reaches are counted as missed, not as hits. In the measured nightly-style run (30 seeds x 60 wakes), 408 fixes were evicted, 49 malformed fixes were dropped, and the three tear modes hit 66, 54 and 57 times.

### 3.2 A geometric margin instead of geodesy in the oracle

The Home zone is a 150 m circle. Positions are generated 0 to 110 m north of `HOME` (inside) or 200 to 500 m north (outside). The oracle's geofence state machine is fed the generation-time label (`inside`) and never computes a distance. PostGIS evaluates the same points on the WGS 84 spheroid. Near the boundary, a spheroid, a sphere and a flat approximation can disagree, and a disagreement there would be a false VOPR failure that says nothing about delivery or deduplication. The 40 m and 50 m margins keep every point unambiguous for any reasonable model.

The cost is that VOPR cannot find boundary bugs (inclusive versus exclusive comparisons, rounding at the edge), and it uses only the circular Home zone, not the polygon zones of [PR #29](https://github.com/lambdaclass/internet-of-dogs/pull/29). Boundary precision belongs to backend tests that control geometry exactly, such as `backend/test/internet_of_dogs/domain/geofence_test.exs`, which generates points on polygon vertices and edges.

### 3.3 An oracle that fails closed

An oracle that never fails is indistinguishable from one that cannot. The final checks (`check_history`, `check_alerts`, `check_config_monotonic`, `check_counters`) are pure functions, so `vopr_oracle_catches_injected_violations` takes the real data of a `mix` run, confirms it passes, then mutates it and requires the named failure: a missing row and a duplicated row (`telemetry-exactly-once`), a fabricated row (`no-fabricated-rows`), an altered payload (`row-payload`), a leaked malformed fix, a regressed `config_version` (`config-monotonic`), and a missing, duplicated or retyped alert (`alerts-exactly-once`). This is the V4 counterpart of V5's eight `formal/broken/` variants. It shows that the checker detects violations, not that the seeds reach every firmware bug; that question belongs to mutation testing (V3, planned).

### 3.4 Fault phase, then a clean recovery tail

Safety invariants are checked through the whole run, faults included. Liveness cannot be: an adversary that drops every request forever makes "every fix is eventually stored" false for any protocol. V4 therefore splits the run. The fault phase stresses safety, then a fault-free tail (on the charger, at Home) must drain the queue, release everything the proxy holds, and converge the configuration within a bound computed when uploads resume (formula in the firmware README). This is the same assumption V5 states as F8, `FaultsEventuallyStop == <>[][~Fault]_vars`: liveness only for behaviors in which faults eventually stop. V4 adds a quantitative bound in wakes; V5 proves the qualitative property exhaustively within its state bounds. Neither says anything about a collar that never sees a fault-free period. In the measured 100-seed mock sweep after the last V4 change, no run used more than 70 % of its bound.

### 3.5 What V4 found: the one-request-per-wake stall

V4's main finding is a liveness gap in the firmware, filed under gap 6 in ROADMAP. With one upload request per wake (`max_batches_per_wake = 1`, or the Critical battery tier), a malformed fix in the oldest batch gets the whole batch a `400`. `flush_queue` would retry one fix at a time, but that isolation state is local to one wake and the wake has no request left, so every later wake re-sends the same full batch. No safety invariant breaks: nothing is lost or duplicated, the queue simply stops moving, which only a convergence check can see. Each ingredient already had an example test of its own in `tracker-core/tests/wake_cycle.rs` (`malformed_fix_is_isolated_and_dropped_without_blocking`, `critical_battery_skips_gnss_and_uploads_once`). The combination is the kind of cross-product a seeded generator reaches and hand-written scenarios rarely do.

V4 reported the gap rather than fixing it, and until the fix generated patches kept `max_batches_per_wake` in 2 to 6 so that runs did not keep failing on a known, reported gap. The firmware now sends up to 8 isolation requests per wake on top of the limit, and the generator's range includes 1. With the old `flush_queue` and that range, seed 59 of the mock (50 wakes) fails `bounded-convergence`; with the fix it passes. The V5 model does not follow the fix yet: `formal/gaps/gap6_one_request_per_wake.cfg` still describes the old firmware, keeps every guard enabled and must violate `EventuallyStored`. Once the model follows, that configuration will pass and `formal/scripts/check.sh` will fail on it, which is the signal to remove it.

## 4. CI budget and seed selection

| | PR job `vopr-e2e` (`ci.yml`) | Nightly `vopr-nightly.yml` |
| --- | --- | --- |
| Seeds | 5 curated (`0x5eed0000` to `0x5eed0004`), one per profile through `seed % 5` | 30 random (printed first), or one seed and profile by `workflow_dispatch` |
| Wakes | 50 | 60 |
| Extra checks | determinism re-run, concurrency smoke, `psql` row and device counts | the same |
| A failure means | this change (or infrastructure) broke the run | a new finding, with a replay command |

- **Stable gate, separate exploration.** A PR job that drew fresh random seeds could go red on a change that did not cause the failure. Fixed seeds keep a red `vopr-e2e` attributable to the PR. The fixed set still covers every profile on every PR, because the five seeds map to the five profiles. Exploration lives in the nightly sweep, where a failure is a finding: its step summary lists every seed, hash and failure block, and the `seed` and `profile` inputs replay one seed on CI.
- **Its own job, not part of `backend-e2e`.** The `psql` step requires the database to hold exactly the rows and devices the run reported, which holds only if VOPR is the only writer. `simulate_collar.py` and `simulate_community.py` in `backend-e2e` would break that. A parallel job also keeps PR latency flat and makes a failure point at one suite.
- **Simulation time is not the limit.** Locally, the whole CI command took 1.3 s of suite time and 30 seeds x 60 wakes took 8.1 s. Most of the job's time goes to building the Compose stack and the Rust code, not to the seeds. Large local sweeps hit a different limit: every request to the backend opens a new TCP connection. With the original TCP proxy, which added a second one per upload, a 400-seed mock sweep took 5.7 s of simulation but 3.5 minutes of wall time on macOS because of sockets in `TIME_WAIT`. Hence the README's advice to run local sweeps in batches of about 100 seeds.

## 5. How V4 complements V2 and V5

| | V2: golden protocol vectors | V4: seeded simulation, real code and database | V5: bounded TLA+ model checking |
| --- | --- | --- | --- |
| Checks | Byte-level agreement: the Rust encoder and parser and the backend decoder against the same `protocol/vectors/*.json`, including bounds, thresholds and status codes. | Real `tracker-core`, `storage` and `sim7080g` against the real backend, TimescaleDB and PostGIS under loss, delay, reordering, duplication, `5xx`/`429` storms, power cuts at flash operations, and config races. Exactly-once storage, monotonic and bounded convergence, alert counts. | Every behavior of an abstract model within bounds (189,295 distinct states). Safety, and liveness under F1-F8. Eight broken variants must fail; gap 6 must still be found. |
| Misses | Sequencing, state, persistence, faults: any one message can be right while the protocol is wrong. | Sampled, not exhaustive: only the seeds that run. No real modem, TLS or flash. Request-granular interleavings only. No boundary geometry, no polygon zones, no `max_batches_per_wake = 1`. | Bounded: 3 fixes, a 2-fix queue, 2 messages in flight, one owner change, one collar, one zone. Time abstracted. The model links to the code only through a hand-maintained table. |
| Finds | Encoding drift between the two languages. | Integration bugs in the real code: SQL, locking, serialization, accounting. | Design bugs in the protocol, including ones no seed happened to reach. |

Each layer covers a weakness of another. V5 can prove a property for every interleaving but cannot tell whether the code matches the model. V4 runs the code but only samples behaviors. V2 pins the bytes that both of them abstract away. All three still run on the host. Physical flash under power loss, RTC slow memory across deep sleep, and the real modem, network and TLS are left to the hardware milestones: H1 bench validation, the M4 1,000-wake soak, and the M6 72 h soak ([ROADMAP.md](../ROADMAP.md)).

## Sources

- In-repo, on `main` at `345ec91`: `firmware/tools/host-sim/src/vopr/` (`mod.rs`, `prng.rs`, `trace.rs`, `workload.rs`, `proxy.rs`, `oracle.rs`), `firmware/tools/host-sim/src/backend_api.rs`, `firmware/tools/host-sim/tests/vopr_mock.rs`, [ci.yml](../.github/workflows/ci.yml) (job `vopr-e2e`), [vopr-nightly.yml](../.github/workflows/vopr-nightly.yml), the backend's `db/devices` module (now `backend/lib/internet_of_dogs/db/devices.ex`), [formal/README.md](../formal/README.md).
- [CHANGELOG.md](../CHANGELOG.md): live and mock trace hashes, sweep timings and fault counts (measured locally, quoted here).
- Pull requests: [#13](https://github.com/lambdaclass/internet-of-dogs/pull/13), [#20](https://github.com/lambdaclass/internet-of-dogs/pull/20), [#22](https://github.com/lambdaclass/internet-of-dogs/pull/22), [#23](https://github.com/lambdaclass/internet-of-dogs/pull/23), [#26](https://github.com/lambdaclass/internet-of-dogs/pull/26), [#28](https://github.com/lambdaclass/internet-of-dogs/pull/28), [#29](https://github.com/lambdaclass/internet-of-dogs/pull/29).
- TigerBeetle's VOPR (Viewstamped Operation Replicator), the design this simulator follows: <https://github.com/tigerbeetle/tigerbeetle>.
