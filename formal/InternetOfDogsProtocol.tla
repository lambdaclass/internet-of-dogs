----------------------- MODULE InternetOfDogsProtocol -----------------------
\* ROADMAP milestone V5: a model of the collar-backend upload protocol.
\*
\* One collar (one device_id) and one backend, connected by a network that
\* loses, duplicates, delays and reorders messages. formal/README.md maps
\* every action below to the Rust and Gleam code it models.
\*
\* Collar (tracker-core src/cycle.rs run_wake_cycle, storage src/queue.rs):
\*  - a bounded FIFO flash queue that evicts the oldest fix when full;
\*  - wakes that take at most one GNSS fix, then flush the queue oldest
\*    first, in batches, for at most MaxRequestsPerWake requests;
\*  - one HTTP exchange at a time (upload() is awaited), with a timeout;
\*  - 201/409 pop the batch and reset the backoff; 400 isolates a multi-fix
\*    batch one fix at a time and drops a rejected single fix; a transient
\*    status or a transport error keeps the batch and starts the backoff;
\*  - a piggybacked config is adopted only if it is strictly newer
\*    (DeviceConfig::check_update).
\*
\* Backend (ingest.gleam, handlers/telemetry.gleam):
\*  - a batch with a malformed point is rejected whole with 400;
\*  - otherwise each point, oldest first, is inserted unless its
\*    (device_id, recorded_at) already exists, and every newly inserted
\*    point is evaluated against one safe zone (domain/geofence.gleam) and
\*    the battery tier (domain/battery.gleam);
\*  - 201 if at least one point was inserted, 409 if all were duplicates;
\*    both carry the current config_version.
\*
\* recorded_at values are the integers 1..MaxFixes, taken in increasing
\* order. The protocol carries no request id, so the collar accepts any
\* answer whose batch equals the batch it waits for (see Answerable).
\*
\* Each Enable* constant is a guard of the real code. The main configuration
\* enables all of them; each file in broken/ disables exactly one, and TLC
\* must then report a violation.

EXTENDS Naturals, Sequences, FiniteSets, Bags, TLC

CONSTANTS
    MaxFixes,              \* fixes the collar takes: recorded_at 1..MaxFixes
    MaxQueueLen,           \* flash queue capacity, in fixes
    MaxBatchSize,          \* fixes per upload request
    MaxRequestsPerWake,    \* DeviceConfig::max_batches_per_wake
    MaxInFlight,           \* requests plus answers in the network
    MaxConfigVersion,      \* highest config_version the owner can reach
    MaxMalformed,          \* malformed fixes per behavior
    BatteryLevels          \* representative battery_pct readings

CONSTANTS
    \* backend: ON CONFLICT (device_id, recorded_at) DO NOTHING
    EnableDedupe,
    \* collar: check_update requires candidate.config_version > current
    EnableMonotonicConfig,
    \* backend: geofence.decide, recorded_at < updated_at -> IgnoreStale
    EnableStaleGeofenceGuard,
    \* backend: battery.decide, recorded_at < updated_at -> Keep
    EnableStaleBatteryGuard,
    \* collar: flush_queue keeps the batch on 5xx, 429 or a transport error
    EnableKeepOnTransient,
    \* backend: a 409 answer carries "config"
    EnableConfigOn409,
    \* backend: telemetry_batch.validate rejects a batch with a bad point
    EnableBatchValidation,
    \* collar: flush_queue retries a 400 batch one fix at a time
    EnableMalformedIsolation

ASSUME
    /\ MaxFixes \in Nat \ {0}
    /\ MaxQueueLen \in Nat \ {0}
    /\ MaxBatchSize \in Nat \ {0}
    /\ MaxRequestsPerWake \in Nat \ {0}
    /\ MaxInFlight \in Nat \ {0}
    /\ MaxConfigVersion \in Nat \ {0}
    /\ MaxMalformed \in Nat
    /\ BatteryLevels \subseteq 0..100
    \* both zone observations occur (see Observations)
    /\ \E l \in BatteryLevels : l >= 25
    /\ \E l \in BatteryLevels : l < 25
    /\ {EnableDedupe, EnableMonotonicConfig, EnableStaleGeofenceGuard,
        EnableStaleBatteryGuard, EnableKeepOnTransient, EnableConfigOn409,
        EnableBatchValidation, EnableMalformedIsolation} \subseteq BOOLEAN

-----------------------------------------------------------------------------
\* Battery thresholds, identical in tracker-core src/battery.rs and
\* domain/battery.gleam.

