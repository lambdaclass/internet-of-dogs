# Traced upload on a physical LILYGO T-SIM7080G-S3: GNSS fix, LTE-M attach, TLS 1.2, `201 Created`, and why warm Live cycles did not hot start

This file records two wired serial captures of the production wake on the
physical LILYGO T-SIM7080G-S3 used in
[hardware-bringup-boot-log.md](hardware-bringup-boot-log.md),
[hardware-bench-tests.md](hardware-bench-tests.md),
[hardware-modem-diagnostic.md](hardware-modem-diagnostic.md) and
[hardware-field-walk.md](hardware-field-walk.md). Both were taken outdoors
with a `bench-at-trace` build:

- **`2026-12-22`**, from `21:14:51Z` to `21:19:49Z`. Everything up to
  [Captured serial log](#captured-serial-log) is about this one, unless it
  says otherwise. It led to two driver changes.
- **`2026-12-23`**, from `19:41:52Z` to `19:46:34Z`. It ran those two
  changes on the modem. See the
  [follow-up capture](#follow-up-capture-2026-12-23-post-atshconn-rssi-and-warm-live-cycles-on-silicon).

`bench-at-trace` ([firmware/README.md](../firmware/README.md#bench-features-unprovisioned-builds))
changes nothing in the wake: `tracker_core::run_wake_cycle` drives the real
SIM7080G through `sim7080g::ModemSession`, as on the field walk. It only
logs every line on the modem UART with the time since boot, and hides the
bearer token. So this is the transcript the untethered walk could not
give: a real GNSS fix, uploaded over LTE Cat-M1 and HTTPS, and accepted by
the production backend with `201 Created`.

The first capture holds two boots:

- **Wake #5:** a GNSS cold start with no fix in 90 polls, then a graceful
  modem power-off and a 30 s deep sleep.
- **Wake #6, Live cycle 1:** a cold start with a fix, the attach, and the
  `201` upload. The collar then kept the modem powered for the next cycle.
- **Wake #6, warm Live cycle 2:** meant to hot start, but it cold-started.
  The capture ends before it got a fix.

It backs two M3 acceptance criteria in [ROADMAP.md](../ROADMAP.md): the
transcript and HTTP exchange of a `201` upload, and the HTTP/TLS half of
the AT timings. It also confirms one fix of the field walk and shows why
another did not work (see [Two findings](#two-findings)).

## Setup and provenance

| Item | Value |
| --- | --- |
| Date | `2026-12-22` UTC; the monitor connected at `21:14:51Z`, the last GNSS report reads `21:19:49Z` |
| Board | LILYGO T-SIM7080G-S3, the board of the earlier hardware logs: `ESP32-S3` chip revision `v0.2`, 16 MB flash, a real `AXP2101` PMU (chip id `0x4a`), SIM7080G at firmware revision `1951B17SIM7080` (read by the earlier diagnostic; a production wake does not ask for it) |
| Power | USB, no battery (`battery voltage ADC: no battery`) |
| SIM and network | A consumer Movistar Argentina SIM, LTE Cat-M1, APN `internet.gprs.unifon.com.ar` |
| Firmware | `bench-at-trace` build of `feat/bench-at-trace` (uncommitted work on top of `081197a`), built with `firmware/scripts/build-esp32s3.sh --features bench-at-trace`: `768,912` of `3,145,728` B, `24.44%` of `app0`. `lilygo-t-sim7080g-s3.elf` SHA-256 `c44106e665367d0c9bafe1ff91c6b1e50b67ea42b4d7fa413920e39fc1209bf7` |
| Not in that build | The two driver changes described under [Two findings](#two-findings), made because of this capture, and the firmware refactors merged to `main` after `081197a` (`#88`, `#90`, `#91` and `#94`). The branch that adds this file, `feat/at-trace-hotstart-rssi`, ports the tracer and the two changes onto `64e733e`, which has those refactors. That firmware ran on this board on `2026-12-23` ([follow-up capture](#follow-up-capture-2026-12-23-post-atshconn-rssi-and-warm-live-cycles-on-silicon)) |
| Toolchain | `rustc 1.95.0-nightly (95e5bda86 2026-04-15) (1.95.0.0)`, `espflash 4.4.0` |
| Backend | The production backend at `pet-tracker.lambdaclass.com`, the transition alias of `internet-of-dogs.lambdaclass.com`, behind Caddy: TLS 1.2, an RSA-2048 certificate chaining to `ISRG Root X1`, which the modem holds as `ca.pem` (1939 B) |
| Collar configuration | `config v7` from the backend: `tracking_mode = live`, `live_interval_s = 30`, `gnss_timeout_warm_s = 75`, `gnss_timeout_cold_s = 90` |
| Clock of the trace | `[N ms]` is the time since that boot. Each line is stamped when it is complete, so a duration below is the difference of two stamps |

### Privacy redactions

Exactly these edits were made to the captured lines:

1. **Position.** Every real latitude and longitude, in the `+CGNSINF`
   lines and in both JSON bodies, is replaced with `<redacted-lat>` and
   `<redacted-lon>`.
2. **Device id.** Replaced with `<redacted-device-id>`.
3. **Terminal colour codes** were removed.
4. **Repeated GNSS polls** are collapsed. A line `[... N polls omitted
   ...]` is not serial output: it says how many polls were left out, over
   which time, and what changed between them. No other AT command, and no
   line of the HTTP exchange, was left out.
5. **The start of the capture and of each boot** (flashing, the bootloader,
   the pin map) is left out. The board's MAC address was there; it is not
   reproduced. The first line of wake #6 is also missing from the capture:
   the monitor was still reconnecting to USB after the deep sleep.

The following are not edits:

- `<redacted>` after `"Authorization",` and `<redacted, 68 chars>` are the
  firmware hiding its own bearer token.
- `0.000000,0.000000` and `-38.419999,-63.580000` are the modem's own
  placeholders without a fix (`fix=0`, HPA 9,999 km and about 1,007 km).
  The second is its default position for Argentina, not the bench's
  location.
- Bodies over 256 bytes are split over several lines by the trace.
- The lengths `218` and `657` count the original bytes, so they do not
  match the redacted bodies.

The capture has no cell identity, IP address (`0.0.0.0` is an inactive
context) or e-mail address.

## Measured AT and HTTP/TLS timings

The columns of the table below:

- **Measured.** From the command to its final result, or to the URC where
  stated. Wake #6 unless noted. Logging each line takes a little time too,
  so without the trace a step may be slightly faster.
- **Production driver.** The budget the `sim7080g` driver gives the step
  (`sim7080g::timing`, `CellularConfig::new`, `GnssCriteria::DEFAULT`). The
  captured build kept the first group in `ModemConfig::DEFAULT`, with the
  same values.
- **`SimModem` default.** What the simulator does with
  `SimConfig::DEFAULT`. It answers as soon as a command is written, so an
  answered command takes 0 ms on its virtual clock.

| Step | Measured | Production driver | `SimModem` default |
| --- | --- | --- | --- |
| **GNSS** | | | |
| `AT+CFUN=0` | 525 ms (wake #5: 413 ms; cycle 2: 423 ms) | 10,000 ms | 0 ms |
| `AT+CGNSMOD?` | 24 ms, `1,1,0,0,0` (cycle 2: 23 ms) | 5,000 ms (`COMMAND_TIMEOUT_MS`) | 0 ms |
| `AT+CGNSXTRA` | **2,481 ms**, `-2` (wake #5: 2,497 ms; cycle 2: 2,487 ms) | 5,000 ms | `ERROR` (no file), 0 ms |
| `AT+CGNSPWR=1` | 7 ms | 5,000 ms | 0 ms |
| `AT+CGNSCOLD` | **1,106 ms** (wake #5: 1,104 ms; cycle 2: 1,109 ms) | 5,000 ms | 0 ms (not sent: not stalled) |
| First report with a fix, after `AT+CGNSPWR=1` | **88.3 s**, on poll 87 of 90 | 90 polls, 1,000 ms apart (`timeout_s: 90`) | on the first poll |
| `AT+CGNSPWR=0` | 104 ms | 5,000 ms | 0 ms |
| **Attach** | | | |
| `AT+CFUN=1` | **997 ms** | 10,000 ms | 0 ms |
| `AT+CPIN?` | 6 ms, `+CME ERROR: 13`; asked again 1 s later: 4 ms, `READY` | 10 attempts, 1 s apart (`sim_ready_attempts`) | `READY` at once, 0 ms |
| `AT+CNMP=38` / `AT+CMNB=3` | 2 ms / 3 ms | 5,000 ms each | 0 ms |
| `AT+CEREG?` until registered | **8,024 ms** (5th poll) | 180,000 ms (`attach_timeout_ms`), polled every 2,000 ms | registered on the 2nd poll, 2,000 ms virtual |
| `AT+CNACT?` | 16 ms | 5,000 ms | 0 ms |
| `AT+CNCFG=0,1,"<apn>"` | 5 ms | 5,000 ms | 0 ms |
| `AT+CNACT=0,1` to `+APP PDP: 0,ACTIVE` | **432 ms** (`OK` after 12 ms) | 5,000 ms, then 30,000 ms (`pdp_timeout_ms`) | 0 ms |
| `AT+CSQ` | 4 ms, `23,99` (-67 dBm) | 5,000 ms, asked again once after 250 ms if unknown | 0 ms, `20,99` (-73 dBm) |
| **HTTPS upload** | | | |
| `AT+SHCONF`, `AT+CSSLCFG`, `AT+SHSSL` (6 commands) | 2 to 6 ms each | 5,000 ms each | 0 ms |
| `AT+SHCONN` (DNS, TCP, TLS 1.2) | **2,779 ms** | 60,000 ms (`HTTP_CONNECT_TIMEOUT_MS`) | 0 ms |
| `AT+SHCHEAD` | 6 ms | 5,000 ms | 0 ms |
| `AT+SHAHEAD="Content-Type",...` | 2 ms | 5,000 ms | 0 ms |
| `AT+SHAHEAD="Authorization",<redacted>` | 2 ms | 5,000 ms | 0 ms |
| `AT+SHBOD=218,10000`, `>`, body, `OK` | 32 ms (prompt after 2 ms) | 15,000 ms (5,000 ms plus the 10,000 ms input window) | 0 ms |
| `AT+SHREQ="/api/v1/telemetry/batch",3` to `+SHREQ: "POST",201,657` | **718 ms** (`OK` after 15 ms) | 60,000 ms (`HTTP_REQUEST_TIMEOUT_MS`) | `201`, 0 ms |
| `AT+SHREAD=0,512` and `AT+SHREAD=512,145` (657 B) | **77 ms** in all (54 ms and 21 ms) | 5,000 ms per command | 0 ms |
| `AT+SHDISC` | 7 ms | 5,000 ms | 0 ms |
| **Park and power-off** | | | |
| `AT+CNACT=0,0` | 7 ms | 5,000 ms | 0 ms |
| `AT+CPOWD=1` to `NORMAL POWER DOWN` | 13 ms (wake #5; wake #6 did not power off in the capture) | 5,000 ms (`POWER_DOWN_TIMEOUT_MS`), then 1,500 ms (`POWER_DOWN_SETTLE_MS`) | 0 ms |

What the table shows:

- **An upload costs about 14 s from the fix.** The attach took 10.5 s
  (`AT+CFUN=1` to `+CSQ`), of which 8.0 s was registration. The HTTPS
  session took 3.7 s, of which 2.8 s was `AT+SHCONN`. The backend received
  the fix 14.2 s after the modem took it.
- **The driver's budgets held.** `AT+SHCONN` used 4.6% of its 60 s,
  `AT+SHREQ` 1.2%, and registration 4.5% of its 180 s. The tightest
  command was `AT+CGNSXTRA`, at half of the 5,000 ms command deadline.
- **The GNSS timeout nearly ran out.** The first report with a fix was poll
  87 of 90, but its HPA (53.5 m) was over the driver's 50 m limit. Polls 88
  (89.3 s after `AT+CGNSPWR=1`) and 89 made the two consecutive fixes the
  driver requires, and only one of its five settle polls was left to
  improve on them (24.7 m). A 75 s warm timeout, 75 polls, would have ended
  this cold start without a fix.
- **`+CME ERROR: 13` after `AT+CFUN=1` is normal.** The SIM was still
  starting again; the retry one second later found it ready.
- **`SimModem` has not been updated.** Every AT step of a wake that uploads
  has now been timed at least once, but its defaults still answer in zero
  virtual time.

## Two findings

Both driver changes below are on the branch that adds this file, covered by
host tests and a clean Xtensa release build. Both ran on this board the next
day: see the
[follow-up capture](#follow-up-capture-2026-12-23-post-atshconn-rssi-and-warm-live-cycles-on-silicon).

### Finding 1: the fix was stored with its signal strength

The walk of `2026-12-21` stored `signal_rssi = NULL` on all 9 fixes. The
fix for that (read `AT+CSQ` once the PDP context is up, stamp the batch,
then encode it) works on the real modem. This is its first confirmation:

- `AT+CSQ`, 1 ms after `+APP PDP: 0,ACTIVE`, answered `+CSQ: 23,99`:
  -113 + 2 x 23 = -67 dBm;
- the request body carries `"signal_rssi":-67`;
- the backend answered `201` with the stored row, and that row carries
  `"signal_rssi":-67` too.

**What is left: a fast attach.** This attach took 8.0 s to register. On
faster warm attaches of about 1.7 s, seen earlier the same day,
`AT+CSQ` was reported to answer `99,99` (not known) both right after the
PDP context came up and 250 ms later. Those runs are not in this capture.

**Change:** if the attach has no signal strength, the uplink now asks once
more after `AT+SHCONN`, and only then encodes the body. By then the radio
has carried a DNS lookup, a TCP connection and a TLS handshake, 2.8 s of
traffic here. If the attach already knows the signal, as in this capture,
nothing changes: no extra command and no extra wait. A failed or unknown
answer never fails the upload.

**Seen on the modem on `2026-12-23`:** on two fast attaches out of two,
`AT+CSQ` answered `99,99` before `AT+SHCONN` and `22,99` (-69 dBm) after it.

### Finding 2: `+CGNSXTRA: -2` never cleared, so every start was a cold start

`+CGNSXTRA: -2` is the state `1951B17SIM7080` was left in by loading an XTRA
file during earlier bench runs
([research/hardware-research.md](../research/hardware-research.md#bench-hardware-and-antenna-observations-lilygo-t-sim7080g-s3)).
The driver recovered from it with `AT+CGNSCOLD`, on the assumption that a
cold start would clear it. It does not:

| When | `AT+CGNSXTRA` | Then |
| --- | --- | --- |
| Wake #5, `5,927 ms` | `-2` | `AT+CGNSCOLD`: `OK`; later `AT+CPOWD=1`, `DC3` off, 30 s deep sleep |
| Wake #6, cycle 1, `4,310 ms` | `-2` | `AT+CGNSCOLD`: `OK`; a fix, an upload, modem kept powered |
| Wake #6, cycle 2, `117,929 ms` | `-2` | `AT+CGNSCOLD`: `OK` |

So the state survives an accepted `AT+CGNSCOLD` (cycle 1 to cycle 2), and
an `AT+CGNSCOLD` followed by a power cycle (wake #5 to wake #6).

`start_gnss` checked for it on every start. On this modem that turned every
start into a cold start, including the one that the warm Live loop exists
to avoid:

- Cycle 1 ended with a fix: 6 satellites in view, HDOP 2.5, HPA 24.7 m. The
  modem then stayed powered, and cycle 2 began 5 s after the park.
- Cycle 2 spent 2,487 ms on `AT+CGNSXTRA`, and at `120,426 ms` sent
  `AT+CGNSCOLD` (1,109 ms), which discards the ephemeris, the position and
  the time that a hot start needs.
- From the second poll on, the engine reported its default position,
  `-38.419999,-63.580000`, with an HPA of 1,007 km and no satellites. Its
  clock was wrong as well: 106 s ahead, until it was corrected at
  `156,020 ms`.
- The first satellites came back 35.5 s after `AT+CGNSCOLD` had finished.
  43.6 s after it, at the end of the capture, there were 5 satellites, an
  HPA of 192.2 m, and still no fix.

**Change:** the driver now prepares the engine once per modem power-on
(`gnss_prepared` in `sim7080g::Modem`). The first `start_gnss` after a
power-on reads `AT+CGNSMOD?` and `AT+CGNSXTRA`, and cold-starts a stalled
engine. While `DC3` stays on, later starts send only `AT+CFUN=0` and
`AT+CGNSPWR=1`. On this modem that saves about 3.6 s of commands per warm
cycle, and nothing discards the engine's data any more. Powering the modem
off, or rebooting it to recover it, makes the next start prepare again.

**Measured once, on `2026-12-23`:** after an upload and the 5 s park, a warm
cycle had its first qualifying fix 25.4 s after `AT+CGNSPWR=1`. The engine
had kept its clock, but needed 4.1 s to see satellites again.

## Captured serial log

Everything outside the `text` blocks is commentary. Inside them, every line
is as captured, apart from the edits listed under
[Privacy redactions](#privacy-redactions).

### Wake #5: cold start, no fix, `AT+CPOWD=1`

From the first `AT` to the deep sleep. It is here because wake #6 finds
`+CGNSXTRA: -2` again after this `AT+CGNSCOLD` and this power-off.

```text
INFO - AT> [814 ms] AT
INFO - AT> [1564 ms] AT
INFO - AT> [3214 ms] AT
INFO - AT> [3964 ms] AT
INFO - AT> [4714 ms] AT
INFO - AT> [5465 ms] AT
INFO - AT< [5468 ms] AT
INFO - AT< [5469 ms] OK
INFO - AT> [5470 ms] ATE0
INFO - AT< [5472 ms] ATE0
INFO - AT< [5473 ms] OK
INFO - AT> [5474 ms] AT+CMEE=1
INFO - AT< [5478 ms] OK
INFO - AT> [5480 ms] AT+CNETLIGHT=0
INFO - AT< [5486 ms] OK
INFO - AT> [5488 ms] AT+CFUN=0
INFO - AT< [5571 ms] +CFUN: 0
INFO - AT< [5672 ms] +CPIN: READY
INFO - AT< [5795 ms] +CPIN: NOT READY
INFO - AT< [5901 ms] OK
INFO - AT> [5903 ms] AT+CGNSMOD?
INFO - AT< [5925 ms] +CGNSMOD: 1,1,0,0,0
INFO - AT< [5925 ms] OK
INFO - AT> [5927 ms] AT+CGNSXTRA
INFO - AT< [8424 ms] +CGNSXTRA: -2
INFO - AT< [8424 ms] OK
INFO - AT> [8428 ms] AT+CGNSPWR=1
INFO - AT< [8433 ms] OK
INFO - AT> [8435 ms] AT+CGNSCOLD
INFO - AT< [9539 ms] OK
INFO - AT> [9540 ms] AT+CGNSINF
INFO - AT< [9550 ms] +CGNSINF: 1,,,0.000000,0.000000,-18.000,,,1,,0.1,0.1,0.1,,,,9999000.0,6000.0
INFO - AT< [9551 ms] OK
[... 15 identical polls omitted, [10553 ms] to [24726 ms] ...]
INFO - AT> [25727 ms] AT+CGNSINF
INFO - AT< [25737 ms] +CGNSINF: 1,,,0.000000,0.000000,-18.000,,,1,,0.1,0.1,0.1,,,,9999000.0,6000.0
INFO - AT< [25737 ms] OK
INFO - AT> [26739 ms] AT+CGNSINF
INFO - AT< [26750 ms] +CGNSINF: 1,,20261222211519.402,0.000000,0.000000,-18.000,,,1,,0.1,0.1,0.1,,,,9999000.0,6000.0
INFO - AT< [26751 ms] OK
[... 71 polls omitted, [27752 ms] to [98700 ms]: identical but for the UTC time, which advances ...]
INFO - AT> [99701 ms] AT+CGNSINF
INFO - AT< [99712 ms] +CGNSINF: 1,,20261222211632.402,0.000000,0.000000,-18.000,,,1,,0.1,0.1,0.1,,,,9999000.0,6000.0
INFO - AT< [99713 ms] OK
INFO - AT> [99715 ms] AT+CGNSPWR=0
INFO - AT< [99819 ms] OK
INFO - wake #5: tier=Normal mode=Live battery=unknown gnss=Failed { timeout_s: 90 } queue=NoFix flush=QueueEmpty requests=0 accepted=0 duplicates=0 dropped=0 next_sleep=30s
INFO -   modem: power_ons=1 gnss=1 attaches=0 http=0 last_status=None shread=0 hard_resets=0 rssi=None
WARN -   modem: last error: no acceptable GNSS fix (last sample: no fix)
INFO - AT> [99847 ms] AT+CPOWD=1
INFO - AT< [99860 ms] NORMAL POWER DOWN
INFO - PMU IRQ wake sources: PKEY_SHORT | VBUS_REMOVE | VBUS_INSERT
INFO - PMU IRQs before sleep: none pending
INFO - wake pin user button (GPIO0): armed (low level)
INFO - wake pin PMU IRQ (GPIO6): armed (low level)
INFO - wake pin modem RI (GPIO3): armed (low level)
INFO - deep sleep for 30 s (boot #5, clock 639 s at wake)
INFO - stack high-water observed: 51760 B
```

### Wake #6, Live cycle 1: GNSS fix

From the provisioning line to `AT+CGNSPWR=0`. The first fix is at
`95,048 ms`; the one uploaded is the last, at `98,090 ms`.

```text
INFO - provisioning: device <redacted-device-id>, backend https://pet-tracker.lambdaclass.com (TLS 1.2, CA ca.pem), APN internet.gprs.unifon.com.ar, token <redacted, 68 chars> [from flash]
INFO - provisioned deep-sleep wake: self-tests and dry run skipped
INFO - AXP2101 detected (chip id 0x4a)
INFO - AXP2101 bring-up: ok (battery ADC on, level shifter on, modem and GNSS antenna off and preset, microSD off)
INFO - battery voltage ADC: no battery
INFO - PMU IRQs at boot: none pending
INFO - config store: v7 Live for device <redacted-device-id>
INFO - config store: CA certificate ca.pem (1939 B in 6 chunk(s), sha256 22b557a2) (in the modem)
INFO - telemetry queue: 0 fix(es) pending
INFO - collar wake: config v7 Live for device <redacted-device-id>
INFO - CA certificate sync: ca.pem (1939 B in 6 chunk(s), sha256 22b557a2): already synced
INFO - AT> [584 ms] AT
INFO - AT> [1334 ms] AT
INFO - AT> [2984 ms] AT
INFO - AT> [3734 ms] AT
INFO - AT< [3737 ms] AT
INFO - AT< [3737 ms] OK
INFO - AT> [3738 ms] ATE0
INFO - AT< [3741 ms] ATE0
INFO - AT< [3742 ms] OK
INFO - AT> [3743 ms] AT+CMEE=1
INFO - AT< [3745 ms] OK
INFO - AT> [3747 ms] AT+CNETLIGHT=0
INFO - AT< [3755 ms] OK
INFO - AT> [3757 ms] AT+CFUN=0
INFO - AT< [3955 ms] +CFUN: 0
INFO - AT< [4056 ms] +CPIN: READY
INFO - AT< [4177 ms] +CPIN: NOT READY
INFO - AT< [4282 ms] OK
INFO - AT> [4284 ms] AT+CGNSMOD?
INFO - AT< [4308 ms] +CGNSMOD: 1,1,0,0,0
INFO - AT< [4308 ms] OK
INFO - AT> [4310 ms] AT+CGNSXTRA
INFO - AT< [6790 ms] +CGNSXTRA: -2
INFO - AT< [6791 ms] OK
INFO - AT> [6794 ms] AT+CGNSPWR=1
INFO - AT< [6801 ms] OK
INFO - AT> [6802 ms] AT+CGNSCOLD
INFO - AT< [7908 ms] OK
INFO - AT> [7909 ms] AT+CGNSINF
INFO - AT< [7919 ms] +CGNSINF: 1,,,0.000000,0.000000,-18.000,,,1,,0.1,0.1,0.1,,,,9999000.0,6000.0
INFO - AT< [7920 ms] OK
[... 27 identical polls omitted, [8922 ms] to [35236 ms] ...]
INFO - AT> [36237 ms] AT+CGNSINF
INFO - AT< [36247 ms] +CGNSINF: 1,,,0.000000,0.000000,-18.000,,,1,,0.1,0.1,0.1,,,,9999000.0,6000.0
INFO - AT< [36247 ms] OK
INFO - AT> [37249 ms] AT+CGNSINF
INFO - AT< [37260 ms] +CGNSINF: 1,,20261222211741.142,0.000000,0.000000,-18.000,,,1,,0.1,0.1,0.1,,,,9999000.0,6000.0
INFO - AT< [37261 ms] OK
[... 25 polls omitted, [38262 ms] to [62594 ms]: identical but for the UTC time, which advances ...]
INFO - AT> [63595 ms] AT+CGNSINF
INFO - AT< [63606 ms] +CGNSINF: 1,,20261222211807.143,0.000000,0.000000,-18.000,,,1,,0.1,0.1,0.1,,,,9999000.0,6000.0
INFO - AT< [63607 ms] OK
INFO - AT> [64609 ms] AT+CGNSINF
INFO - AT< [64621 ms] +CGNSINF: 1,,20261222211808.124,<redacted-lat>,<redacted-lon>,-22.441,,,1,,500.0,500.0,500.0,,3,,4793.8,10000.0
INFO - AT< [64622 ms] OK
INFO - AT> [65623 ms] AT+CGNSINF
INFO - AT< [65635 ms] +CGNSINF: 1,,20261222211809.136,<redacted-lat>,<redacted-lon>,-22.442,,,1,,500.0,500.0,500.0,,3,,4802.4,10000.0
INFO - AT< [65636 ms] OK
INFO - AT> [66638 ms] AT+CGNSINF
INFO - AT< [66650 ms] +CGNSINF: 1,,20261222211811.000,<redacted-lat>,<redacted-lon>,-221.930,,,1,,171.1,389.4,349.8,,4,,10109.7,10000.0
INFO - AT< [66651 ms] OK
[... 14 polls omitted, [67653 ms] to [80854 ms]: still fix=0, 4 satellites in view, HDOP 165.9 to 170.7, HPA between 9159.7 and 10076.4 m ...]
INFO - AT> [81855 ms] AT+CGNSINF
INFO - AT< [81868 ms] +CGNSINF: 1,,20261222211826.000,<redacted-lat>,<redacted-lon>,-1712.004,,,1,,165.6,372.6,333.8,,4,,8873.9,10000.0
INFO - AT< [81868 ms] OK
INFO - AT> [82870 ms] AT+CGNSINF
INFO - AT< [82882 ms] +CGNSINF: 1,,20261222211827.000,<redacted-lat>,<redacted-lon>,-47.464,0.00,,1,,8.7,13.3,10.1,,5,,532.7,543.0
INFO - AT< [82882 ms] OK
INFO - AT> [83884 ms] AT+CGNSINF
INFO - AT< [83896 ms] +CGNSINF: 1,,20261222211828.000,<redacted-lat>,<redacted-lon>,-34.119,0.00,,1,,8.7,13.4,10.2,,5,,397.2,405.2
INFO - AT< [83896 ms] OK
INFO - AT> [84898 ms] AT+CGNSINF
INFO - AT< [84909 ms] +CGNSINF: 1,,20261222211829.000,<redacted-lat>,<redacted-lon>,-20.635,0.00,,1,,8.7,13.4,10.2,,5,,319.7,326.0
INFO - AT< [84910 ms] OK
INFO - AT> [85912 ms] AT+CGNSINF
INFO - AT< [85924 ms] +CGNSINF: 1,,20261222211830.000,<redacted-lat>,<redacted-lon>,-13.687,0.00,,1,,8.7,13.4,10.2,,5,,274.1,279.3
INFO - AT< [85924 ms] OK
INFO - AT> [86926 ms] AT+CGNSINF
INFO - AT< [86938 ms] +CGNSINF: 1,,20261222211831.000,<redacted-lat>,<redacted-lon>,-1.402,0.00,,1,,8.7,13.4,10.2,,5,,243.5,247.7
INFO - AT< [86938 ms] OK
INFO - AT> [87940 ms] AT+CGNSINF
INFO - AT< [87952 ms] +CGNSINF: 1,,20261222211832.000,<redacted-lat>,<redacted-lon>,0.002,0.00,,1,,8.8,13.4,10.2,,5,,209.5,213.2
INFO - AT< [87952 ms] OK
INFO - AT> [88954 ms] AT+CGNSINF
INFO - AT< [88965 ms] +CGNSINF: 1,,20261222211833.000,<redacted-lat>,<redacted-lon>,1.657,0.00,,1,,8.8,13.5,10.2,,5,,190.5,193.9
INFO - AT< [88966 ms] OK
INFO - AT> [89967 ms] AT+CGNSINF
INFO - AT< [89979 ms] +CGNSINF: 1,,20261222211834.000,<redacted-lat>,<redacted-lon>,9.460,0.00,,1,,8.8,13.5,10.2,,5,,172.3,175.3
INFO - AT< [89980 ms] OK
INFO - AT> [90982 ms] AT+CGNSINF
INFO - AT< [90993 ms] +CGNSINF: 1,,20261222211835.000,<redacted-lat>,<redacted-lon>,10.709,0.00,,1,,8.8,13.5,10.3,,5,,155.5,158.1
INFO - AT< [90994 ms] OK
INFO - AT> [91995 ms] AT+CGNSINF
INFO - AT< [92007 ms] +CGNSINF: 1,,20261222211836.000,<redacted-lat>,<redacted-lon>,2.515,0.00,,1,,4.8,4.9,1.0,,5,,141.0,143.5
INFO - AT< [92007 ms] OK
INFO - AT> [93009 ms] AT+CGNSINF
INFO - AT< [93020 ms] +CGNSINF: 1,,20261222211837.000,<redacted-lat>,<redacted-lon>,-0.359,0.00,,1,,4.8,4.9,1.0,,5,,135.6,138.1
INFO - AT< [93021 ms] OK
INFO - AT> [94022 ms] AT+CGNSINF
INFO - AT< [94034 ms] +CGNSINF: 1,,20261222211838.000,<redacted-lat>,<redacted-lon>,31.217,0.00,,1,,2.5,2.7,1.0,,6,,81.6,84.3
INFO - AT< [94034 ms] OK
INFO - AT> [95036 ms] AT+CGNSINF
INFO - AT< [95048 ms] +CGNSINF: 1,1,20261222211839.000,<redacted-lat>,<redacted-lon>,46.524,0.00,-5.4,0,,2.5,2.7,1.0,,6,,53.5,56.5
INFO - AT< [95049 ms] OK
INFO - AT> [96050 ms] AT+CGNSINF
INFO - AT< [96062 ms] +CGNSINF: 1,1,20261222211840.000,<redacted-lat>,<redacted-lon>,43.221,0.00,-5.4,0,,2.5,2.7,1.0,,6,,39.0,42.2
INFO - AT< [96062 ms] OK
INFO - AT> [97064 ms] AT+CGNSINF
INFO - AT< [97076 ms] +CGNSINF: 1,1,20261222211841.000,<redacted-lat>,<redacted-lon>,40.837,0.00,-5.4,0,,2.5,2.7,1.0,,6,,30.1,33.5
INFO - AT< [97076 ms] OK
INFO - AT> [98078 ms] AT+CGNSINF
INFO - AT< [98090 ms] +CGNSINF: 1,1,20261222211842.000,<redacted-lat>,<redacted-lon>,28.407,0.00,-5.4,0,,2.5,2.7,1.0,,6,,24.7,28.0
INFO - AT< [98091 ms] OK
INFO - AT> [98093 ms] AT+CGNSPWR=0
INFO - AT< [98197 ms] OK
```

### Wake #6, Live cycle 1: attach, TLS 1.2, `201 Created`, park

This continues the previous block without a gap. The two
`+CME ERROR: 3` answers are expected: the driver sends `AT+SHDISC` before
it opens a session and again when it parks, and no session is open then.

```text
INFO - AT> [98208 ms] AT+CFUN=1
INFO - AT< [99205 ms] OK
INFO - AT> [99207 ms] AT+CPIN?
INFO - AT< [99213 ms] +CME ERROR: 13
INFO - AT> [100215 ms] AT+CPIN?
INFO - AT< [100215 ms] +CPIN: READY
INFO - AT< [100216 ms] SMS Ready
INFO - AT< [100218 ms] +CPIN: READY
INFO - AT< [100219 ms] OK
INFO - AT> [100220 ms] AT+CNMP=38
INFO - AT< [100222 ms] OK
INFO - AT> [100223 ms] AT+CMNB=3
INFO - AT< [100226 ms] OK
INFO - AT> [100227 ms] AT+CEREG?
INFO - AT< [100230 ms] +CEREG: 0,2
INFO - AT< [100231 ms] OK
INFO - AT> [102232 ms] AT+CEREG?
INFO - AT< [102236 ms] +CEREG: 0,2
INFO - AT< [102236 ms] OK
INFO - AT> [104237 ms] AT+CEREG?
INFO - AT< [104241 ms] +CEREG: 0,2
INFO - AT< [104241 ms] OK
INFO - AT> [106242 ms] AT+CEREG?
INFO - AT< [106246 ms] +CEREG: 0,2
INFO - AT< [106246 ms] OK
INFO - AT> [108248 ms] AT+CEREG?
INFO - AT< [108248 ms] DST: 0
INFO - AT< [108249 ms] *PSUTTZ: 26/12/22,21:18:51","-12",0
INFO - AT< [108251 ms] +CEREG: 0,1
INFO - AT< [108251 ms] OK
INFO - AT> [108253 ms] AT+CNACT?
INFO - AT< [108267 ms] +CNACT: 0,0,"0.0.0.0"
INFO - AT< [108267 ms] +CNACT: 1,0,"0.0.0.0"
INFO - AT< [108268 ms] +CNACT: 2,0,"0.0.0.0"
INFO - AT< [108268 ms] +CNACT: 3,0,"0.0.0.0"
INFO - AT< [108269 ms] OK
INFO - AT> [108273 ms] AT+CNCFG=0,1,"internet.gprs.unifon.com.ar"
INFO - AT< [108278 ms] OK
INFO - AT> [108280 ms] AT+CNACT=0,1
INFO - AT< [108292 ms] OK
INFO - AT< [108712 ms] +APP PDP: 0,ACTIVE
INFO - AT> [108713 ms] AT+CSQ
INFO - AT< [108717 ms] +CSQ: 23,99
INFO - AT< [108717 ms] OK
INFO - AT> [108721 ms] AT+SHDISC
INFO - AT< [108728 ms] +CME ERROR: 3
INFO - AT> [108734 ms] AT+SHCONF="URL","https://pet-tracker.lambdaclass.com"
INFO - AT< [108736 ms] OK
INFO - AT> [108739 ms] AT+SHCONF="BODYLEN",1024
INFO - AT< [108741 ms] OK
INFO - AT> [108744 ms] AT+SHCONF="HEADERLEN",350
INFO - AT< [108746 ms] OK
INFO - AT> [108749 ms] AT+CSSLCFG="sslversion",1,3
INFO - AT< [108755 ms] OK
INFO - AT> [108760 ms] AT+CSSLCFG="sni",1,"pet-tracker.lambdaclass.com"
INFO - AT< [108766 ms] OK
INFO - AT> [108768 ms] AT+SHSSL=1,"ca.pem"
INFO - AT< [108774 ms] OK
INFO - AT> [108776 ms] AT+SHCONN
INFO - AT< [111555 ms] OK
INFO - AT> [111557 ms] AT+SHCHEAD
INFO - AT< [111563 ms] OK
INFO - AT> [111568 ms] AT+SHAHEAD="Content-Type","application/json"
INFO - AT< [111570 ms] OK
INFO - AT> [111580 ms] AT+SHAHEAD="Authorization",<redacted>
INFO - AT< [111582 ms] OK
INFO - AT> [111585 ms] AT+SHBOD=218,10000
INFO - AT< [111587 ms] >
INFO - AT> [111608 ms] {"device_id":"<redacted-device-id>","points":[{"recorded_at":"2026-12-22T21:18:42Z","latitude":<redacted-lat>,"longitude":<redacted-lon>,"altitude_m":28.41,"accuracy_m":24.7,"speed_mps":0.0,"signal_rssi":-67}]}
INFO - AT< [111617 ms] OK
INFO - AT> [111622 ms] AT+SHREQ="/api/v1/telemetry/batch",3
INFO - AT< [111637 ms] OK
INFO - AT< [112340 ms] +SHREQ: "POST",201,657
INFO - AT> [112343 ms] AT+SHREAD=0,512
INFO - AT< [112349 ms] OK
INFO - AT< [112361 ms] +SHREAD: 512
INFO - AT< [112383 ms] {"accepted":1,"duplicates":0,"telemetry":[{"device_id":"<redacted-device-id>","recorded_at":"2026-12-22T21:18:42Z","received_at":"2026-12-22T21:18:56.248336Z","latitude":<redacted-lat>,"longitude":<redacted-lon>,"altitude_m":28.41,"accuracy_m":24.7,
INFO - AT< [112397 ms] "speed_mps":0.0,"battery_pct":null,"signal_rssi":-67}],"geofence_status":[],"alerts_triggered":[],"config":{"device_id":"<redacted-device-id>","config_version":7,"tracking_mode":"live","normal_interval_s":300,"live_interval_s":30,"eco_inter
INFO - AT> [112399 ms] AT+SHREAD=512,145
INFO - AT< [112404 ms] OK
INFO - AT< [112416 ms] +SHREAD: 145
INFO - AT< [112420 ms] val_s":900,"stationary_max_interval_s":1800,"stationary_radius_m":25,"gnss_timeout_warm_s":75,"gnss_timeout_cold_s":90,"max_batches_per_wake":8}}
INFO - AT> [112424 ms] AT+SHDISC
INFO - AT< [112431 ms] OK
INFO - wake #6: tier=Normal mode=Live battery=unknown gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained requests=1 accepted=1 duplicates=0 dropped=0 next_sleep=30s
INFO -   modem: power_ons=1 gnss=1 attaches=1 http=1 last_status=Some(201) shread=2 hard_resets=0 rssi=Some(-67)
INFO - AT> [112456 ms] AT+SHDISC
INFO - AT< [112464 ms] +CME ERROR: 3
INFO - AT> [112466 ms] AT+CNACT=0,0
INFO - AT< [112473 ms] OK
INFO - live warm-stay: cycle #1 finished in 111s; parking modem Idle for 5s (DC3 on, BLDO2 off)
```

### Wake #6, warm Live cycle 2: `-2` again, `AT+CGNSCOLD`, position lost

This continues the previous block without a gap, up to the end of the
capture.

```text
INFO - AT> [117479 ms] AT+CFUN=0
INFO - AT< [117480 ms] +APP PDP: 0,DEACTIVE
INFO - AT< [117797 ms] +CPIN: NOT READY
INFO - AT< [117902 ms] OK
INFO - AT> [117904 ms] AT+CGNSMOD?
INFO - AT< [117927 ms] +CGNSMOD: 1,1,0,0,0
INFO - AT< [117927 ms] OK
INFO - AT> [117929 ms] AT+CGNSXTRA
INFO - AT< [120416 ms] +CGNSXTRA: -2
INFO - AT< [120416 ms] OK
INFO - AT> [120419 ms] AT+CGNSPWR=1
INFO - AT< [120425 ms] OK
INFO - AT> [120426 ms] AT+CGNSCOLD
INFO - AT< [121535 ms] OK
INFO - AT> [121537 ms] AT+CGNSINF
INFO - AT< [121548 ms] +CGNSINF: 0,,,,,,,,,,,,,,,,,
INFO - AT< [121549 ms] OK
INFO - AT> [122550 ms] AT+CGNSINF
INFO - AT< [122562 ms] +CGNSINF: 1,,20261222212052.418,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1007019.4,6000.0
INFO - AT< [122562 ms] OK
[... 31 polls omitted, [123564 ms] to [153993 ms]: identical but for the UTC time and the HPA (1007041.1 to 1007707.4 m) ...]
INFO - AT> [154995 ms] AT+CGNSINF
INFO - AT< [155006 ms] +CGNSINF: 1,,20261222212125.418,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1007729.0,6000.0
INFO - AT< [155007 ms] OK
INFO - AT> [156008 ms] AT+CGNSINF
INFO - AT< [156020 ms] +CGNSINF: 1,,20261222211940.143,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1005465.7,6000.0
INFO - AT< [156021 ms] OK
INFO - AT> [157022 ms] AT+CGNSINF
INFO - AT< [157034 ms] +CGNSINF: 1,,20261222211941.137,<redacted-lat>,<redacted-lon>,-22.442,,,1,,500.0,500.0,500.0,,3,,3404.6,10000.0
INFO - AT< [157035 ms] OK
[... 6 polls omitted, [158036 ms] to [163121 ms]: still fix=0, 3 satellites in view, HDOP 500.0, HPA between 3411.4 and 10003.7 m ...]
INFO - AT> [164122 ms] AT+CGNSINF
INFO - AT< [164135 ms] +CGNSINF: 1,,20261222211948.000,<redacted-lat>,<redacted-lon>,1890.270,,,1,,500.0,500.0,500.0,,3,,10000.7,10000.0
INFO - AT< [164135 ms] OK
INFO - AT> [165137 ms] AT+CGNSINF
INFO - AT< [165148 ms] +CGNSINF: 1,,20261222211949.000,<redacted-lat>,<redacted-lon>,129.417,,,1,,2.8,7.3,6.7,,5,,192.2,528.2
INFO - AT< [165149 ms] OK
```

## Follow-up capture (2026-12-23): post-`AT+SHCONN` RSSI and warm Live cycles on silicon

Both driver changes from [Two findings](#two-findings) ran on the real
modem for the first time on `2026-12-23`. Both worked:

- **`AT+CSQ` after `AT+SHCONN`.** Two attaches out of two answered `99,99`
  before the HTTPS session, and `22,99` (-69 dBm) once it was open. Both
  uploads carried that value.
- **Warm Live cycles.** The first warm cycle sent no `AT+CGNSCOLD` and had
  its first qualifying fix 25.4 s after `AT+CGNSPWR=1`. The two cold starts
  in this file that got one needed 69.0 s and 89.3 s.

It also showed a new problem: the next warm cycle got the previous fix
again, and the driver accepted it (see
[Stale fix on a quick GNSS restart](#stale-fix-on-a-quick-gnss-restart)).

| Item | Value |
| --- | --- |
| Date | `2026-12-23` UTC; flashing began at `19:41:52Z`, the last GNSS report reads `19:46:34Z` |
| Board, SIM, network, backend | As in [Setup and provenance](#setup-and-provenance), outdoors, on `config v7` (`Live`) |
| Power | USB plus a Samsung 18650 cell: 4117 mV at the first boot, 92 to 93 %, charging |
| Firmware | `bench-at-trace` build of `feat/at-trace-hotstart-rssi` (uncommitted work on top of `64e733e`, so with the Phase 0 to 3 refactors and both driver changes): `751,520` of `3,145,728` B, `23.89%` of `app0`. `lilygo-t-sim7080g-s3.elf` SHA-256 `f6f2f5b86988ead84d664088cd3fb7bdaa4f1d40035a3786d222f34b118fc157` |
| Edits | The [privacy redactions](#privacy-redactions) above. The blocks below are excerpts: a line `[... ...]` says what was left out |

The capture holds two boots:

- **Wake #1:** a cold start with no fix in 90 polls, the upload of 3 fixes
  left in the queue, a modem power-off and a 30 s deep sleep.
- **Wake #2:** three Live cycles with the modem kept powered. The firmware
  counts every cycle as a wake, so its own lines call cycles 2 and 3
  `wake #3` and `wake #4`.

### `AT+CSQ` before and after `AT+SHCONN`

| Step | Wake #1 | Wake #2, cycle 1 |
| --- | --- | --- |
| `AT+CEREG?` until registered | 2.0 s | 2.0 s |
| `+APP PDP: 0,ACTIVE` | `103,906 ms` | `86,014 ms` |
| `AT+CSQ` in the attach | `103,907 ms`: `99,99` | `86,015 ms`: `99,99` |
| Asked again 250 ms after that answer | `104,162 ms`: `99,99` | `86,271 ms`: `99,99` |
| `AT+SHCONN` | 2,556 ms | 2,958 ms |
| `AT+CSQ` with the session open | `106,808 ms`: **`22,99`** (-69 dBm), 4 ms to `OK` | `89,319 ms`: **`22,99`** (-69 dBm), 4 ms to `OK` |
| Batch | 3 fixes, 524 B, all with `"signal_rssi":-69` | 1 fix, 236 B, `"battery_pct":92,"signal_rssi":-69` |
| Answer | `+SHREQ: "POST",201,924`: `accepted` 2, `duplicates` 1 | `+SHREQ: "POST",201,657`: `accepted` 1, `duplicates` 0 |

The 3 fixes of wake #1 were taken the day before (`21:20:11Z` to
`21:22:56Z`), after the first capture ended. Their -69 dBm is the signal at
the upload, not where they were taken. The backend already had one of them
and did not store it twice.

From wake #2:

```text
INFO - AT< [86014 ms] +APP PDP: 0,ACTIVE
INFO - AT> [86015 ms] AT+CSQ
INFO - AT< [86019 ms] +CSQ: 99,99
INFO - AT< [86020 ms] OK
INFO - AT> [86271 ms] AT+CSQ
INFO - AT< [86274 ms] +CSQ: 99,99
INFO - AT< [86275 ms] OK
[... AT+SHDISC and the 6 session set-up commands omitted, [86278 ms] to [86332 ms] ...]
INFO - AT> [86333 ms] AT+SHCONN
INFO - AT< [89291 ms] OK
[... AT+SHCHEAD and the 2 AT+SHAHEAD commands omitted, [89292 ms] to [89318 ms] ...]
INFO - AT> [89319 ms] AT+CSQ
INFO - AT< [89322 ms] +CSQ: 22,99
INFO - AT< [89323 ms] OK
INFO - AT> [89326 ms] AT+SHBOD=236,10000
INFO - AT< [89328 ms] >
INFO - AT> [89351 ms] {"device_id":"<redacted-device-id>","points":[{"recorded_at":"2026-12-23T19:45:36Z","latitude":<redacted-lat>,"longitude":<redacted-lon>,"altitude_m":-17.78,"accuracy_m":13.8,"speed_mps":0.0,"battery_pct":92,"signal_rssi":-69}]}
INFO - AT< [89361 ms] OK
INFO - AT> [89366 ms] AT+SHREQ="/api/v1/telemetry/batch",3
INFO - AT< [89381 ms] OK
INFO - AT< [90390 ms] +SHREQ: "POST",201,657
INFO - AT> [90392 ms] AT+SHREAD=0,512
INFO - AT< [90398 ms] OK
INFO - AT< [90409 ms] +SHREAD: 512
INFO - AT< [90431 ms] {"accepted":1,"duplicates":0,"telemetry":[{"device_id":"<redacted-device-id>","recorded_at":"2026-12-23T19:45:36Z","received_at":"2026-12-23T19:45:45.352354Z","latitude":<redacted-lat>,"longitude":<redacted-lon>,"altitude_m":-17.78,"accuracy_m":13.
WARN - AT< [90445 ms] UART receive error: The RX FIFO overflowed
INFO - AT< [90501 ms] 8,"speed_mps":0.0,"battery_pct":92,"signal_rssi":-69}],"geofence_status":[],"alerts_triggered":[],"confi
INFO - AT> [90502 ms] AT+SHDISC
INFO - AT< [90508 ms] OK
INFO - wake #2: tier=Normal mode=Live battery=92% charging gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=TransportError requests=1 accepted=0 duplicates=0 dropped=0 next_sleep=30s
INFO -   modem: power_ons=1 gnss=1 attaches=1 http=0 last_status=None shread=0 hard_resets=0 rssi=Some(-69)
WARN -   modem: last error: modem UART transport failure
```

**The overflow most likely comes from the tracer.** The UART receives into a
128 B FIFO, which holds 11 ms at 115200 baud, and `bench-at-trace` blocks
while it writes a line to USB. The error came 14 ms after the stamp of a
256 B line of the answer. Lines of the same length got through in wake #1
and on `2026-12-22`, so the margin is thin. This is one more reason never to
ship `bench-at-trace`.

What it did to the upload is the safe case of at-least-once delivery. The
backend had already stored the fix with `201`, but the driver could not
read the whole answer, so it reported `TransportError`, kept the fix in the
queue and backed off. A fix sent twice is counted under `duplicates`, as in
wake #1. The second send of this one is not in the capture: the backoff
also held back the uploads of cycles 2 and 3.

### Warm Live cycles without `AT+CGNSCOLD`

"Qualifying" means that the report passes `GnssCriteria::DEFAULT`: HDOP up
to 3.5, HPA up to 50 m, at least 4 satellites. Times count from
`AT+CGNSPWR=1`.

| Wake #2 | Cycle 1, cold | Cycle 2, warm | Cycle 3, warm |
| --- | --- | --- | --- |
| Before it | Modem power-on | An upload, then the 5 s park | The 5 s park; no upload (backoff) |
| GNSS off for | n/a | 14.6 s | 5.1 s |
| `AT+CGNSMOD?`, `AT+CGNSXTRA`, `AT+CGNSCOLD` | All sent (3.6 s) | None | None |
| First satellites in view | 36.5 s | 4.1 s | Stale report |
| First report with `fix=1` | 56.8 s, HPA 64.3 m | 25.4 s, HPA 48.9 m | Stale report |
| First qualifying fix | **69.0 s** (`75,313 ms`), HPA 28.7 m | **25.4 s** (`121,379 ms`), HPA 48.9 m | Stale report |
| Best HPA | 13.8 m, 6 satellites in view | 31.2 m, 6 satellites in view | 47.1 m, stale |
| Whole cycle | 90 s, with an upload | 32 s, no upload | 6 s, no upload |

- **The set-up ran once.** Cycle 1 read `+CGNSXTRA: -2` and cold-started
  the engine. Cycles 2 and 3 sent only `AT+CFUN=0` and `AT+CGNSPWR=1`.
- **The engine kept its clock, but this was not a start of a few seconds.**
  The first timed report of cycle 2 (`19:45:52.000`) agrees with the clock
  of cycle 1 to within a second. On `2026-12-22` it was 106 s off. For its
  first three timed reports the engine still gave its default position and
  no satellites.
- **It is one sample.** Four cold starts in the two captures ran to their
  end: two got no fix in 90 polls, and two had a first qualifying fix after
  69.0 s and 89.3 s.
- **Cadence.** Cycle 3 began 37 s after cycle 2, without an upload. The
  attach and upload of cycle 1 took 9 s, so a cycle like this one with an
  upload would take about 46 s. That is an estimate, not a measurement.

Cycle 2:

```text
INFO - live warm-stay: cycle #1 finished in 90s; parking modem Idle for 5s (DC3 on, BLDO2 off)
INFO - AT> [95555 ms] AT+CFUN=0
INFO - AT< [95556 ms] +APP PDP: 0,DEACTIVE
INFO - AT< [95899 ms] +CPIN: NOT READY
INFO - AT< [96004 ms] OK
INFO - AT> [96007 ms] AT+CGNSPWR=1
INFO - AT< [96017 ms] OK
INFO - AT> [96019 ms] AT+CGNSINF
INFO - AT< [96024 ms] +CGNSINF: 0,,,,,,,,,,,,,,,,,
INFO - AT< [96025 ms] OK
INFO - AT> [97027 ms] AT+CGNSINF
INFO - AT< [97038 ms] +CGNSINF: 1,,20261223194552.000,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004671.5,6000.0
INFO - AT< [97039 ms] OK
[... 2 polls omitted, [98041 ms] to [99067 ms]: identical but for the UTC time and the HPA ...]
INFO - AT> [100068 ms] AT+CGNSINF
INFO - AT< [100080 ms] +CGNSINF: 1,,20261223194555.673,<redacted-lat>,<redacted-lon>,-22.442,,,1,,500.0,500.0,500.0,,3,,3768.5,9988.5
INFO - AT< [100081 ms] OK
[... 19 polls omitted, [101083 ms] to [119352 ms]: still fix=0, 3 to 6 satellites in view, HPA down to 66.5 m ...]
INFO - AT> [120354 ms] AT+CGNSINF
INFO - AT< [120365 ms] +CGNSINF: 1,,20261223194616.000,<redacted-lat>,<redacted-lon>,-5.940,0.00,,1,,2.4,2.6,1.0,,6,,57.0,132.9
INFO - AT< [120366 ms] OK
INFO - AT> [121367 ms] AT+CGNSINF
INFO - AT< [121379 ms] +CGNSINF: 1,1,20261223194617.000,<redacted-lat>,<redacted-lon>,-13.165,0.00,-5.4,0,,2.4,2.6,1.0,,6,,48.9,111.3
INFO - AT< [121380 ms] OK
INFO - AT> [122382 ms] AT+CGNSINF
INFO - AT< [122394 ms] +CGNSINF: 1,1,20261223194618.000,<redacted-lat>,<redacted-lon>,0.374,0.00,-5.4,0,,2.4,2.6,1.0,,6,,47.9,104.6
INFO - AT< [122395 ms] OK
[... 4 polls omitted, [123397 ms] to [126451 ms]: fix=1, 6 satellites in view, HPA 42.8, 43.0, 41.3 and 36.4 m ...]
INFO - AT> [127453 ms] AT+CGNSINF
INFO - AT< [127464 ms] +CGNSINF: 1,1,20261223194623.000,<redacted-lat>,<redacted-lon>,20.781,0.00,-5.4,0,,2.4,2.6,1.0,,6,,31.2,61.7
INFO - AT< [127465 ms] OK
INFO - AT> [127467 ms] AT+CGNSPWR=0
INFO - AT< [127571 ms] OK
INFO - wake #3: tier=Normal mode=Live battery=93% charging gnss=Fixed { timeout_s: 75 } queue=Stored(Stored) flush=BackoffActive { remaining_s: 94 } requests=0 accepted=0 duplicates=0 dropped=0 next_sleep=30s
[... 2 summary lines omitted ...]
INFO - live warm-stay: cycle #2 finished in 32s; parking modem Idle for 5s (DC3 on, BLDO2 off)
```

### Stale fix on a quick GNSS restart

Cycle 3 took 6 s, and its 24 s park would have kept the 30 s cadence (the
capture ends there). But its fix was not new:

- Polls 1 and 2 (`132,635 ms` and `133,651 ms`) repeated the last report of
  cycle 2: the same position, altitude, DOPs and VPA, with `fix=1` and a
  running clock. Only the HPA moved, and it grew: 31.2 m, then 47.1 m and
  49.8 m.
- From poll 3 on, the engine was searching: fix mode (field 8) went from
  `0` to `1`, the course was empty, and the HPA was 54.7 to 106.8 m. The fix
  status (field 1) still read `1` on every poll.
- Polls 1 and 2 pass every gate and complete the two-fix streak. The five
  settle polls are all over 50 m. By the rules of `acquire_fix`, the fix it
  returned and queued is therefore poll 1: the old position with a new
  time.

The later reports of the cycle were within about 1 m of the repeated
position, so no harm was done here. On a moving collar the fix would be
wrong by the distance covered since the previous one.

This is something to guard against in `acquire_fix`; nothing does yet.
Checking the fix mode would not be enough, because polls 1 and 2 report `0`,
as a real fix does. Why cycle 2 did not show it is not established: it
followed a cellular session, and its GNSS had been off for longer.

```text
INFO - AT< [127464 ms] +CGNSINF: 1,1,20261223194623.000,<redacted-lat>,<redacted-lon>,20.781,0.00,-5.4,0,,2.4,2.6,1.0,,6,,31.2,61.7
[... end of cycle 2 and 5 s park omitted ...]
INFO - AT> [132605 ms] AT+CFUN=0
INFO - AT< [132610 ms] OK
INFO - AT> [132613 ms] AT+CGNSPWR=1
INFO - AT< [132618 ms] OK
INFO - AT> [132620 ms] AT+CGNSINF
INFO - AT< [132635 ms] +CGNSINF: 1,1,20261223194628.365,<redacted-lat>,<redacted-lon>,20.781,0.00,-5.4,0,,2.4,2.6,1.0,,6,,47.1,61.7
INFO - AT< [132636 ms] OK
INFO - AT> [133639 ms] AT+CGNSINF
INFO - AT< [133651 ms] +CGNSINF: 1,1,20261223194629.986,<redacted-lat>,<redacted-lon>,20.781,0.00,-5.4,0,,2.4,2.6,1.0,,6,,49.8,61.7
INFO - AT< [133652 ms] OK
INFO - AT> [134654 ms] AT+CGNSINF
INFO - AT< [134666 ms] +CGNSINF: 1,1,20261223194630.000,<redacted-lat>,<redacted-lon>,20.781,0.00,,1,,2.4,2.6,1.0,,6,,54.7,61.7
INFO - AT< [134666 ms] OK
[... 4 polls omitted, [135668 ms] to [138721 ms]: fix status 1, fix mode 1, HPA 106.8, 89.9, 81.3 and 76.8 m ...]
INFO - AT> [138723 ms] AT+CGNSPWR=0
INFO - AT< [138827 ms] OK
INFO - wake #4: tier=Normal mode=Live battery=93% charging gnss=Fixed { timeout_s: 75 } queue=Stored(Stored) flush=BackoffActive { remaining_s: 83 } requests=0 accepted=0 duplicates=0 dropped=0 next_sleep=30s
[... 2 summary lines omitted ...]
INFO - live warm-stay: cycle #3 finished in 6s; parking modem Idle for 24s (DC3 on, BLDO2 off)
```

## What this run did not verify

This list covers both captures.

- **A production walk on battery.** The Live cadence over many cycles with
  uploads, and the battery it costs, need an untethered walk with a build
  without `bench-at-trace`. The only warm cycle with a new fix took 32 s
  without an upload.
- **The stale fix on a quick GNSS restart.** It was seen once. How often it
  happens, and whether a cellular session or a longer pause prevents it, is
  not known. The driver has no guard against it.
- **The second send after a lost answer.** The fix of wake #2, cycle 1 was
  stored but stayed queued, and the capture ends before the retry.
- **A cold start inside the 75 s warm timeout.** A deep-sleep wake still
  cold-starts this modem. Of the four cold starts here that ran to their
  end, only the one with a qualifying fix after 69.0 s would have made it.
  Four samples do not say how often 75 s, or 90 s, runs out.
- **The `SimModem` defaults.** They have not been changed to match these
  timings and those of
  [hardware-modem-diagnostic.md](hardware-modem-diagnostic.md).
- **TTFF as a figure.** Two cold starts with a fix, two that timed out, and
  one warm start, at one place. ROADMAP H1 asks for distributions.
- **Power.** The board ran on USB both times, first without a cell and then
  with one charging, and no power profiler was attached.
- **Everything else the earlier logs left open:** 20 physical power cuts
  during flash writes; a brown-out reset; the 1,000-wake deep-sleep soak; an
  OTA update and a rollback; and the 72 h soak.
