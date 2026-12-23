# Formal model of the collar-backend upload protocol (V5)

[InternetOfDogsProtocol.tla](InternetOfDogsProtocol.tla) is a TLA+ model of the
upload protocol between one collar and the backend (milestone V5 in
[ROADMAP.md](../ROADMAP.md)). TLC, the TLA+ model checker, explores every
behavior of the model within the bounds set in
[InternetOfDogsProtocol.cfg](InternetOfDogsProtocol.cfg). It checks that no behavior
violates the invariants and temporal properties listed below. Eight
deliberately broken variants show that the checks are not vacuous, and one
more configuration reproduces a known firmware gap.

| Path | Contents |
| --- | --- |
| `InternetOfDogsProtocol.tla` | The spec: constants, actions, fairness, invariants and temporal properties. |
| `InternetOfDogsProtocol.cfg` | The main TLC configuration: the model bounds, every guard enabled, every property checked. |
| `broken/*.cfg` | Eight variants, each with one guard of the real code disabled. TLC must reject each one with the violation named on its `\* EXPECT:` line. |
| `gaps/*.cfg` | Known firmware gaps, reproduced with every guard enabled. TLC must still find each one. |
| `scripts/check.sh` | Runs all of the above and fails unless every result is the expected one. |
| `Dockerfile` | The runner: an Eclipse Temurin 21 JRE and `tla2tools.jar` v1.7.4, checked against its SHA-256 (see [Toolchain pin](#scope-and-limitations)). |

The wire format itself (JSON shapes, `DeviceConfig` bounds, status codes) is
specified in [protocol/README.md](../protocol/README.md). This model keeps
only what matters for delivery, deduplication, configuration and alerts.

## What the model covers

**Collar** (one `device_id`; `run_wake_cycle` in `tracker-core` over the
flash queue in `storage`):

- a bounded FIFO flash queue that evicts the oldest fix when it is full;
- wakes that take at most one GNSS fix (none if GNSS fails), then flush the
  queue oldest first, in batches of at most `MaxBatchSize` fixes, for at
  most `MaxRequestsPerWake` requests;
- one HTTP exchange at a time, with a timeout;
- `201` and `409` pop the batch and reset the backoff. `400` on a multi-fix
  batch retries it one fix at a time, and `400` on a single fix drops that
  fix as malformed. A transient status (`5xx`, `429`) or a transport error
  keeps the batch and starts the backoff;
- a failed pop after an acknowledgement, and power loss during an exchange
  (RTC state, including the backoff, is lost; flash is kept);
- a piggybacked `config` is adopted only if its `config_version` is strictly
  newer than the one the collar runs.

**Network.** Requests and answers travel in two bags (multisets), so any
message can be delivered in any order. Requests and answers can be lost,
requests can be duplicated, and an answer to an exchange the collar no
longer waits for is discarded. `MaxInFlight` bounds the number of messages
in the network at once. The protocol carries no request id, so the collar
accepts any answer whose batch equals the batch it is waiting for, including
an answer to an earlier, identical request.

**Backend** (`POST /api/v1/telemetry/batch`, one transaction under the device
row lock):

- a batch with a malformed point is rejected whole with `400`, without
  `config`;
- otherwise each point, oldest first, is inserted unless its
  `(device_id, recorded_at)` row already exists. Each newly inserted point is
  evaluated against one safe zone and the battery tier, and both evaluators
  ignore a point older than their stored state;
- the answer is `201` if at least one point was inserted and `409` if all
  were duplicates. Both carry the current `config_version`;
- the owner can bump `config_version` (`PATCH /api/v1/devices/:id/config`)
  at any time until the last fix of the scenario is taken.

`recorded_at` values are the integers `1..MaxFixes`, taken in increasing
order. Each `Enable*` constant is one guard of the real code, and
`InternetOfDogsProtocol.cfg` enables all of them.

## Running the checks

### In Docker

This is what CI runs. From the repository root:

```sh
docker build -t internet-of-dogs-formal formal && docker run --rm internet-of-dogs-formal
```

The container runs `scripts/check.sh`: the main model, every broken variant,
then every known gap, with one line per configuration. It exits 0 only if the
main model passes, every broken variant is rejected with exactly its expected
violation, and every known gap is still reproduced. It exits 1 on any other
result, and 2 on a usage or setup error (for example a missing `java` or jar).
If `docker build` fails at the checksum step, see
[Toolchain pin](#scope-and-limitations).

To also get the Markdown summary that CI appends to the job summary, mount a
directory and pass `--summary-file`:

```sh
mkdir -p /tmp/formal-out
docker run --rm -v /tmp/formal-out:/out internet-of-dogs-formal --summary-file /out/summary.md
```

### Locally

You need Java 11 or later and `tla2tools.jar` (the image uses v1.7.4 from
<https://github.com/tlaplus/tlaplus/releases>). From the repository root:

```sh
TLA2TOOLS_JAR=/path/to/tla2tools.jar formal/scripts/check.sh
```

The script reads `TLA2TOOLS_JAR` (default `/opt/tla/tla2tools.jar`),
`SUMMARY_FILE` (same as `--summary-file`) and `TLC_WORKERS` (TLC workers for
complete explorations, default `auto`). `formal/scripts/check.sh --help`
prints the usage. Each TLC run works on copies of the spec and the
configuration in a temporary directory that the script deletes, so TLC's
metadata, logs and any trace spec never land in `formal/`.

To run one configuration by hand, from `formal/`:

```sh
java -cp "$TLA2TOOLS_JAR" tlc2.TLC -workers auto -lncheck final \
  -config InternetOfDogsProtocol.cfg InternetOfDogsProtocol.tla
```

This leaves TLC's `states/` directory in `formal/`. TLC v1.7.4 writes a trace
spec only with `-generateSpecTE` (`SpecTE.tla` and `SpecTE.cfg`); later
releases write a `*_TTrace_*` trace spec on every violation.
[.gitignore](.gitignore) ignores all of these, and `*.out` for saved logs.

**Determinism.** `check.sh` checks liveness once, on the complete state graph
(`-lncheck final`), and runs every variant that stops at an invariant
violation with one worker. The states generated and the distinct states
below are therefore the same on every run. The depth of a complete
exploration (the main model and the temporal variants, which use several
workers) can vary: TLC records the path by which a worker first reached each
state, and that is not always a shortest one. `no_config_on_409.cfg`
reported 36 in five runs (one of them with a single worker) and 37 in two.
The times vary too.

### In CI

Job `formal-tla` in [.github/workflows/ci.yml](../.github/workflows/ci.yml)
runs on every pull request to `main` and every push to it. It builds this
image (with the GitHub Actions cache, scope `formal-tla`), runs it with
`--summary-file`, and appends the summary to the job summary whether or not
the check passed.

## Model bounds

| Constant in `InternetOfDogsProtocol.cfg` | Value | Why |
| --- | --- | --- |
| `MaxFixes` | 3 | Fixes the collar takes, `recorded_at` 1 to 3. With a two-fix queue the third fix evicts the first, which is what lets a late request deliver a point older than the backend's zone and battery state (the stale-point guards). |
| `MaxQueueLen` | 2 | The smallest queue that holds a multi-fix batch and still overflows within three fixes. |
| `MaxBatchSize` | 2 | The smallest multi-fix batch: enough for whole-batch `400` rejection and one-fix-at-a-time isolation, and for a batch with partial duplicates (`201` with one point already stored). |
| `MaxRequestsPerWake` | 2 | `max_batches_per_wake`. With 2, a wake that gets `400` for a two-fix batch can still retry its oldest fix alone, so isolation makes progress wake after wake. With 1 it cannot (ROADMAP gap 6); `gaps/gap6_one_request_per_wake.cfg` checks that case. |
| `MaxInFlight` | 2 | Requests plus answers in the network: the current exchange plus one late message (a duplicate, or a request or answer of an abandoned exchange). |
| `MaxConfigVersion` | 2 | The collar starts at `config_version` 0 (`DeviceConfig::DEFAULT`) and the backend at 1, so one owner `PATCH` is possible. An answer carrying version 1 can then arrive after the collar adopted version 2. |
| `MaxMalformed` | 1 | One malformed (for example future-dated) fix per behavior. It is never the last fix, so the last acknowledgement carries the final config (see `ConfigConverges`). |
| `BatteryLevels` | `{50, 12, 8}` | Representative `battery_pct` readings. 50 is Normal. 12 is Low, but keeps a Critical tier Critical (hysteresis: Critical exits at 15 %). 8 is Critical. Every tier and both battery alerts (`low_battery`, `critical_battery`) are reachable. |

**Measured** on the current tree with the Docker command in
[Running the checks](#running-the-checks) and `tla2tools.jar` v1.7.4
(`TLC2 Version 2.19 of 08 August 2024 (rev: 5a47802)`): the main model
passed, with no invariant, property or deadlock violation (deadlock checking
is on). TLC generated 907,502 states, of which 189,295 were distinct, and the
state graph has depth 31. It took 12.2 s; the whole `check.sh` run, including
the variants below, took 62.5 s.

## Checked properties

### Safety invariants

These are checked in every reachable state, with every fault possible at
every step.

| Invariant | Meaning |
| --- | --- |
| `TypeOK` | Every variable stays in its domain, within the bounds above. |
| `NoDuplicateTelemetry` | At most one row per `(device_id, recorded_at)`. |
| `NoFabricatedTelemetry` | Only fixes the collar took are stored, and none of the malformed ones. |
| `NoValidFixDiscarded` | A fix leaves flash only once the backend holds it, by eviction, or, if it is malformed, after a `400`. Only malformed fixes are dropped after a `400`. |
| `ConfigVersionMonotonic` | The collar never runs an older `config_version` than one it ran before, nor one the backend has not issued. |
| `GeofenceAlertIntegrity` | At most one zone alert per `recorded_at`, and each is a boundary crossing from an older stored observation: never for the first (baseline) observation, never for a stale point, never without a change. |
| `BatteryAlertIntegrity` | At most one battery alert per `recorded_at`, and each is a worsening of the tier, from an older state (or the initial Normal), that `NextTier` produces for that reading: never for a stale point, never on a recovery or an unchanged tier. |

The ROADMAP's "at most one alert per transition" is
`AtMostOneAlertPerTransition == GeofenceAlertIntegrity /\ BatteryAlertIntegrity`.
The configuration lists the two conjuncts separately, so a violation names
the one that failed.

### Temporal properties

| Property | Kind | Meaning |
| --- | --- | --- |
| `ConfigVersionNeverDecreases` | Action (safety) | `[][collar_cfg' >= collar_cfg]_collar_cfg`, the step form of `ConfigVersionMonotonic`. |
| `SettledIsStable` | Action (safety) | A fix, once taken, stays taken, and once settled (stored, evicted or dropped as malformed), stays settled. The form of `EventuallyStored` relies on it. |
| `EventuallyStored` | Liveness | Every fix the collar takes is eventually stored, unless it is evicted from the full queue or dropped as malformed. |
| `ConfigConverges` | Liveness | `<>[](collar_cfg = backend_cfg)`: the collar eventually runs the backend's `config_version` for good. |

**Why `EventuallyStored` is written with `<>[]`.** The natural statement is
`\A t \in Ts : (t \in Generated) ~> Settled(t)`, where
`Settled(t) == stored[t] > 0 \/ t \in evicted \/ t \in dropped_malformed`.
Both sides are stable (`SettledIsStable`), and for stable `P` and `Q`,
`P ~> Q` is equivalent to `<>[](P => Q)`. If `P` never holds, `P => Q` is
always true; if `P` holds from some point on, `Q` follows and stays true.
Over the finite set `Ts`, a conjunction of `<>[]` formulas is one `<>[]`
formula, so the spec states

```tla
EventuallyStored == <>[](\A t \in Ts : t \in Generated => Settled(t))
```

TLC checks this form directly, without building a tableau for a `~>` formula
quantified over `Ts`. `SettledIsStable` is checked in the same run, so the
stability that the equivalence relies on is itself verified.

**Why `ConfigConverges` can hold.** `BackendPatchConfig` is enabled only
while the collar has fewer than `MaxFixes` fixes, and the last fix is never
malformed. That fix's acknowledgement, a `201` or, if the `201` was lost
after the commit, a `409` on the retry, carries the final version. This is
why `no_config_on_409.cfg` breaks it.

## Fairness assumptions (F1-F8)

Safety holds with no assumption at all. Liveness needs assumptions about what
eventually happens, and `Fairness` in the spec states every one of them;
`Spec == Init /\ [][Next]_vars /\ Fairness`.

| | Assumption in the spec | What it means |
| --- | --- | --- |
| F1 | `WF_vars(CollarWake)` | The RTC alarm keeps waking the collar. |
| F2 | `WF_vars(CollarSend)` and `WF_vars(CollarEndWake)` | A running flush makes progress: it sends the next batch or ends the wake. |
| F3 | `WF_vars(BackoffExpire)` | Every backoff delay elapses. |
| F4 | `WF_vars(CollarRecv)` | An answer waiting for the collar is read. `CollarRecv` is `CollarRecvAck \/ CollarRecvRejectBatch \/ CollarRecvRejectFix`. |
| F5 | `WF_vars(CollarTimeout /\ ~ExchangeAlive)` | When neither a copy of the request nor an answer to it is left in the network, the HTTP timeout fires. A timeout while the exchange is still alive is a fault (see F8). |
| F6 | `WF_vars(BackendHandle)` | A request in flight reaches the backend. |
| F7 | `WF_vars(NetDeliverStaleResp)` | Late answers leave the network, so they do not hold `MaxInFlight` forever. |
| F8 | `FaultsEventuallyStop == <>[][~Fault]_vars` | Faults happen only finitely often (eventual reliability). |

`Fault` is any of: `CollarWakeNoFix` while fixes remain to be taken (a GNSS
failure), `CollarRecvTransient`, `CollarTimeout /\ ExchangeAlive` (a
premature timeout), `CollarPowerLoss`, `CollarAckPopFails`, `NetDropReq`,
`NetDupReq` and `NetDropResp`.

F8 is stronger than the usual fair-lossy link, which only says that a message
sent infinitely often is delivered infinitely often. Stating that per batch
would need strong fairness on each delivery, which makes TLC's liveness
check much more expensive. With F8, weak fairness is enough. The cost is that
the model says nothing about a collar that meets faults forever (see
[Scope and limitations](#scope-and-limitations)).

## Spec-to-code mapping

Firmware paths are relative to `firmware/crates/`, except `board/`, which is
`firmware/boards/lilygo-t-sim7080g-s3/`, and `host-sim/`, which is
`firmware/tools/host-sim/`. Backend paths are relative to `backend/lib/`
(the Elixir backend). A guard is the `Enable*` constant that a broken variant
disables.

### Collar

| Spec | Code | Notes |
| --- | --- | --- |
| `Init` | `tracker-core/src/config.rs`: `DeviceConfig::DEFAULT` (`config_version: 0`). `backend/priv/migrations/003_device_config_auth_and_battery_alerts.sql`: `config_version` defaults to 1, `battery_tier` to `'normal'`, `battery_tier_updated_at` is NULL. | The collar starts at version 0, the backend at 1. |
| `CollarWakeWithFix` | `tracker-core/src/cycle.rs`: `run_wake_cycle` steps 1 to 5a, `acquire_and_queue`. | The fix is queued durably (`PushFix`), then the flush starts (`StartFlush`). |
| `CollarWakeNoFix` | `cycle.rs`: `acquire_and_queue` returns early when `PositionSource::acquire_fix` fails (`GnssOutcome::Failed`); a Critical-tier wake skips GNSS (`SkipReason::CriticalBattery`). | Then flushes what is queued. With nothing to flush it is a stuttering step. |
| `StartFlush` (helper) | `cycle.rs`: the start of `flush_queue`. `BackoffState::is_due` (`tracker-core/src/backoff.rs`) or `FlushStatus::BackoffActive`; an empty queue gives `FlushStatus::QueueEmpty`. `run_wake_cycle` passes `max_requests` (`config.max_batches_per_wake`, or 1 in the Critical tier). | `requests_left` starts at `MaxRequestsPerWake`. |
| `PushFix` | `storage/src/queue.rs`: `TelemetryQueue::push` evicts the oldest fixes when the region is full. `QueuePushOutcome::evicted` (`tracker-core/src/ports.rs`) is added to `RtcState::dropped_queue_full`. | `evicted` records what that counter counts. |
| `NextBatch` (helper) | `flush_queue`: `limit` is 1 while `isolating > 0`, else the full batch; then `TelemetryQueuePort::peek_batch`. | |
| `CollarSend` | `flush_queue` loop: `report.requests >= max_requests` ends with `FlushStatus::BatchLimit`; otherwise `TelemetryUplink::upload` (`tracker-core/src/ports.rs`). On the board that is `ModemSession`'s implementation (`sim7080g/src/session.rs`), which POSTs through `http_post_json_with` (`sim7080g/src/http.rs`). | `upload` is awaited, so there is one exchange at a time (`pending`). |
| `Answerable` (helper) | `ModemSession`'s `upload` reads the answer on the connection of its own POST. | An over-approximation: the model also accepts an answer to an earlier, identical request, which the protocol could not tell apart. |
| `CollarEndWake`, `Sleep` (helper) | `flush_queue` returns `FlushStatus::Drained`, `QueueEmpty` or `BatchLimit`; `run_wake_cycle` step 6 computes the sleep. | `isolating` is a local variable of `flush_queue`, so it ends with the wake, like `requests_left` and `pending` in `Sleep`. |
| `CollarRecvAck` | `flush_queue`, arm `UploadOutcome::Accepted` / `DuplicateAccepted`: `pop_batch(count)`, `BackoffState::reset`, `isolating` minus 1. `UploadOutcome::from_http_status` (`backoff.rs`) maps 2xx to `Accepted` and `409` to `DuplicateAccepted`. | |
| `AdoptConfig`, `OfferAdopted` (helpers) | `flush_queue`: `response.config_update` is checked by `DeviceConfig::check_update` (`config.rs`), which returns `ConfigError::StaleVersion` when `candidate.config_version <= self.config_version` (an echo of the running version is ignored). An accepted update becomes `WakeSummary::config_update`; `run_wake` (`board/src/main.rs`) saves it with `ConfigStore::save`. | Guard `EnableMonotonicConfig`. Applied before the status is handled, so also in `CollarAckPopFails`. `collar_cfg_high` is a history variable. |
| `CollarRecvRejectBatch` | `flush_queue`, arm `UploadOutcome::MalformedRejected if count > 1`: `isolating = count`. | Guard `EnableMalformedIsolation`. `from_http_status` maps `400`, `413`, `415` and `422` to `MalformedRejected`; the model uses `400`. |
| `CollarRecvRejectFix` | `flush_queue`, arm `UploadOutcome::MalformedRejected`: `pop_batch(1)`, `RtcState::dropped_malformed` plus 1. | No backoff. |
| `CollarAckPopFails` | `flush_queue`, acknowledgement arm when `pop_batch` fails: `FlushStatus::QueueError`. | The batch stays queued; the next wake re-sends it and gets `409`. |
| `CollarRecvTransient` | `flush_queue`, arm `UploadOutcome::TransientFailure` (every status `from_http_status` does not classify otherwise, such as `5xx` and `429`): `BackoffState::record_transient_failure`, `FlushStatus::TransientFailure`. Backend side: a rolled-back `Ingest.ingest` becomes `500` in `internet_of_dogs_web/controllers/telemetry_controller.ex` `ingest_error_response`. | Guard `EnableKeepOnTransient` (`KeepOnTransient`): the arm returns without popping. The request is consumed: nothing was committed. |
| `CollarTimeout` | `flush_queue`: `upload` returns `Err` (no HTTP status) or `fixes_sent == Some(0)`: `record_transient_failure`, `FlushStatus::TransportError`. | Guard `EnableKeepOnTransient`. The request may still reach the backend later. |
| `CollarPowerLoss` | A power cut loses RTC memory: on the next boot `load_rtc_state` (`board/src/rtc_mem.rs`) falls back to `RtcState::decode_or_default`, so `RtcState::backoff` is `BackoffState::IDLE`. The flash queue and `ConfigStore` survive (`storage/tests/power_loss.rs`, `storage/tests/config_power_loss.rs`). | |
| `BackoffExpire` | Time passes until `BackoffState::is_due` (`next_attempt_s` is reached). | Delays, doubling and jitter are abstracted to a boolean. |

### Network

There is no product code for the network. The tested counterpart is the
fault-injecting proxy of `host-sim vopr` (V4), `ProxyAction` in
`host-sim/src/vopr/proxy.rs`.

| Spec | Code | Notes |
| --- | --- | --- |
| `NetDropReq` | `ProxyAction::Drop`. | |
| `NetDupReq` | `ProxyAction::ForwardAndDuplicateLate`. | |
| `NetDropResp` | `ProxyAction::ResponseLost504`: the backend committed, the collar gets `504`. | In the model, a lost answer followed by `CollarTimeout`. |
| `NetDeliverStaleResp` | Each POST opens and closes its own HTTP session (`AT+SHCONN` to `AT+SHDISC`, `sim7080g/src/http.rs`), so nothing reads an answer to an abandoned exchange. `ProxyAction::HoldForReorder` and `StoreAndForward` deliver requests late. | Reordering itself is the bag semantics of `reqs` and `resps`. |

### Backend

| Spec | Code | Notes |
| --- | --- | --- |
| `BackendHandle` | `internet_of_dogs_web/controllers/telemetry_controller.ex` `create_batch` (`POST /api/v1/telemetry/batch`): `TelemetryBatch.validate` (`internet_of_dogs/domain/telemetry_batch.ex`; the controller answers `400` when it fails), then `Ingest.ingest` (`internet_of_dogs/ingest.ex`), one `Repo.transaction` under `Devices.lock` (`internet_of_dogs/db/devices.ex`, `FOR NO KEY UPDATE`), with the points sorted by `TelemetryBatch.in_chronological_order`. | Guard `EnableBatchValidation`. |
| `FirstSeen`, `Ingest` (helpers) | A point's observation is fixed when it is first stored: `Geofence.evaluate` (`internet_of_dogs/db/geofence.ex`, PostGIS) decides `inside`, and the point carries `battery_pct`. | See `InsideFor` in [Scope and limitations](#scope-and-limitations). |
| `StoreAll` | `internet_of_dogs/ingest.ex` `store_all`: `Enum.reduce_while` over the points, oldest first, carrying the battery state; the tier is written once per upload (`Devices.save_battery_tier`). | |
| `StorePoint` | `internet_of_dogs/ingest.ex` `store_point`: `Telemetry.insert` (`internet_of_dogs/db/telemetry.ex`, `ON CONFLICT (device_id, recorded_at) DO NOTHING`; `{:error, :conflict}` is a duplicate and is not evaluated), then `apply_evaluation` (per zone) and `apply_battery`. | Guard `EnableDedupe`. Backed by `PRIMARY KEY (device_id, recorded_at)` in migration `001`. |
| `GeofenceDecide` | `internet_of_dogs/domain/geofence.ex` `decide`: `:record_initial`, `:ignore_stale` (`recorded_at` older than the zone state), `{:advance, alert}`. Applied by `internet_of_dogs/ingest.ex` `apply_evaluation` (`Geofence.save_state`, `Alerts.insert`). | Guard `EnableStaleGeofenceGuard`. |
| `BatteryDecide`, `NextTier`, `BatteryAlertFor` | `internet_of_dogs/domain/battery.ex` `decide` (`:keep`, `{:advance, tier, alert}`), `next_tier`, `alert_for`. Applied by `internet_of_dogs/ingest.ex` `apply_battery`. The thresholds equal `tracker-core/src/battery.rs` (both checked against the V2 vectors). | Guard `EnableStaleBatteryGuard`. |
| `Answer` (helper) | `create_batch`: with no accepted point (`list.last(outcome.accepted)` is `Error(Nil)`) it answers `409`, otherwise `201`; both include `"config"` (`device_config.to_json(outcome.config)`). | Guard `EnableConfigOn409`. |
| `BackendPatchConfig` | `internet_of_dogs_web/controllers/devices_controller.ex` `update_config` (`PATCH /api/v1/devices/:id/config`) and `internet_of_dogs/db/devices.ex` `update_config` (`config_version = config_version + 1`, under the device row lock). | The scenario's horizon: no patch after the last fix is taken. |

## Broken variants (`broken/`)

Each file equals `InternetOfDogsProtocol.cfg` except for one guard set to `FALSE`
(marked `\* BROKEN`) and the property list. A variant checks `TypeOK` and the
one property it must break, so the TLC error can only come from that
property. `check.sh` compares the constants to enforce the one-guard
difference, and checks the violation named on the file's `\* EXPECT:` line:

- `Invariant X is violated.`: TLC exit status 12 and the line
  `Error: Invariant X is violated.`.
- `Temporal property X was violated.`: `PROPERTIES` lists `X` and nothing
  else, TLC exit status 13, and the line
  `Error: Temporal properties were violated.`. TLC v1.7.4 does not name the
  violated property, so the single `PROPERTIES` entry is what ties the
  violation to `X`. (`Error: Temporal property X was violated.`, as later TLC
  releases print it, is accepted too.) `gaps/` configurations are checked
  the same way.

| Configuration | Disabled guard | What the variant allows | Expected violation | Distinct states | Depth | Time |
| --- | --- | --- | --- | --- | --- | --- |
| `drop_on_transient.cfg` | `EnableKeepOnTransient` | The collar pops the batch on a transient status or a transport error, so a fix whose request never reached the backend is lost. | `Temporal property EventuallyStored was violated.` | 527,167 | 32 | 23.6 s |
| `no_batch_validation.cfg` | `EnableBatchValidation` | The backend stores a batch without validating it, malformed point included. | `Invariant NoFabricatedTelemetry is violated.` | 21 | 4 | 0.6 s |
| `no_config_on_409.cfg` | `EnableConfigOn409` | `409` carries no `config`, so a collar whose `201` was lost after the commit does not learn the final version from the retry. | `Temporal property ConfigConverges was violated.` | 227,098 | 36 | 11.7 s |
| `no_dedupe.cfg` | `EnableDedupe` | A re-sent or duplicated batch inserts the same `(device_id, recorded_at)` again. | `Invariant NoDuplicateTelemetry is violated.` | 170 | 6 | 0.6 s |
| `no_malformed_isolation.cfg` | `EnableMalformedIsolation` | A `400` for a multi-fix batch drops the whole batch, valid fixes included. | `Invariant NoValidFixDiscarded is violated.` | 808 | 8 | 0.7 s |
| `no_stale_battery_guard.cfg` | `EnableStaleBatteryGuard` | A point older than the stored tier still moves the tier, so a late point can raise a battery alert. | `Invariant BatteryAlertIntegrity is violated.` | 3,009 | 10 | 0.8 s |
| `no_stale_geofence_guard.cfg` | `EnableStaleGeofenceGuard` | A point older than the stored zone state still moves it, so a late point can raise a zone alert. | `Invariant GeofenceAlertIntegrity is violated.` | 2,999 | 10 | 0.8 s |
| `non_monotonic_config.cfg` | `EnableMonotonicConfig` | The collar adopts any offered version other than the one it runs, older ones included. | `Invariant ConfigVersionMonotonic is violated.` | 9,270 | 11 | 0.9 s |

The counts come from the run measured above. For an invariant violation they
are the states TLC had found when it stopped at the first violation, with
one worker; for a temporal violation, the complete state graph. After a
temporal violation TLC v1.7.4 prints no depth line, so `check.sh` reports
the level of its last progress report, which is the depth of the complete
state graph.

`TypeOK`, `ConfigVersionNeverDecreases` and `SettledIsStable` have no
variant of their own: `TypeOK` is checked in every variant,
`ConfigVersionNeverDecreases` is the step form of `ConfigVersionMonotonic`,
and `SettledIsStable` supports `EventuallyStored`.

## Known firmware gap (`gaps/`)

| Configuration | Changed constant | Expected violation | Distinct states | Depth | Time |
| --- | --- | --- | --- | --- | --- |
| `gap6_one_request_per_wake.cfg` | `MaxRequestsPerWake = 1` | `Temporal property EventuallyStored was violated.` | 156,276 | 24 | 10.0 s |

This is gap 6 in [ROADMAP.md](../ROADMAP.md), found by V4. The firmware has
fixed it since: up to 8 isolation requests per wake do not count against
`max_batches_per_wake`. The model does not follow yet, so this section
describes the firmware before the fix. With
one upload request per wake (`max_batches_per_wake = 1`, or the Critical
battery tier, for which `run_wake_cycle` passes `max_requests = 1`), a `400`
for a two-fix batch sets `isolating`, but the wake has no request left to
retry a single fix. `isolating` is local to `flush_queue` (in the model,
`Sleep` resets it), so the next wake re-sends the same full batch and gets
`400` again, forever, and the valid fix in that batch is never stored.

The configuration keeps every guard enabled (`check.sh` rejects a gap
configuration that disables one) and checks every safety invariant, and all
of them hold: nothing is discarded or duplicated, the queue just stalls. Its
only property is `EventuallyStored`. The
failure is therefore a liveness violation of `EventuallyStored`, in what was
the real firmware design rather than in a deliberately broken guard. Once the
model follows the fix, this configuration will pass, `check.sh` will fail on
it, and the file can be removed to close the gap.

## Scope and limitations

- **Bounded model checking.** TLC explores every behavior within the bounds
  above, and nothing beyond them: three fixes, a two-fix queue and batches,
  two messages in flight, one owner config change, one malformed fix and
  three battery readings. The results are proven for these bounds only, not
  for every queue length, number of messages in flight or number of
  versions.
- **One collar, one safe zone.** The model has one `device_id` and one safe
  zone. Several devices or zones, owners, tenant isolation, sessions and
  collar authentication (`401`, `403` and `404`, `AuthOrDeviceRejected`) are
  not modeled.
- **Paired zone and battery observations (`InsideFor`).** Choosing a zone
  observation and a battery reading independently for each point would give
  2 x |`BatteryLevels`| = 6 choices. Instead, each reading comes with one
  zone observation: readings at or above 25 % are inside the zone
  (`InsideFor(level) == level >= LowExitPct`), which gives 3 choices per
  point. The two backend evaluators share no state (separate tables and
  `decide` functions), and no invariant or property relates the zone to the
  battery. Every sequence of zone observations still occurs (an `ASSUME`
  requires a reading on each side of 25 %), and so does every sequence of
  battery readings. A behavior that breaks a zone property (or a battery
  property) with an unpaired combination therefore has a paired counterpart
  with the same zone (or battery) sequence that breaks it too. Only the
  branching is cut. The pairing has no physical meaning.
- **Constant `MaxRequestsPerWake`.** The limit is one constant for the whole
  behavior. The firmware lowers it to 1 while the collar's own battery tier
  is Critical, but the model has no collar-side battery tier, so the main
  configuration never mixes wakes with 1 and 2 requests.
  `gaps/gap6_one_request_per_wake.cfg` checks the case of 1 separately.
- **Eventual reliability.** `FaultsEventuallyStop` (F8) is stronger than
  per-message fair-lossy links: liveness is shown only for behaviors in which
  faults eventually stop altogether. In exchange, weak fairness is enough
  for TLC. Safety does not depend on it.
- **Abstracted time and payloads.** The backoff is a boolean, without
  delays, doubling or jitter. Sleep intervals and the HTTP timeout are
  nondeterministic, and `recorded_at` values are increasing integers. A
  batch is always sent whole (the real encoder may pack fewer fixes and
  report `fixes_sent`). Of the configuration, only `config_version` is
  modeled; invalid or misaddressed configs are covered by the V2 vectors.
  Flash failures other than a failed pop are not modeled.
- **Hand-maintained correspondence.** The mapping tables above are the only
  link between the model and the Rust and Elixir code, and people review
  them. The model is not refined against, extracted from or generated from
  the code, and nothing fails when the code changes and the model does not.
  A pull request that changes a code path in the tables should update the
  model and this README.
- **Toolchain pin.** `Dockerfile` pins `tla2tools.jar` from the TLA+
  `v1.7.4` GitHub release (`TLC2 Version 2.19 of 08 August 2024`) by its
  SHA-256, and the image build fails if the download differs. v1.7.4 reports
  a temporal violation as `Temporal properties were violated.`, without the
  property's name. That is why every temporal configuration in `broken/` and
  `gaps/` lists exactly one property in `PROPERTIES`, and why `check.sh`
  enforces it: the violation can then only be that property's.