LowBatteryPct      == 20   \* at or below: Low
CriticalBatteryPct == 10   \* at or below: Critical
LowExitPct         == 25   \* Low or Critical return to Normal at or above
CriticalExitPct    == 15   \* Critical returns to Low at or above

Tiers == {"Normal", "Low", "Critical"}

\* battery.gleam next_tier: getting worse is immediate; getting better needs
\* the exit threshold.
NextTier(prev, pct) ==
    CASE prev = "Normal" ->
            IF pct <= CriticalBatteryPct THEN "Critical"
            ELSE IF pct <= LowBatteryPct THEN "Low" ELSE "Normal"
      [] prev = "Low" ->
            IF pct <= CriticalBatteryPct THEN "Critical"
            ELSE IF pct >= LowExitPct THEN "Normal" ELSE "Low"
      [] prev = "Critical" ->
            IF pct >= LowExitPct THEN "Normal"
            ELSE IF pct >= CriticalExitPct THEN "Low" ELSE "Critical"

\* battery.gleam alert_for: Normal -> Low (low_battery) and
\* Normal | Low -> Critical (critical_battery). Nothing else alerts.
BatteryAlertFor(prev, next) ==
    \/ prev = "Normal" /\ next = "Low"
    \/ prev \in {"Normal", "Low"} /\ next = "Critical"

-----------------------------------------------------------------------------
\* Helpers

Min(a, b) == IF a < b THEN a ELSE b
Max(a, b) == IF a > b THEN a ELSE b
MaxOf(S) == IF S = {} THEN 0 ELSE CHOOSE m \in S : \A x \in S : x <= m
Range(s) == {s[i] : i \in DOMAIN s}

Ts == 1..MaxFixes

\* A batch is a run of consecutive recorded_at values: the queue only loses
\* fixes at its head, so its contents are always consecutive.
Run(first, len) == [i \in 1..len |-> first + i - 1]
Batches ==
    UNION {{Run(s, k) : k \in 1..Min(MaxBatchSize, MaxFixes - s + 1)} :
           s \in Ts}

\* An answer without a "config" member. Backend versions start at 1.
NoConfig == 0
\* Transient statuses never travel through the model's network: see
\* CollarRecvTransient.
Statuses == {201, 409, 400}
Answers == [batch : Batches, status : Statuses, cfg : 0..MaxConfigVersion]

\* What the backend's evaluators read from a stored point: inside the one
\* safe zone or not, and battery_pct. The zone and battery state machines
\* share nothing (separate tables, separate decide functions, no property
\* relates them), so instead of choosing both independently the model pairs
\* each battery reading with one zone observation (readings at or above
\* LowExitPct are "inside"). Every sequence of zone observations and every
\* sequence of battery readings still occurs, with |BatteryLevels| choices
\* per point instead of 2 * |BatteryLevels|. The pairing means nothing.
InsideFor(level) == level >= LowExitPct
Observations == {[inside |-> InsideFor(l), level |-> l] : l \in BatteryLevels}
NotObserved == [inside |-> FALSE, level |-> 101]

Put(B, m)  == B (+) SetToBag({m})
Take(B, m) == B (-) SetToBag({m})

-----------------------------------------------------------------------------
VARIABLES
    \* Collar
    malformed,          \* malformed[t]: the fix taken at t is malformed;
                        \* Len(malformed) is the number of fixes taken
    queue,              \* flash queue, oldest first
    evicted,            \* fixes the full queue evicted (drop-oldest)
    dropped_malformed,  \* fixes popped after a 400
    backoff,            \* the upload backoff has not expired
    awake,              \* a wake cycle is flushing
    requests_left,      \* upload requests this wake may still send
    isolating,          \* fixes of a rejected batch still to send one by one
    pending,            \* the batch whose answer the collar awaits (<<>>: none)
    collar_cfg,         \* config_version the collar runs
    collar_cfg_high,    \* history: highest config_version the collar ran
    \* Network
    reqs,               \* bag of requests in flight (each one a batch)
    resps,              \* bag of answers in flight
    \* Backend
    stored,             \* stored[t]: rows with recorded_at = t (capped at 2)
    obs,                \* obs[t]: zone and battery observation of point t
    geo,                \* safe_zone_states row [inside, at]; at = 0: none
    bat,                \* devices.battery_tier(_updated_at) [tier, at];
                        \* at = 0: updated_at is NULL
    backend_cfg,        \* devices.config_version
    geo_alert,          \* history: zone alerts per recorded_at
    bat_alert           \* history: battery alerts per recorded_at

