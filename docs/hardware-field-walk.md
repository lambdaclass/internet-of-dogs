# First field walk: a LILYGO T-SIM7080G-S3 collar on battery, Live mode, LTE Cat-M1 to the production backend

This file records the first untethered run of the production firmware on
the physical LILYGO T-SIM7080G-S3 used in
[hardware-bringup-boot-log.md](hardware-bringup-boot-log.md),
[hardware-bench-tests.md](hardware-bench-tests.md) and
[hardware-modem-diagnostic.md](hardware-modem-diagnostic.md): a
neighbourhood walk on `2026-12-21` from `21:11:42Z` to `21:45:53Z`, on
battery, with the collar provisioned against the production backend and
switched to Live mode.

Unlike those bench runs, this one used no bench feature and no AT loop of
its own: the provisioned wake (`tracker_core::run_wake_cycle` driving the
real SIM7080G through `sim7080g::ModemSession`) took every fix and made
every upload. 9 fixes were taken and all 9 were uploaded over LTE Cat-M1
and HTTPS (TLS 1.2) and stored by the backend with `201 Created`, with no
error and no duplicate.

The walk also exposed three gaps, each fixed in code on the branch that
adds this file (see [Three findings](#three-findings-and-the-follow-up-fixes)):

1. the 45 s default `gnss_timeout_warm_s` is too short for a fix after a
   deep sleep that cuts the modem supply (`DC3`); it is 75 s now;
2. in Live mode (`live_interval_s = 30`) the collar reported every 71 to
   86 s, not every 30 s, because every wake started GNSS from scratch; a
   Live collar now keeps the modem powered between cycles;
3. every stored fix had `signal_rssi = NULL`; the uplink now reads the
   signal once the data session is up and stamps it on the fixes it sends.

Two wired captures since, both in
[hardware-modem-upload-log.md](hardware-modem-upload-log.md), ran these
fixes on the modem. On 2026-12-22 the third one worked (`signal_rssi = -67`,
stored with `201`), but the second did not hot start: a stalled
`+CGNSXTRA: -2` made every GNSS start a cold start. On 2026-12-23, with that
corrected, a warm cycle had its first qualifying fix after 25.4 s, and fast
attaches got their signal too (-69 dBm). The Live cadence, the battery cost
and the 75 s timeout still need a second untethered walk (see
[What remains open](#what-remains-open)).

No serial console was attached during the walk. Every figure below comes
from the backend: the rows the production TimescaleDB stored in
`telemetry`, and the backend's API responses. Statements about what the
firmware did between two stored fixes (a GNSS timeout, a deep sleep) are
inferred from the timing and from the code at `b87e796`, and are marked as
such.

## Setup and provenance

| Item | Value |
| --- | --- |
| Date | `2026-12-21` UTC; first fix `21:11:42Z`, last fix `21:45:53Z` (34.2 min) |
| Board | LILYGO T-SIM7080G-S3, the board of the earlier hardware logs: `ESP32-S3` chip revision `v0.2`, a real `AXP2101` PMU (chip id `0x4a`), SIM7080G at firmware revision `1951B17SIM7080` |
| Power | A Samsung 18650 cell only; no USB cable during the walk |
| SIM and network | A consumer Movistar Argentina SIM, LTE Cat-M1, PLMN `722-07` |
| Firmware | The default provisioned image of commit `b87e796` (`main` at the time; no cargo feature), built with `firmware/scripts/build-esp32s3.sh`. `lilygo-t-sim7080g-s3.elf` SHA-256 prefix `5a6e7de4` |
| Provisioning | Read from flash: device id, backend URL, bearer token, APN, and the backend's CA certificate (synced to the modem). None of them is reproduced here |
| Backend | The production Elixir/Phoenix backend at commit `b87e796`, at `internet-of-dogs.lambdaclass.com` (transition alias `pet-tracker.lambdaclass.com`), behind Caddy: TLS 1.2, an RSA-2048 Let's Encrypt certificate chaining to `ISRG Root X1` |
| Collar configuration | `config v2` from the backend, adopted over the air before the walk and kept across deep sleeps: `tracking_mode = live`, `live_interval_s = 30`, `gnss_timeout_warm_s = 45` (the default then), every other field at its default |
| Measurements | The 9 `telemetry` rows of the device and the backend's API responses. `lag` is `received_at - recorded_at`; `delta` is the time since the previous fix; `step` is the straight-line distance from the previous fix, computed from the stored coordinates (which are not reproduced) |

### Privacy redactions

Nothing in this file locates the walk. Left out on purpose: every latitude
and longitude, the route, street and neighbourhood names, the serving cell
(cell id, TAC, eNB), every IP address (the collar's, the carrier's and the
server's), the device id, the bearer token and the owner account. Times are
UTC; distances are only relative (from one fix to the next).

## The 9 fixes

Times are UTC. `received` is the backend's `received_at` truncated to the
second; `lag` is rounded to the nearest second from the sub-second
`received_at`, so it can be one more than the difference of the two
columns. `RSSI` is the stored `signal_rssi`.

| # | recorded | received | lag (s) | delta (s) | step (m) | accuracy (m) | altitude (m) | speed (m/s) | battery | RSSI |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | `21:11:42` | `21:11:49` | 8 | - | - | 4.3 | 14.1 | 1.04 | 92 % | `NULL` |
| 2 | `21:12:54` | `21:13:02` | 8 | 72 | 41.5 | 7.9 | -0.2 | 1.16 | 92 % | `NULL` |
| 3 | `21:14:13` | `21:14:20` | 7 | 79 | 83.4 | 3.5 | 9.4 | 1.15 | 92 % | `NULL` |
| 4 | `21:15:24` | `21:15:32` | 8 | 71 | 48.8 | 4.0 | 5.0 | 0.00 | 92 % | `NULL` |
| 5 | `21:16:42` | `21:16:50` | 9 | 78 | 80.0 | 8.3 | 8.9 | 1.16 | 92 % | `NULL` |
| 6 | `21:18:08` | `21:18:17` | 9 | 86 | 17.9 | 4.7 | 5.9 | 1.27 | 92 % | `NULL` |
| 7 | `21:22:13` | `21:22:20` | 7 | 245 | 167.5 | 3.5 | 15.4 | 1.18 | 92 % | `NULL` |
| 8 | `21:23:24` | `21:23:31` | 8 | 71 | 71.9 | 5.8 | 9.8 | 1.26 | 92 % | `NULL` |
| - | *indoors from about `21:23Z` to `21:45Z`: no fix stored* | | | | | | | | | |
| 9 | `21:45:53` | `21:46:00` | 8 | 1349 | 371.9 | 7.7 | 50.3 | 0.05 | 90 % | `NULL` |

Totals and averages:

- **Uploads:** 9 of 9 fixes stored, each answered `201 Created`; no error,
  no `409` duplicate. Every fix reached the backend 7 to 9 s after it was
  taken (average 8.0 s), so each wake uploaded its own fix before going
  back to sleep.
- **Horizontal accuracy** (`accuracy_m`, the modem's HPA): 3.5 to 8.3 m,
  average 5.5 m. Every fix passed the firmware's fix gates (HDOP <= 3.5,
  accuracy <= 50 m, at least 4 satellites, 2 consecutive reports).
- **Distance:** 883 m, the sum of the 8 straight-line steps. The path
  walked was longer: the steps cut corners, and nothing was recorded
  between two fixes or indoors.
- **Interval between fixes outdoors:** 71 to 86 s (fixes 1 to 6 and 7 to 8),
  against `live_interval_s = 30`. See finding 2.
- **Battery:** 92 % to 90 % over the 34.2 min, as reported by the AXP2101
  fuel gauge with each fix (an integer percentage, so the drop is only
  known to within about 1 %).
- **Signal strength:** `NULL` on every row. See finding 3.

Reading the gaps (inferred; no serial log):

- **Fix 6 to fix 7, 245 s.** A wake that gets a fix takes 71 to 86 s from
  one fix to the next here. 245 s fits two wakes in between whose GNSS
  timed out at the 45 s warm timeout without a fix (each about 45 s of
  GNSS, a short boot and a 30 s sleep), followed by one that got its fix.
  A wake without a fix uploads nothing when the queue is empty, which
  matches the absence of rows. See finding 1.
- **Fix 8 to fix 9, 1349 s.** The collar was indoors for about 20 minutes.
  No row was stored, so no wake got a fix there, and nothing was queued to
  upload. Fix 9, the first one back outdoors, was taken and uploaded like
  every other: the collar recovered without any intervention.

## What passed on real silicon

For the first time, the production path ran end to end on the physical
board, untethered:

- **The provisioned wake loop of `b87e796`** on battery: boot from deep
  sleep, provisioning and configuration read from flash, the real AXP2101
  battery reading attached to every fix, and a deep sleep after every wake.
- **The production GNSS path on the real modem.** `ModemSession` and
  `Modem::acquire_fix` took 9 fixes on the SIM7080G, in the production wake
  order (GNSS first, cellular RF off), and each passed the fix gates with
  an accuracy between 3.5 and 8.3 m. The bench runs of
  [hardware-modem-diagnostic.md](hardware-modem-diagnostic.md) had only
  seen fixes through the diagnostic's own AT loop.
- **Data over the PDP context, and the `201` upload.** Every fix went out
  through `ModemSession`'s uplink over LTE Cat-M1: DNS, TCP and TLS 1.2 to
  the production host, the modem verifying the server's chain against the
  `ISRG Root X1` certificate provisioned into it, then
  `POST /api/v1/telemetry/batch` with the bearer token. 9 of 9 were stored
  with `201 Created`, with no error and no duplicate, 7 to 9 s after they
  were taken.
- **The configuration downlink.** The collar ran `config v2` (Live,
  `live_interval_s = 30`), which it had taken from a piggybacked `"config"`
  on an upload response and saved to flash, and kept across every deep
  sleep of the walk.
- **Indoor-to-outdoor recovery.** About 20 minutes indoors without a fix,
  then a normal fix and upload on the first wake back outdoors.
- **Battery.** 2 % over 34.2 min of Live tracking, on a fuel-gauge reading.

These close two items that every earlier hardware log left open: a fix
taken by the production `acquire_fix`, and a `201` upload over cellular
through `ModemSession`. The AT transcript and the HTTP exchange that M3 of
[ROADMAP.md](../ROADMAP.md) also asks for could not come from this walk (no
serial log was taken). They were captured the next day, in
[hardware-modem-upload-log.md](hardware-modem-upload-log.md). See also
[What remains open](#what-remains-open).

## Three findings and the follow-up fixes

The fixes below are on the branch that adds this file, covered by host
tests and a clean Xtensa release build. None of them had run on hardware
when this file was written. What the wired captures of 2026-12-22 and
2026-12-23 ([hardware-modem-upload-log.md](hardware-modem-upload-log.md))
showed since is noted under each; the rest needs a second walk (see
[What remains open](#what-remains-open)).

### Finding 1: the 45 s warm GNSS timeout is too short after a deep sleep

The firmware grants `gnss_timeout_warm_s` once a previous fix is known
(`RtcState::last_fix`), assuming the receiver can warm or hot start. But
the board cuts the modem supply (`DC3`) for every deep sleep, so the
SIM7080G loses its ephemeris and time and restarts from scratch on every
wake. Here that took about 33 to 48 s to a fix that passes the gates
(estimated from the 71 to 86 s intervals, minus about 8 s of upload, a 30 s
sleep and the boot). A 45 s timeout sits inside that spread, and the 245 s
gap is consistent with two wakes that timed out (see above).
[research/power-budget.md](../research/power-budget.md) had flagged the
risk of a warm timeout on a receiver that is cold after a `DC3` cycle.

**Fix:** the default `gnss_timeout_warm_s` is 75 s (still `<=` the 90 s
cold default, inside `10..=300`), in every place that defines it:

- `protocol/vectors/device_config.json` (the `defaults` block and the
  factory-defaults vectors) and the table in
  [protocol/README.md](../protocol/README.md);
- the firmware's `DeviceConfig::DEFAULT` and `host-sim`'s mock backend;
- the backend's `DeviceConfig.default/1`, and the column default through a
  new migration,
  [011_raise_gnss_timeout_warm_default.sql](../backend/priv/migrations/011_raise_gnss_timeout_warm_default.sql)
  (migrations `001` to `010` are unchanged).

The migration changes only the column default. Devices that already exist
keep their stored value and their `config_version`: the walk's collar is
still at `config v2` with 45 s until its owner patches
`gnss_timeout_warm_s` (which bumps it to `config v3`).

**Since then:** the collar runs `config v7` with
`gnss_timeout_warm_s = 75`. In the wired capture, a cold start took 88.3 s
to its first fix, under the 90 s cold timeout. 75 s would not have been
enough for that one.

### Finding 2: Live mode reported every 71 to 86 s, not every 30 s

Every wake ran the same way: boot from deep sleep, power the modem on,
acquire a fix from scratch (33 to 48 s), attach and upload (about 8 s),
power the modem off, and deep-sleep the full `live_interval_s` (30 s). The
interval between fixes was therefore the sum, 71 to 86 s, instead of 30 s.

**Fix:** a Live collar now keeps its modem warm between cycles, within one
boot:

- `tracker_core::policy::live_warm_decision` (pure, unit-tested) returns
  `StayWarm { wait_s }` only if the cycle was not inert by the boot-loop
  breaker, the battery was read, no modem hard reset happened, fewer than
  `MAX_LIVE_WARM_CYCLES` (60, about 30 minutes) warm cycles ran in this
  boot, the effective mode of the active configuration is Live (so a Low
  or Critical battery, or a downlinked switch to Normal or Eco, ends it),
  and GNSS got a fix (so a collar that walks indoors cuts `DC3` and
  deep-sleeps at once). `wait_s` is the rest of the interval
  (`next_sleep_s - cycle_elapsed_s`), at least `MIN_LIVE_WARM_WAIT_S`
  (5 s). Anything else is `DeepSleep`, the old behaviour.
- `sim7080g::ModemSession::park_idle` closes and detaches the data session
  (`AT+SHDISC`, `AT+CNACT=0,0`) and leaves the modem `Idle` with `DC3` on
  and the GNSS antenna (`BLDO2`) off. It never powers on a modem that is
  off.
- The board's `run_wake` loops: after a cycle, on `StayWarm`, it parks the
  modem, waits in 1 s ticks (the user button ends the wait), sets the RTC
  clock to the time really elapsed, saves `RtcState` to RTC memory (so a
  reset in the next cycle keeps the boot count, the anchor and the
  backoff), and runs the next cycle. Each cycle is still bounded by the
  300 s RWDT wake ceiling, which only this loop feeds, between cycles
  (`Watchdogs::feed_between_live_cycles`); nothing inside a cycle can.

**Since then:** the first wired capture shows the loop working (modem
parked, second cycle 5 s later) but not the hot start. The modem was still
at `+CGNSXTRA: -2`, so `start_gnss` sent `AT+CGNSCOLD` in the warm cycle too
and discarded the GNSS state. The driver now prepares the engine once per
modem power-on (see
[finding 2 of the upload log](hardware-modem-upload-log.md#finding-2-cgnsxtra--2-never-cleared-so-every-start-was-a-cold-start)).

With that change, on 2026-12-23, one warm cycle had its first qualifying
fix 25.4 s after `AT+CGNSPWR=1`, against 69.0 s for the cold start before
it. The cycle after that accepted a stale fix (see the
[follow-up capture](hardware-modem-upload-log.md#follow-up-capture-2026-12-23-post-atshconn-rssi-and-warm-live-cycles-on-silicon)).

The expectation was a hot start of a few seconds, and fixes about every
30 s outdoors. The first was not seen, and the second has not been measured
over a walk. The current drawn during the warm wait (the ESP32-S3 awake, the
modem idle on `DC3`) has not been measured either, so the battery cost of
Live mode after this change is unknown.

### Finding 3: every fix was stored with `signal_rssi = NULL`

Two independent causes, both in `sim7080g` at `b87e796`:

1. The attach read `AT+CSQ` right after registration, before the PDP
   context was up. On this network a warm attach registers in about
   1.7 s, and the bench capture of exactly that case (Run 2 of
   [hardware-modem-diagnostic.md](hardware-modem-diagnostic.md)) shows the
   modem still answering `+CSQ: 99,99` (not known) right after
   `+CEREG: 2,1`, which leaves `AttachInfo::rssi_dbm` at `None`. The walk
   itself has no serial log, so this is the likely state of its attaches,
   not an observation of them.
2. `ModemUplink::upload` encoded the batch before attaching, and a fix
   never has a signal strength of its own: it is taken while GNSS owns the
   RF front end, with cellular RF off. Even a known attach RSSI could not
   reach the body. This cause alone explains a `NULL` on every row.

**Fix:** the attach reads `AT+CSQ` as its last step, once the PDP context
is confirmed active (new or reused), and asks once more 250 ms later if
the answer is `99,99`; a known answer costs no extra command, and a failed
read never fails the attach. The uplink now attaches first, takes the
attach's signal strength (or makes one more best-effort `AT+CSQ` if the
attach had none), stamps it on every fix of the batch that has none (a fix
that already carries one keeps it), and only then encodes and POSTs the
batch. An empty batch is still refused before the modem is touched.

**Since then:** in the wired capture, `AT+CSQ` answered `+CSQ: 23,99`
right after the PDP context came up, and the backend stored
`signal_rssi = -67` with `201`. That attach took 8.0 s to register. For a
fast attach that still answers `99,99`, the uplink now asks once more after
`AT+SHCONN`. On 2026-12-23 that gave -69 dBm on two such attaches out of
two.

## What remains open

Closed since by the wired capture of 2026-12-22
([hardware-modem-upload-log.md](hardware-modem-upload-log.md)):

- **The verbatim AT transcript and HTTP exchange (M3)** of one provisioned
  wake, redacted, from the first `AT` to the `201` answer.
- **The HTTP/TLS AT timings (M3):** `AT+SHCONN` 2,779 ms, `AT+SHREQ` 718 ms,
  `AT+SHREAD` 77 ms for 657 B.

Closed since by the wired capture of 2026-12-23 (same file):

- **The signal on a fast attach:** `AT+CSQ` after `AT+SHCONN` answered on
  two attaches out of two.
- **A warm GNSS start without `AT+CGNSCOLD`:** measured once, 25.4 s to the
  first qualifying fix.

Still open:

- **The `SimModem` calibration (M3).** Its defaults still answer in zero
  virtual time.
- **A second walk that measures the fixes:** the time to a fix with a 75 s
  warm timeout after a `DC3` cycle (and how often 75 s still runs out), the
  interval between Live fixes and the time to each fix with the modem kept
  warm, a non-`NULL` `signal_rssi` on every stored fix, and the battery drop
  of the same walk in the new Live mode.
- **A stale fix after a quick GNSS restart,** seen once on 2026-12-23: the
  modem repeated the previous position as a new fix, and the driver has no
  guard against it.
- **Current draw.** Nothing was measured on a power profiler: not the deep
  sleep, not the modem, and not the new warm wait.
- **Everything else the earlier logs left open:** 20 physical power cuts
  during flash writes; a brown-out reset; the 1,000-wake deep-sleep soak;
  an OTA update and a rollback; and the 72 h soak.
- **Field data beyond one walk.** One walk, one SIM, one carrier, one
  neighbourhood. TTFF distributions, coverage and battery life remain
  ROADMAP H1.
