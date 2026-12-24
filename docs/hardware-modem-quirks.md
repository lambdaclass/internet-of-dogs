# SIM7080G quirks: what the real modem does, and what the driver does about it

The `sim7080g` driver (`firmware/crates/sim7080g`) has several steps that
only make sense next to the bench runs that led to them. This file gives the
evidence for each one, in one place. The rustdoc of the crate keeps the
contract (what a function sends, what it guarantees, how it fails) and links
here for the why.

Everything below was seen on one modem: a `SIMCOM_SIM7080` with firmware
`1951B17SIM7080`, on a LILYGO T-SIM7080G-S3, with a Movistar Argentina SIM
on LTE Cat-M1. "The manual" is the SIM7080 Series AT Command Manual V1.02.

| Quirk | What the driver does | Code |
| --- | --- | --- |
| [`+CGNSINF` has 18 fields, not 21](#cgnsinf-18-fields-not-21) | Picks the layout by field count | `parse_cgnsinf` |
| [LTE starves GNSS](#lte-starves-gnss-until-atcfun0) | `AT+CFUN=0` before GNSS, `AT+CFUN=1` before the attach | `start_gnss`, `attach_cellular` |
| [GPS + GLONASS is the most it tracks](#gps--glonass-is-the-most-it-tracks) | Asks for nothing richer | `configure_constellations` |
| [XTRA breaks the GNSS engine](#xtra-breaks-the-gnss-engine) | Never downloads, loads or enables it | `query_xtra_stalled` |
| [`+CGNSXTRA: -2` never clears](#cgnsxtra--2-never-clears) | One cold start per modem power-on, not per GNSS start | `start_gnss` |
| [The first fix is a poor one](#the-first-fix-is-a-poor-one) | Two consecutive fixes, then a settle window | `acquire_fix`, `GnssCriteria::DEFAULT` |
| [A quick GNSS restart can repeat the last fix](#a-quick-gnss-restart-can-repeat-the-last-fix) | **Nothing yet** | `acquire_fix` |
| [`AT+CSQ` is unknown after a fast attach](#atcsq-is-unknown-after-a-fast-attach) | Asks late, and again after `AT+SHCONN` | `attach_cellular`, `ModemSession` |

The captures behind it:

- [hardware-modem-diagnostic.md](hardware-modem-diagnostic.md): Run 1
  (indoors) and Run 2 (outdoors, first fix), `2026-12-18`.
- [research/hardware-research.md §5](../research/hardware-research.md#bench-hardware-and-antenna-observations-lilygo-t-sim7080g-s3):
  Runs 3 to 5 (XTRA and cold-start trials), `2026-12-18`. Their serial logs
  were not kept.
- [hardware-field-walk.md](hardware-field-walk.md): 9 fixes on battery,
  `2026-12-21`, without a serial log.
- [hardware-modem-upload-log.md](hardware-modem-upload-log.md): two traced
  production wakes, `2026-12-22` and `2026-12-23`.

## `+CGNSINF`: 18 fields, not 21

The manual contradicts itself: the response syntax of section 8.2.2 has 18
fields, and its parameter table (Table 8-1) lists the 21 of the SIM808 and
SIM7000. The modem sends 18. The rustdoc of `sim7080g::gnss` has both field
tables; [the finding](hardware-modem-diagnostic.md#the-cgnsinf-finding-18-fields-not-21)
tells what reading the wrong one broke.

Values that contradict the manual or common sense, from
[Run 2](hardware-modem-diagnostic.md#what-run-2-verified-on-physical-silicon):

- **Satellites used** (field 15) is always empty, so the satellite gate
  counts satellites in view instead.
- **Fix mode** (field 8) reads `1` while searching and `0` with a fix.
- **Course over ground** can be negative (`-5.4`; the manual says
  `[0,360.00]`).
- **Before a fix**, the engine reports a default position
  (`-38.419999,-63.580000`), HDOP `0.1`, and an HPA of about 1,004 km
  (`1004447.8`) that grows with every poll. The manual's range is
  `[0,9999.9]` m. The fix flag is `0`, which is what rejects these samples.
  The parser accepts up to 9 integer digits, so that they parse at all.
- **HDOP hides a poor fix.** Over the first three fixes HPA fell from 35.8 m
  to 22.3 m to 15.9 m while HDOP stayed at 1.9. `HDOP x 5 m` would have
  claimed 9.5 m for all three, so HPA wins whenever it is reported.

## LTE starves GNSS until `AT+CFUN=0`

LTE and GNSS share one RF front end, and the modem boots with cellular RF on
(`+CFUN: 1`), scanning for LTE at once.

- **With cellular RF left on:** ten GNSS windows of 90 s in a row, outdoors,
  gave no usable fix (nine `no fix`, one `HDOP too high`). This was seen
  before the driver sent `AT+CFUN=0` (commit `d174370`, `2026-12-18`); its
  serial log is not in this repository.
- **With `AT+CFUN=0` first:** in the same place, `bench-modem-test` had a fix
  28 s after `AT+CGNSPWR=1`.

`AT+CFUN=0` took 413 to 529 ms with cellular RF on (5 ms with it already
off), against the 10 s the manual allows. It powers the SIM down too: the
modem prints `+CPIN: NOT READY` before its `OK`, and after `AT+CFUN=1` the
SIM needs a moment. In the
[traced attach](hardware-modem-upload-log.md#measured-at-and-httptls-timings),
`AT+CPIN?` answered `+CME ERROR: 13` first and `READY` one second later.

## GPS + GLONASS is the most it tracks

Section 8.2.6 of the manual allows one of GLONASS, BeiDou, Galileo and QZSS
besides GPS. The modem confirms it:

| Command | Answer |
| --- | --- |
| `AT+CGNSMOD=?` | `+CGNSMOD: 1,(0-1),(0-1),(0-1),(0-1)` |
| `AT+CGNSMOD?` | `+CGNSMOD: 1,1,0,0,0` |
| `AT+CGNSMOD=1,1,1,1,1` | `+CME ERROR: operation not allowed` |
| `AT+CGNSMOD=1,1,1,1,0` | `+CME ERROR: operation not allowed` |

Trying a richer set would cost a refused write on every power-on. The
setting is kept in NVRAM, and the manual says a change takes effect after a
reboot. So the driver reads it first and writes only if the modem tracks
fewer constellations.

## XTRA breaks the GNSS engine

XTRA is Qualcomm's predicted-orbit assistance data. On this firmware it
cannot be enabled, and loading the file leaves the engine worse off:

- `AT+CGNSXTRA=1` was refused every time (`+CME ERROR: operation not
  allowed`), with the engine off and with it on.
- Two runs downloaded a file (`+HTTPTOFS: 200,34335`) and loaded it with
  `AT+CGNSCPY` (a bare `OK` in Run 3, `+CGNSCPY: 0` in Run 4). After both,
  `AT+CGNSXTRA` answered a lone `+CGNSXTRA: -2`, even with the modem clock
  set by network time (`AT+CLTS=1`).
- Outdoors, the engine then saw 0 satellites in 120 s, although it decoded
  UTC time (Run 4).
- The next run skipped XTRA and sent `AT+CGNSCOLD` right after
  `AT+CGNSPWR=1`. It had a first fix in 24.0 s (Run 5).

A lone `-2` is neither of the manual's answers (a validity line, or `ERROR`
for no file). It is not the same as a validity line whose age is `-2`
(`+CGNSXTRA: -2,168,...`), which only means that the clock is not set.

## `+CGNSXTRA: -2` never clears

Run 5 suggested that a cold start clears the state, so the driver first
checked for `-2` on every GNSS start and answered it with `AT+CGNSCOLD`. The
[trace of `2026-12-22`](hardware-modem-upload-log.md#finding-2-cgnsxtra--2-never-cleared-so-every-start-was-a-cold-start)
showed that it does not. The modem still answered `-2` after an accepted
`AT+CGNSCOLD`, and after an `AT+CPOWD=1` power cycle on top of one.

On such a modem every start was therefore a cold start, warm Live cycles
included. One of them began 5 s after a cycle that ended with 6 satellites
in view and an HPA of 24.7 m. It spent 2,487 ms on `AT+CGNSXTRA` and
1,109 ms on `AT+CGNSCOLD`, then saw no satellites for 36 s and had no fix
when the capture ended.

The set-up now runs once per modem power-on. Later starts, with `DC3` still
on, send nothing that discards the ephemeris, the almanac or the time. A
power cycle loses those anyway, so the next start may prepare again. If the
one cold start does not help, later starts do not retry it. The wake cycle
covers that case, because only a cycle with a fix keeps the modem powered
(`tracker_core::live_warm_decision`).

[Measured once](hardware-modem-upload-log.md#warm-live-cycles-without-atcgnscold),
on `2026-12-23`: a warm cycle had its first qualifying fix after 25.4 s,
against 69.0 s and 89.3 s for cold starts. A hot start of a few seconds has
not been seen.

## The first fix is a poor one

HPA drops quickly after the first fix, so the driver asks for two
consecutive fixes and then polls up to 5 more times, unless one is already
12 m or better. It returns the most accurate.

| Run | In view | HDOP | HPA of successive fixes, 2 s apart (m) | `GnssCriteria::DEFAULT` returns |
| --- | --- | --- | --- | --- |
| Run 2, patio | 6 | 1.9 | 35.8, 22.3, 15.9 | 15.9 m (streak ends at 22.3 m) |
| Run 5, terrace | 4 | 2.8 | 46.0, 41.2, 37.4, 34.7, 32.5, 30.9 | 30.9 m (streak ends at 41.2 m) |

The ceilings (HDOP 3.5, 50 m) are set by Run 5, whose 4 satellites are what
the board's small ceramic patch may give. The earlier ones (HDOP 2.5, 25 m)
would have rejected all six of its fixes, and `acquire_fix` would have timed
out. The ceilings only decide what counts as a fix. Antenna gain and
placement, not the gates, are the main lever for accuracy. Host tests in
`firmware/crates/sim7080g/src/gnss/tests.rs` replay both sequences.

## A quick GNSS restart can repeat the last fix

[Seen once](hardware-modem-upload-log.md#stale-fix-on-a-quick-gnss-restart),
on `2026-12-23`, in a warm cycle that restarted GNSS after 5 s without an
upload in between. The first two reports repeated the previous position with
a new time and passed every gate, so `acquire_fix` accepted a stale fix. The
fix mode does not tell them apart. The driver has no guard against it.

## `AT+CSQ` is unknown after a fast attach

A fix is taken while GNSS owns the RF front end, so it has no signal
strength of its own. The uplink stamps the one of the session that carries
it. Reading it at the right moment took three attempts:

1. **Right after registration.** An attach that registered in 1.7 s still
   answered `+CSQ: 99,99`, not known
   ([Run 2](hardware-modem-diagnostic.md#what-run-2-verified-on-physical-silicon)).
   The batch was also encoded before the attach. On the field walk,
   [all 9 fixes were stored with `signal_rssi = NULL`](hardware-field-walk.md#finding-3-every-fix-was-stored-with-signal_rssi--null).
2. **Once the PDP context is up**, and again 250 ms later if unknown. This
   worked after an 8.0 s registration
   ([`+CSQ: 23,99`, -67 dBm](hardware-modem-upload-log.md#finding-1-the-fix-was-stored-with-its-signal-strength)),
   but not after faster ones.
3. **After `AT+SHCONN` too**, only if still unknown. The DNS lookup and the
   TCP and TLS handshakes keep the radio busy for 2.6 to 3.0 s, at no extra
   wait. On
   [two fast attaches out of two](hardware-modem-upload-log.md#atcsq-before-and-after-atshconn),
   the answer went from `99,99` to `22,99` (-69 dBm).

`AT+CENG?` settles sooner. In a
[bench reading](../research/hybrid-positioning.md#experiment-a-atceng11-neighbor-cells-on-movistar-ar)
right after the PDP context came up, it was already right while `AT+CSQ`
still answered `99,99`. So the RSSI of the serving cell stands in when
`AT+CSQ` never answers. `AT+CPSI?` had the right identity then, but
placeholder measurements.