collar_vars  == <<malformed, queue, evicted, dropped_malformed, backoff, awake,
                  requests_left, isolating, pending, collar_cfg,
                  collar_cfg_high>>
net_vars     == <<reqs, resps>>
backend_vars == <<stored, obs, geo, bat, backend_cfg, geo_alert, bat_alert>>
vars         == <<collar_vars, net_vars, backend_vars>>

Generated == DOMAIN malformed
InFlight == BagCardinality(reqs) + BagCardinality(resps)
StoredTs == {t \in Ts : stored[t] > 0}
MalformedCount == Cardinality({t \in Generated : malformed[t]})

\* n: alerts recorded for this recorded_at; from: the updated_at of the
\* state the (last) alert moved away from; before/after: battery tiers.
NoGeoAlert == [n |-> 0, from |-> 0]
NoBatAlert == [n |-> 0, from |-> 0, before |-> "Normal", after |-> "Normal"]

-----------------------------------------------------------------------------
Init ==
    /\ malformed = <<>>
    /\ queue = <<>>
    /\ evicted = {}
    /\ dropped_malformed = {}
    /\ backoff = FALSE
    /\ awake = FALSE
    /\ requests_left = 0
    /\ isolating = 0
    /\ pending = <<>>
    /\ collar_cfg = 0                 \* firmware DeviceConfig::DEFAULT
    /\ collar_cfg_high = 0
    /\ reqs = EmptyBag
    /\ resps = EmptyBag
    /\ stored = [t \in Ts |-> 0]
    /\ obs = [t \in Ts |-> NotObserved]
    /\ geo = [inside |-> FALSE, at |-> 0]
    \* migration 003: battery_tier DEFAULT 'normal', updated_at NULL
    /\ bat = [tier |-> "Normal", at |-> 0]
    /\ backend_cfg = 1                \* every device starts at version 1
    /\ geo_alert = [t \in Ts |-> NoGeoAlert]
    /\ bat_alert = [t \in Ts |-> NoBatAlert]

-----------------------------------------------------------------------------
\* Collar

\* Wake-local state is reset when the wake ends.
Sleep ==
    /\ awake' = FALSE
    /\ requests_left' = 0
    /\ isolating' = 0
    /\ pending' = <<>>

\* Whether the fix taken at t may be malformed (for example future-dated):
\* at most MaxMalformed per behavior, and the last fix of the bounded
\* scenario is well-formed (see ConfigConverges). Its zone and battery
\* observation is chosen when the backend first stores it (BackendHandle):
\* nothing reads it earlier, so deferring the choice changes no behavior.
MalformedChoices(t) ==
    IF t < MaxFixes /\ MalformedCount < MaxMalformed
    THEN BOOLEAN
    ELSE {FALSE}

\* TelemetryQueue::push: append, evicting the oldest fix if the queue is full.
PushFix(t) ==
    LET q == Append(queue, t) IN
    IF Len(q) > MaxQueueLen
    THEN /\ queue' = Tail(q)
         /\ evicted' = evicted \cup {Head(q)}
    ELSE /\ queue' = q
         /\ UNCHANGED evicted

\* The flush that follows GNSS (run_wake_cycle step 5b). When it has nothing
\* to do (BackoffActive, QueueEmpty) the wake ends in the same step: a
\* backoff that elapses during GNSS is the same as one that elapsed just
\* before the wake.
StartFlush(q) ==
    IF ~backoff /\ q # <<>>
    THEN awake' = TRUE /\ requests_left' = MaxRequestsPerWake
    ELSE UNCHANGED <<awake, requests_left>>

\* run_wake_cycle steps 1-5a: wake, take a GNSS fix, queue it durably
\* (acquire_and_queue); then flush.
CollarWakeWithFix ==
    LET t == Len(malformed) + 1 IN
    /\ ~awake
    /\ t <= MaxFixes
    /\ \E m \in MalformedChoices(t) : malformed' = Append(malformed, m)
    /\ PushFix(t)
    /\ StartFlush(Append(queue, t))
    /\ UNCHANGED <<dropped_malformed, backoff, isolating, pending,
                   collar_cfg, collar_cfg_high>>
    /\ UNCHANGED <<net_vars, backend_vars>>

\* A wake without a fix: GNSS failed (acquire_and_queue returns early), or
\* the bounded scenario took all its fixes; then flush. With nothing to
\* flush this is a stuttering step, which also keeps the finished scenario
\* free of deadlocks.
CollarWakeNoFix ==
    /\ ~awake
    /\ StartFlush(queue)
    /\ UNCHANGED <<malformed, queue, evicted, dropped_malformed, backoff,
                   isolating, pending, collar_cfg, collar_cfg_high>>
    /\ UNCHANGED <<net_vars, backend_vars>>

CollarWake == CollarWakeWithFix \/ CollarWakeNoFix

\* flush_queue: the oldest fixes; one at a time while isolating.
NextBatch ==
    SubSeq(queue, 1,
           Min(Len(queue), IF isolating > 0 THEN 1 ELSE MaxBatchSize))

\* flush_queue: send the next batch while the backoff is due, the queue is
\* not empty and max_requests is not reached. (MaxInFlight bounds the model;
\* while the network holds that many messages the collar waits.)
CollarSend ==
    /\ awake
    /\ pending = <<>>
    /\ ~backoff
    /\ queue # <<>>
    /\ requests_left > 0
    /\ InFlight < MaxInFlight
    /\ pending' = NextBatch
    /\ reqs' = Put(reqs, NextBatch)
    /\ requests_left' = requests_left - 1
    /\ UNCHANGED <<malformed, queue, evicted, dropped_malformed, backoff,
                   awake, isolating, collar_cfg, collar_cfg_high>>
    /\ UNCHANGED <<resps, backend_vars>>

\* flush_queue returns Drained, QueueEmpty or BatchLimit.
CollarEndWake ==
    /\ awake
    /\ pending = <<>>
    /\ queue = <<>> \/ requests_left = 0
    /\ Sleep
    /\ UNCHANGED <<malformed, queue, evicted, dropped_malformed, backoff,
                   collar_cfg, collar_cfg_high>>
    /\ UNCHANGED <<net_vars, backend_vars>>

\* DeviceConfig::check_update on a piggybacked config. Broken variant: any
\* offered version other than the running one is adopted.
OfferAdopted(v) ==
    /\ v # NoConfig
    /\ IF EnableMonotonicConfig THEN v > collar_cfg ELSE v # collar_cfg

AdoptConfig(v) ==
    IF OfferAdopted(v)
    THEN /\ collar_cfg' = v
         /\ collar_cfg_high' = Max(collar_cfg_high, v)
    ELSE UNCHANGED <<collar_cfg, collar_cfg_high>>

\* A transient failure keeps the batch queued. Broken variant: pop it.
KeepOnTransient ==
    IF EnableKeepOnTransient
    THEN UNCHANGED queue
    ELSE queue' = SubSeq(queue, Len(pending) + 1, Len(queue))

\* An answer for the batch the collar awaits. The protocol carries no
\* request id, so an answer to an earlier, identical request is accepted.
Answerable(p) == awake /\ pending # <<>> /\ p.batch = pending

\* Accepted (201) / DuplicateAccepted (409): adopt a newer config, pop the
\* batch, reset the backoff, keep flushing.
CollarRecvAck ==
    \E p \in BagToSet(resps) :
        /\ Answerable(p)
        /\ p.status \in {201, 409}
        /\ resps' = Take(resps, p)
        /\ AdoptConfig(p.cfg)
        /\ queue' = SubSeq(queue, Len(p.batch) + 1, Len(queue))
        /\ backoff' = FALSE
        /\ isolating' = IF isolating > 0 THEN isolating - 1 ELSE 0
        /\ pending' = <<>>
        /\ UNCHANGED <<malformed, evicted, dropped_malformed, awake,
                       requests_left>>
        /\ UNCHANGED <<reqs, backend_vars>>

\* MalformedRejected (400) on a multi-fix batch: retry it one fix at a time.
\* Broken variant: drop the whole batch as malformed.
CollarRecvRejectBatch ==
    \E p \in BagToSet(resps) :
        /\ Answerable(p)
        /\ p.status = 400
        /\ Len(p.batch) > 1
        /\ resps' = Take(resps, p)
        /\ pending' = <<>>
        /\ IF EnableMalformedIsolation
           THEN /\ isolating' = Len(p.batch)
                /\ UNCHANGED <<queue, dropped_malformed>>
           ELSE /\ queue' = SubSeq(queue, Len(p.batch) + 1, Len(queue))
                /\ dropped_malformed' = dropped_malformed \cup Range(p.batch)
                /\ UNCHANGED isolating
        /\ UNCHANGED <<malformed, evicted, backoff, awake, requests_left,
                       collar_cfg, collar_cfg_high>>
        /\ UNCHANGED <<reqs, backend_vars>>

\* MalformedRejected (400) on a single fix: pop and count it; no backoff.
CollarRecvRejectFix ==
    \E p \in BagToSet(resps) :
        /\ Answerable(p)
        /\ p.status = 400
        /\ Len(p.batch) = 1
        /\ resps' = Take(resps, p)
        /\ queue' = Tail(queue)
        /\ dropped_malformed' = dropped_malformed \cup {Head(queue)}
        /\ isolating' = IF isolating > 0 THEN isolating - 1 ELSE 0
        /\ pending' = <<>>
        /\ UNCHANGED <<malformed, evicted, backoff, awake, requests_left,
                       collar_cfg, collar_cfg_high>>
        /\ UNCHANGED <<reqs, backend_vars>>

CollarRecv == CollarRecvAck \/ CollarRecvRejectBatch \/ CollarRecvRejectFix

\* Acknowledged and config adopted, but pop_batch fails (QueueError): the
\* flush stops with the batch still queued, and the board still saves the
\* config. The next wake re-sends the batch and gets 409.
CollarAckPopFails ==
    \E p \in BagToSet(resps) :
        /\ Answerable(p)
        /\ p.status \in {201, 409}
        /\ resps' = Take(resps, p)
        /\ AdoptConfig(p.cfg)
        /\ Sleep
        /\ UNCHANGED <<malformed, queue, evicted, dropped_malformed, backoff>>
        /\ UNCHANGED <<reqs, backend_vars>>

\* TransientFailure: the pending request is answered with a transient
\* status, by the network (an injected 5xx or 429) or by the backend (a
\* rolled-back transaction, 500); nothing is committed. Keep the batch, back
\* off, end the flush. The answer is consumed at once: on the collar it has
\* the effect of a transport error (CollarTimeout), and one that reaches a
\* closed connection is a lost request (NetDropReq).
CollarRecvTransient ==
    /\ awake
    /\ pending # <<>>
    /\ BagIn(pending, reqs)
    /\ reqs' = Take(reqs, pending)
    /\ backoff' = TRUE
    /\ KeepOnTransient
    /\ Sleep
    /\ UNCHANGED <<malformed, evicted, dropped_malformed, collar_cfg,
                   collar_cfg_high>>
    /\ UNCHANGED <<resps, backend_vars>>

\* The request or an answer to it is still in the network.
ExchangeAlive ==
    \/ BagIn(pending, reqs)
    \/ \E p \in BagToSet(resps) : p.batch = pending

\* No answer in time (transport error): keep the batch, back off, end the
\* flush. The request may still be in flight and reach the backend later.
CollarTimeout ==
    /\ awake
    /\ pending # <<>>
    /\ backoff' = TRUE
    /\ KeepOnTransient
    /\ Sleep
    /\ UNCHANGED <<malformed, evicted, dropped_malformed, collar_cfg,
                   collar_cfg_high>>
    /\ UNCHANGED <<net_vars, backend_vars>>

\* Power loss while an exchange is open (for example after the backend
\* committed, before pop_batch): RAM and RTC state are lost, flash is kept.
CollarPowerLoss ==
    /\ awake
    /\ pending # <<>>
    /\ backoff' = FALSE
    /\ Sleep
    /\ UNCHANGED <<malformed, queue, evicted, dropped_malformed, collar_cfg,
                   collar_cfg_high>>
    /\ UNCHANGED <<net_vars, backend_vars>>

\* The backoff delay elapses.
BackoffExpire ==
    /\ backoff
    /\ backoff' = FALSE
    /\ UNCHANGED <<malformed, queue, evicted, dropped_malformed, awake,
                   requests_left, isolating, pending, collar_cfg,
                   collar_cfg_high>>
    /\ UNCHANGED <<net_vars, backend_vars>>

-----------------------------------------------------------------------------
\* Network

NetDropReq ==
    \E b \in BagToSet(reqs) :
        /\ reqs' = Take(reqs, b)
        /\ UNCHANGED <<collar_vars, resps, backend_vars>>

NetDupReq ==
    \E b \in BagToSet(reqs) :
        /\ InFlight < MaxInFlight
        /\ reqs' = Put(reqs, b)
        /\ UNCHANGED <<collar_vars, resps, backend_vars>>

\* A lost answer, including after the backend committed (the 504 case).
NetDropResp ==
    \E p \in BagToSet(resps) :
        /\ resps' = Take(resps, p)
        /\ UNCHANGED <<collar_vars, reqs, backend_vars>>

\* An answer for an exchange the collar no longer waits for reaches a closed
\* connection and is discarded.
NetDeliverStaleResp ==
    \E p \in BagToSet(resps) :
        /\ p.batch # pending
        /\ resps' = Take(resps, p)
        /\ UNCHANGED <<collar_vars, reqs, backend_vars>>

-----------------------------------------------------------------------------
\* Backend

\* geofence.decide, for the one modeled safe zone.
GeofenceDecide(z, inside, t) ==
    IF z.at = 0
    THEN \* RecordInitial
         [state |-> [inside |-> inside, at |-> t], alert |-> FALSE]
    ELSE IF EnableStaleGeofenceGuard /\ t < z.at
         THEN \* IgnoreStale
              [state |-> z, alert |-> FALSE]
         ELSE \* Advance, with an alert iff the boundary was crossed
              [state |-> [inside |-> inside, at |-> t],
               alert |-> inside # z.inside]

\* battery.decide. There is no RecordInitial: the device starts at Normal
\* with a NULL updated_at, so its first point can already raise an alert.
BatteryDecide(s, pct, t) ==
    IF EnableStaleBatteryGuard /\ s.at # 0 /\ t < s.at
    THEN \* Keep: the point is older than the stored tier
         [state |-> s, alert |-> FALSE]
    ELSE \* Advance
         LET next == NextTier(s.tier, pct) IN
         [state |-> [tier |-> next, at |-> t],
          alert |-> BatteryAlertFor(s.tier, next)]

\* ingest.store_point: insert unless the row exists, then evaluate.
StorePoint(db, t) ==
    IF EnableDedupe /\ db.stored[t] > 0
    THEN db   \* Conflict: a duplicate is skipped and not evaluated
    ELSE LET o == db.obs[t]
             z == GeofenceDecide(db.geo, o.inside, t)
             c == BatteryDecide(db.bat, o.level, t)
         IN [db EXCEPT
               !.stored[t] = Min(@ + 1, 2),
               !.inserted = @ + 1,
               !.geo = z.state,
               !.geo_alert[t] =
                   IF z.alert
                   THEN [n |-> Min(@.n + 1, 2), from |-> db.geo.at]
                   ELSE @,
               !.bat = c.state,
               !.bat_alert[t] =
                   IF c.alert
                   THEN [n |-> Min(@.n + 1, 2), from |-> db.bat.at,
                         before |-> db.bat.tier, after |-> c.state.tier]
                   ELSE @]

\* ingest.store_all: the points of one batch, oldest first.
RECURSIVE StoreAll(_, _)
StoreAll(db, pts) ==
    IF pts = <<>> THEN db ELSE StoreAll(StorePoint(db, Head(pts)), Tail(pts))

\* handlers/telemetry.gleam create_batch: 201 if a point was stored,
\* else 409. Both carry the device's config; the broken variant drops it
\* from the 409.
Answer(b, inserted) ==
    IF inserted > 0
    THEN [batch |-> b, status |-> 201, cfg |-> backend_cfg]
    ELSE [batch |-> b, status |-> 409,
          cfg |-> IF EnableConfigOn409 THEN backend_cfg ELSE NoConfig]

\* Points of b never stored before: their observation is chosen now.
FirstSeen(b) == Range(b) \cap {t \in Ts : stored[t] = 0}

\* The transaction's effect on the backend rows, given the observations.
Ingest(b, seen) ==
    StoreAll([stored |-> stored, obs |-> seen, geo |-> geo, bat |-> bat,
              geo_alert |-> geo_alert, bat_alert |-> bat_alert,
              inserted |-> 0], b)

\* POST /api/v1/telemetry/batch: validation, then one transaction under the
\* device row lock (ingest.ingest).
BackendHandle ==
    \E b \in BagToSet(reqs) :
        /\ reqs' = Take(reqs, b)
        /\ IF EnableBatchValidation /\ \E t \in Range(b) : malformed[t]
           THEN \* telemetry_batch.validate: all or nothing; 400 without config
                /\ resps' = Put(resps, [batch |-> b, status |-> 400,
                                        cfg |-> NoConfig])
                /\ UNCHANGED backend_vars
           ELSE \E o \in [FirstSeen(b) -> Observations] :
                LET seen == [t \in Ts |-> IF t \in FirstSeen(b) THEN o[t]
                                                               ELSE obs[t]]
                    db == Ingest(b, seen)
                IN /\ stored' = db.stored
                   /\ obs' = seen
                   /\ geo' = db.geo
                   /\ bat' = db.bat
                   /\ geo_alert' = db.geo_alert
                   /\ bat_alert' = db.bat_alert
                   /\ resps' = Put(resps, Answer(b, db.inserted))
                   /\ UNCHANGED backend_cfg
        /\ UNCHANGED collar_vars

\* PATCH /api/v1/devices/:id/config bumps config_version. Horizon of the
\* bounded scenario: owners stop patching before the last fix is taken.
BackendPatchConfig ==
    /\ backend_cfg < MaxConfigVersion
    /\ Len(malformed) < MaxFixes
    /\ backend_cfg' = backend_cfg + 1
    /\ UNCHANGED <<collar_vars, net_vars, stored, obs, geo, bat, geo_alert,
                   bat_alert>>

-----------------------------------------------------------------------------
Next ==
    \/ CollarWakeWithFix
    \/ CollarWakeNoFix
    \/ CollarSend
    \/ CollarEndWake
    \/ CollarRecvAck
    \/ CollarRecvRejectBatch
    \/ CollarRecvRejectFix
    \/ CollarAckPopFails
    \/ CollarRecvTransient
    \/ CollarTimeout
    \/ CollarPowerLoss
    \/ BackoffExpire
    \/ BackendHandle
    \/ NetDropReq
    \/ NetDupReq
    \/ NetDropResp
    \/ NetDeliverStaleResp
    \/ BackendPatchConfig

\* Faults. Safety is checked with faults possible at every step; liveness
\* assumes that they eventually stop (FaultsEventuallyStop).
Fault ==
    \/ CollarWakeNoFix /\ Len(malformed) < MaxFixes    \* GNSS failure
    \/ CollarRecvTransient                             \* 5xx, 429
    \/ CollarTimeout /\ ExchangeAlive                  \* slow, not lost
    \/ CollarPowerLoss
    \/ CollarAckPopFails
    \/ NetDropReq
    \/ NetDupReq
    \/ NetDropResp

\* Fairness: every assumption the liveness properties rely on.
\*
\*  F1 WF CollarWake: the RTC alarm keeps waking the collar.
\*  F2 WF CollarSend and WF CollarEndWake: a running flush makes progress.
\*  F3 WF BackoffExpire: every backoff delay elapses.
\*  F4 WF CollarRecv: an answer waiting for the collar is read.
\*  F5 WF CollarTimeout on a dead exchange (no copy of the request and no
\*     answer in the network): the HTTP timeout fires.
\*  F6 WF BackendHandle: requests in flight reach the backend.
\*  F7 WF NetDeliverStaleResp: late answers leave the network.
\*  F8 FaultsEventuallyStop: drops, duplicates, transient statuses,
\*     premature timeouts, power losses, failed pops and GNSS failures
\*     happen only finitely often (eventual reliability). This is stronger
\*     than per-message fair-lossy links, which would need strong fairness
\*     per batch; it keeps TLC's liveness check to weak fairness only.
FaultsEventuallyStop == <>[][~Fault]_vars

Fairness ==
    /\ WF_vars(CollarWake)
    /\ WF_vars(CollarSend)
    /\ WF_vars(CollarEndWake)
    /\ WF_vars(BackoffExpire)
    /\ WF_vars(CollarRecv)
    /\ WF_vars(CollarTimeout /\ ~ExchangeAlive)
    /\ WF_vars(BackendHandle)
    /\ WF_vars(NetDeliverStaleResp)
    /\ FaultsEventuallyStop

Spec == Init /\ [][Next]_vars /\ Fairness

-----------------------------------------------------------------------------
\* Safety

TypeOK ==
    /\ malformed \in Seq(BOOLEAN) /\ Len(malformed) <= MaxFixes
    /\ queue \in Seq(Ts) /\ Len(queue) <= MaxQueueLen
    /\ evicted \subseteq Ts
    /\ dropped_malformed \subseteq Ts
    /\ backoff \in BOOLEAN
    /\ awake \in BOOLEAN
    /\ requests_left \in 0..MaxRequestsPerWake
    /\ isolating \in 0..MaxBatchSize
    /\ pending \in Batches \cup {<<>>}
    /\ collar_cfg \in 0..MaxConfigVersion
    /\ collar_cfg_high \in 0..MaxConfigVersion
    /\ IsABag(reqs) /\ BagToSet(reqs) \subseteq Batches
    /\ IsABag(resps) /\ BagToSet(resps) \subseteq Answers
    /\ InFlight <= MaxInFlight
    /\ stored \in [Ts -> 0..2]
    /\ obs \in [Ts -> Observations \cup {NotObserved}]
    /\ \A t \in Ts : (stored[t] > 0) = (obs[t] # NotObserved)
    /\ geo \in [inside : BOOLEAN, at : 0..MaxFixes]
    /\ bat \in [tier : Tiers, at : 0..MaxFixes]
    /\ backend_cfg \in 1..MaxConfigVersion
    /\ geo_alert \in [Ts -> [n : 0..2, from : 0..MaxFixes]]
    /\ bat_alert \in [Ts -> [n : 0..2, from : 0..MaxFixes,
                             before : Tiers, after : Tiers]]

\* The primary key holds: at most one row per (device_id, recorded_at).
NoDuplicateTelemetry == \A t \in Ts : stored[t] <= 1

\* Only fixes the collar took, and none of the malformed ones, are stored.
NoFabricatedTelemetry ==
    \A t \in StoredTs : t \in Generated /\ ~malformed[t]

\* A fix leaves flash only once the backend holds it, by eviction, or, if
\* it is malformed, after a 400: no valid fix is discarded.
NoValidFixDiscarded ==
    /\ \A t \in dropped_malformed : malformed[t]
    /\ \A t \in Generated \ Range(queue) :
          stored[t] > 0 \/ t \in evicted \/ t \in dropped_malformed

\* The collar never runs an older config_version than one it ran before,
\* nor one the backend has not issued.
ConfigVersionMonotonic ==
    /\ collar_cfg = collar_cfg_high
    /\ collar_cfg <= backend_cfg

\* At most one zone alert per recorded_at, and each one is a boundary
\* crossing from an older stored observation to this one: never for the
\* first (baseline) observation, never for a stale point, never without a
\* change.
GeofenceAlertIntegrity ==
    \A t \in Ts : geo_alert[t].n > 0 =>
        /\ geo_alert[t].n = 1
        /\ geo_alert[t].from \in 1..(t - 1)
        /\ obs[geo_alert[t].from].inside # obs[t].inside

Rank(tier) ==
    CASE tier = "Normal" -> 0 [] tier = "Low" -> 1 [] tier = "Critical" -> 2

\* At most one battery alert per recorded_at, and each one is a worsening
\* of the tier relative to an older state (or the initial Normal): never
\* for a stale point, never on recovery or an unchanged tier.
BatteryAlertIntegrity ==
    \A t \in Ts : bat_alert[t].n > 0 =>
        /\ bat_alert[t].n = 1
        /\ bat_alert[t].from \in 0..(t - 1)
        /\ Rank(bat_alert[t].after) > Rank(bat_alert[t].before)
        /\ bat_alert[t].after = NextTier(bat_alert[t].before, obs[t].level)

\* ROADMAP V5: "at most one alert per transition", for zones and battery.
AtMostOneAlertPerTransition == GeofenceAlertIntegrity /\ BatteryAlertIntegrity

\* The action form of ConfigVersionMonotonic.
ConfigVersionNeverDecreases == [][collar_cfg' >= collar_cfg]_collar_cfg

-----------------------------------------------------------------------------
\* Liveness, under Fairness

Settled(t) == stored[t] > 0 \/ t \in evicted \/ t \in dropped_malformed

\* Every fix the collar takes is eventually stored, unless it is evicted
\* from the full queue or dropped as malformed:
\*
\*     \A t \in Ts : (t \in Generated) ~> Settled(t)
\*
\* Both sides are stable (SettledIsStable), and for stable P and Q,
\* P ~> Q is equivalent to <>[](P => Q), which TLC checks without a
\* tableau.
EventuallyStored == <>[](\A t \in Ts : t \in Generated => Settled(t))

\* Backs the rewrite above: a fix, once taken, stays taken, and once
\* settled stays settled.
SettledIsStable ==
    [][\A t \in Ts : /\ t \in Generated => t \in Generated'
                     /\ Settled(t) => Settled(t)']_vars

\* The collar eventually runs the backend's config_version for good. The
\* owner stops patching before the last fix is taken, and that fix is
\* well-formed, so its acknowledgement carries the final version.
ConfigConverges == <>[](collar_cfg = backend_cfg)

=============================================================================
