# Benchmarks: measured results for H1, H3 and the positioning experiments

This file publishes the project's benchmark measurements: the H1 bench
validation and H3 field trials of [ROADMAP.md](../ROADMAP.md), and
Experiments A to C of
[research/hybrid-positioning.md](../research/hybrid-positioning.md#7-next-experiments-no-new-pcb).
It has two entries, a small pilot and a partial result. No H1 or H3 criterion is
met by a result in this file yet.

| Date | Benchmark | Size | Status |
| --- | --- | --- | --- |
| `2026-12-29` | [GNSS antenna pilot](#gnss-antenna-pilot-2026-12-29-experiment-c), active patch against stock patch (Experiment C) | 13 cold starts in 5 configurations, 1 site | **Pilot.** Decides nothing |
| `2026-12-29`, `2026-12-30` | [Passive Wi-Fi scan](#passive-wi-fi-scan-2026-12-29-and-2026-12-30-experiment-b) on the ESP32-S3, 5 settings (Experiment B) | 679 scans: 60 per setting at each of 2 indoor sites, plus short outdoor samples in a park (12 to 13 per setting) and on a street (3 to 4) | **Pilot (partial):** 2 of 4 sites at full size, home detection not tested. Decides nothing |

Results published before this file existed stay where they are:

- **Experiment A** (neighbor cells, the battery walk of `2026-12-28`, and the
  HERE lookups):
  [research/hybrid-positioning.md](../research/hybrid-positioning.md#experiment-a-atceng11-neighbor-cells-on-movistar-ar).
- **First GNSS fix and LTE attach timings:**
  [hardware-modem-diagnostic.md](hardware-modem-diagnostic.md).
- **Field walk on battery:** [hardware-field-walk.md](hardware-field-walk.md).
- **Traced uploads, HTTP and TLS timings:**
  [hardware-modem-upload-log.md](hardware-modem-upload-log.md).

## Rules for every entry

- **Provenance.** Each entry records the firmware commit, instrument, sample
  rate, SIM and operator, location class and date, as ROADMAP H1 asks.
- **Every run is published,** failures included. A run left out is named, with
  the reason.
- **The number of runs goes with every figure.** An entry with fewer runs than
  its protocol asks for is labelled a pilot, and gives no percentiles.
- **Decision rules come first.** They are fixed in the experiment's own
  document before the data exists, and a pilot does not trigger them.
- **Measured, inferred and not measured are kept apart.**
- **Measurements replace estimates only at full size,** through the bridge
  table of
  [research/power-budget.md](../research/power-budget.md#7-bench-measurement-bridge-for-m4-and-h1-docsbenchmarksmd).

### Privacy redactions

Nothing in this file locates a run. As in the
[field walk](hardware-field-walk.md#privacy-redactions), it leaves out every
latitude and longitude, street, neighborhood and district names, the serving
cell (cell id, TAC, eNB), IP addresses, the IMEI, device ids, bearer tokens
and owner accounts, and any BSSID or SSID. Times are UTC, and places are given
only as a class. Raw serial captures stay out of the repository, because their
`+CGNSINF` and `+CPSI` lines carry the position and the serving cell.

## GNSS antenna pilot, `2026-12-29` (Experiment C)

An external active patch and the stock patch, on the same board, at the same
outdoor spot, in 13 forced cold starts between `19:18Z` and `19:51Z`:

- **Active patch:** a fix in 9 of 9 runs, flat, vertical, and vertical against
  a person's torso.
- **Stock patch:** a fix in 3 of 3 runs lying flat, and none in its single
  vertical run.
- **At 0°,** the median time to first fix (TTFF) was 22.0 s with the active
  patch and 36.0 s with the stock one.

**This is a pilot, with `n = 3` per configuration and `n = 1` for the stock
patch at 90°.** It does not meet
[Experiment C](../research/hybrid-positioning.md#experiment-c-gnss-antenna-ab-test-at-0-90-and-180)'s
protocol, which asks for at least 30 cold starts in each of 9 cells (3 antennas
at 3 tilts), rotating through the antennas within each session.

### Provenance

| Item | Value |
| --- | --- |
| Date | `2026-12-29`, `19:18Z` to `19:51Z`: active patch `19:18Z` to `19:40Z`, stock patch `19:46Z` to `19:51Z` |
| Location class | Outdoor urban sidewalk on an open residential street. One spot for all 5 configurations |
| Board | LILYGO T-SIM7080G-S3: `ESP32-S3` (chip revision `v0.2`), `AXP2101` PMU, SIM7080G with modem firmware `1951B17SIM7080` |
| Firmware | `7d5767d` ([#108](https://github.com/lambdaclass/internet-of-dogs/pull/108)), feature `bench-modem-test`. The checkout was on an unmerged mobile branch whose `firmware/` tree is identical (compared at `7f2d923`) |
| Constellations | GPS + GLONASS (`AT+CGNSMOD=1,1,0,0,0`) |
| Start type | Forced cold start in all 13 runs. `AT+CGNSXTRA` answered `-2` each time ([quirk](hardware-modem-quirks.md#cgnsxtra--2-never-clears)), so the harness sent `AT+CGNSCOLD` |
| TTFF | From `AT+CGNSPWR=1` to the first `+CGNSINF` report with the fix flag set. It includes the 1,106 to 1,107 ms that `AT+CGNSCOLD` took |
| Sampling | `AT+CGNSINF` every 2 s, for up to 120 s. After the first fix, 5 more samples (about 10 s), then stop |
| Antenna supply | `BLDO2` at 3300 mV (`0x97 = 0x1c`) while GNSS ran, for both antennas |
| Instrument | USB serial log at 115200 baud (`espflash monitor` and `tee`). Powered over USB. No power profiler |
| SIM and network | Consumer Movistar Argentina SIM, PLMN `722-07`, LTE Cat-M1. Each run registered first, then turned cellular RF off (`AT+CFUN=0`) before GNSS |
| LTE band, as `AT+CPSI?` printed it | `EUTRAN-BAND1` in 12 runs, and `EUTRAN-BAND28` in run 2 of the active patch at 90° in free space. **Do not rely on the `BAND1` readings:** right after a fast registration, this modem has printed `BAND1` next to a band 28 channel number ([Run 2](hardware-modem-diagnostic.md#what-run-2-verified-on-physical-silicon)) |

**Antennas:**

- **Stock patch:** the 18x18 mm ceramic patch supplied with the board, on its
  GNSS U.FL connector. It is taken to be passive, which was not checked: the
  firmware
  [treats it as an active antenna](../research/hardware-research.md#bench-hardware-and-antenna-observations-lilygo-t-sim7080g-s3).
- **Active patch:** an external `1575.42 MHz`, 3-5 V active ceramic patch,
  through an SMA female to U.FL/IPEX pigtail. Its part number, gain, bandwidth,
  noise figure and current draw are unknown.

**Placements:**

- **0°:** horizontal, facing the sky.
- **90° free:** vertical, held away from the body.
- **90° body:** vertical, against the operator's torso.

### Summary by configuration

In the order they were run. "Satellites" is the highest number *in view* in
each run; this modem does not report how many it uses. HPA is the modem's own
estimate of horizontal accuracy, not an error against a reference point.

| Antenna | Placement | Window (UTC) | Fixes | TTFF, range | TTFF, median | Satellites | Best HPA per run |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Active | 0° | `19:18Z` to `19:20Z` | 3 of 3 (100 %) | 18.0 to 24.0 s | 22.0 s | 8 to 11 | 3.5 to 7.1 m |
| Active | 90° free | `19:27Z` to `19:29Z` | 3 of 3 (100 %) | 22.0 to 34.0 s | 32.0 s | 12 | 3.5 m |
| Active | 90° body | `19:38Z` to `19:40Z` | 3 of 3 (100 %) | 22.0 to 28.0 s | 22.0 s | 13 | 3.5 to 3.7 m |
| Stock | 0° | `19:46Z` to `19:48Z` | 3 of 3 (100 %) | 34.0 to 38.0 s | 36.0 s | 8 to 12 | 3.5 to 4.0 m |
| Stock | 90° | `19:48Z` to `19:51Z` | **0 of 1** (0 %) | No fix in 120 s | - | 0 | - |

### Every run

Arrows show how a value changed over the samples with a fix. "Duration" is the
whole diagnostic, from the PMU readback to the modem power-off.

| Antenna | Placement | Run | First fix (UTC) | TTFF (ms) | Satellites in view | HDOP | HPA (m) | Best HPA (m) | Duration (s) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Active | 0° | 1 | `19:18:11Z` | 24,034 | 6 -> 8 | 1.1 -> 1.0 | 12.7 -> 7.1 | 7.1 | 48 |
| Active | 0° | 2 | `19:19:22Z` | 22,035 | 8 -> 11 | 1.1 -> 0.8 | 3.9 -> 3.5 | 3.5 | 45 |
| Active | 0° | 3 | `19:20:13Z` | 18,034 | 11 | 0.8 | 3.5 -> 3.9 | 3.5 | 41 |
| Active | 90° free | 1 | `19:27:21Z` | 22,034 | 11 -> 12 | 0.8 | 8.7 -> 3.5 -> 3.8 | 3.5 | 45 |
| Active | 90° free | 2 | `19:28:41Z` | 34,033 | 12 | 0.9 -> 0.8 | 3.7 -> 4.1 -> 3.5 | 3.5 | 62 |
| Active | 90° free | 3 | `19:29:44Z` | 32,035 | 11 -> 12 | 0.9 -> 0.8 | 8.2 -> 3.5 -> 3.9 | 3.5 | 55 |
| Active | 90° body | 1 | `19:38:28Z` | 22,035 | 13 | 0.8 | 3.5 | 3.5 | 45 |
| Active | 90° body | 2 | `19:39:16Z` | 22,035 | 13 -> 12 | 0.8 | 4.1 -> 3.7 -> 5.9 | 3.7 | 45 |
| Active | 90° body | 3 | `19:40:14Z` | 28,034 | 13 | 0.8 | 4.9 -> 3.5 | 3.5 | 51 |
| Stock | 0° | 1 | `19:46:15Z` | 36,034 | 11 -> 12 -> 7 | 0.9 -> 0.8 -> 1.4 | 3.5 -> 7.7 | 3.5 | 60 |
| Stock | 0° | 2 | `19:47:14Z` | 34,037 | 6 -> 10 | 1.8 -> 1.0 | 10.5 -> 3.5 | 3.5 | 57 |
| Stock | 0° | 3 | `19:48:23Z` | 38,033 | 7 -> 8 | 1.3 -> 1.2 | 7.7 -> 4.0 | 4.0 | 63 |
| Stock | 90° | 1 | No fix (modem clock `19:48:57Z` before GNSS) | None in 120 s | 0 | - | - | - | 131 |

In the last run, all 60 `+CGNSINF` polls showed 0 satellites in view, and the
engine never got UTC time from the sky. The harness logged
`GNSS: no fix within 120 s (up to 0 satellite(s) in view)`.

### What the pilot shows

- **At 0°, the active patch was faster in this session.** The two ranges do not
  overlap (18.0 to 24.0 s against 34.0 to 38.0 s), and the medians are 14.0 s
  apart. The antenna may not be the whole reason: the two blocks were 28 minutes
  apart, and on `2026-12-18` the stock patch got two outdoor fixes in 24.0 s and
  28.0 s ([earlier runs](#earlier-runs-with-the-stock-patch)).
- **At 90°, the active patch always got a fix** (6 of 6). The stock patch's
  only run saw no satellites. That is the largest contrast in the data, and the
  one with the least behind it.
- **The torso did not make things worse, which says more about the test than
  about bodies.** The active patch was faster and saw more satellites against
  the torso than in free space. A body does not improve reception, so the sky
  or chance moved these figures at least as much as the placement did.
- **HPA does not separate the antennas.** The best HPA was 3.5 m in 9 of the 12
  runs with a fix, with both antennas. The best fix of the
  [field walk](hardware-field-walk.md#the-9-fixes) also read 3.5 m, so this may
  be the lowest value the modem reports (inferred).

### Limitations

- **Too few runs.** Three runs cannot give a fix rate or a TTFF distribution,
  and one run cannot tell a tilt effect from a bad start.
- **Blocks, not a rotation.** Each configuration ran once, as a block, over
  about half an hour. Satellite geometry drifts over that time, so it is
  mixed up with the antenna and the placement.
- **The stock patch's 90° failure has no control.** It was the last run, with
  no return to 0° afterwards. A disturbed connector would have looked the same.
- **No DC resistance check.** Neither antenna was measured with a multimeter
  before it was connected, although
  [Experiment C](../research/hybrid-positioning.md#42-hazard-the-gnss-connector-carries-33-v)
  asks for that first.
- **`BLDO2` stayed on for the stock patch,** as it does in the production
  firmware. The `AXP2101` readback showed no fault, and the 0° runs worked. That
  does not make it safe: a passive antenna gains nothing from the bias and
  should not be left on it for long without a DC block, and one that is a DC
  short would overload the rail.
- **Two antenna setups, not one variable.** The active patch also brings its
  own amplifier, cable and mounting. If it is as narrow as its `1575.42 MHz`
  label suggests, it may attenuate GLONASS too
  ([why](../research/max-m10s-active-antenna-plan.md#33-antenna-bandwidth-and-signal-selection)).
- **TTFF has a 2 s step,** the poll interval. It marks the first report with a
  fix, not the second consecutive one that the firmware asks for.
- **Not tested or measured:** 180° of tilt, the stock patch against a body, a
  water-filled neck phantom, current draw, position error against a reference
  point, other sites, any helical or flex antenna, and the MAX-M10S.

### What it means for H1, H2 and Experiment C

- **H1 (TTFF):** still open. H1 asks for the median and p90 of at least 30 fixes
  per condition, for cold, warm and assisted starts, in three environments. The
  35 s cold-start estimate in
  [research/power-budget.md](../research/power-budget.md#23-gnss-acquisition)
  stays. All 12 fixes came within the firmware's 90 s cold-start window.
- **H2 (antenna and receiver):** no choice follows from this. The active patch
  is a bench reference, not a collar part. The rev 1 advice stands: reserve
  space for both a patch and a flex antenna
  ([section 6.6](../research/hybrid-positioning.md#66-what-this-means-for-rev-1)).
- **Experiment C:** its decision rules were not applied. The external active
  patch is not one of its three antennas, so only the stock runs touch its
  matrix, with 3 and 1 starts in two of the 9 cells. The active runs match
  configuration 2 of the
  [MAX-M10S plan](../research/max-m10s-active-antenna-plan.md#day-3-side-by-side-with-the-lilygo).

To finish Experiment C:

1. Measure the DC resistance of every antenna, from center pin to shield,
   before connecting it again.
2. Repeat the stock patch at 90°, alternating with 0° and with the active patch.
   It is the cheapest way to confirm or discard the largest contrast here.
3. Run at least 30 cold starts per cell, rotating through the antennas, at 0°,
   90° and 180°, with the helical and flex antennas included.
4. Repeat the 90° and 180° cells against a water-filled neck phantom.
5. Compare with the MAX-M10S, following its own plan.

### Earlier runs with the stock patch

For context only. These runs had other sites and other days, and none recorded
the tilt of the antenna.

| Date | Run | Where | Result |
| --- | --- | --- | --- |
| `2026-12-18` | [Run 1](hardware-modem-diagnostic.md#run-1-indoors-before-the-bldo1-fix-2026-12-18t0347z) | Indoors | No fix in 120 s, 0 satellites in view |
| `2026-12-18` | [Run 2](hardware-modem-diagnostic.md#run-2-outdoors-merged-build-first-gnss-fix-2026-12-18t1408z) | Outdoors, patio | TTFF 28.0 s, 6 satellites in view, best HPA 15.9 m. No `AT+CGNSCOLD` was sent |
| `2026-12-18` | [Run 5](../research/hardware-research.md#bench-hardware-and-antenna-observations-lilygo-t-sim7080g-s3) | Outdoors, terrace | TTFF 24.0 s with `AT+CGNSCOLD`, 4 satellites in view, best HPA 30.9 m |
| `2026-12-21` | [Field walk](hardware-field-walk.md#the-9-fixes) | Outdoors, walking, on battery | 9 fixes, HPA 3.5 to 8.3 m. TTFF not logged |
| `2026-12-28` | [Battery walk](../research/hybrid-positioning.md#experiment-a-atceng11-neighbor-cells-on-movistar-ar) | Outdoors, walking, on battery | 60 fixes, median accuracy 11.6 m. TTFF not logged |

## Passive Wi-Fi scan, `2026-12-29` and `2026-12-30` (Experiment B)

The ESP32-S3's own radio, listening for access points with 5 settings at four
sites: 60 rounds at each of two indoor sites (600 scans), and two short outdoor
samples (79 scans), 63 scans in an urban park and 16 on an urban street.

- **No indoor scan failed,** and the driver accepted country `AR` and channels
  12 and 13.
- **Indoors, two or more usable access points** in at least 58 of 60 scans
  (96.7 %) with every setting, at both sites. From 200 ms per channel up, in all
  of them.
- **Outdoors, two or more in all 79 scans,** and never fewer than 8. These are
  short samples, below the protocol's 60 scans per setting.
- **Home detection was not tested.** The configured home BSSID was not the one
  of the 2.4 GHz radio, so the 0 of 60 at home says nothing about the scan.

**This is a partial result: 2 of the 4 sites of
[Experiment B](../research/hybrid-positioning.md#experiment-b-passive-wi-fi-scan-on-the-esp32-s3)
at full size, both indoors, short samples at the other 2, and no charge
measurement.** Neither of its decision rules can be applied yet.

### Provenance of the Wi-Fi scans

| Item | Value |
| --- | --- |
| Date | Site 1 on `2026-12-29`, sites 2, 3 and 4 on `2026-12-30`. The UTC windows are not given here |
| Location class | Site 1: indoors, at home. Site 2: indoors, another building (a café). Site 3: outdoors, a one-block urban park (about 7,400 m²), near its center, about 40 to 50 m from the surrounding buildings. Site 4: outdoors, an urban street |
| Board | LILYGO T-SIM7080G-S3, using the ESP32-S3's 2.4 GHz radio |
| Firmware | Feature `bench-wifi-scan`, the same at all 4 sites. On `main` since `2026-12-30`: PR [#123](https://github.com/lambdaclass/internet-of-dogs/pull/123), merged as `817e0ab`, whose `firmware/` tree is identical to the PR's last head, `c218c6b`. The commit of each run is not given here |
| Radio driver | `esp-radio` `1.0.0-beta.1`, with a 100 KiB (102,400 B) heap that exists only in the board crate and only with this feature |
| Regulatory domain | `AR`, channels 1 to 13 |
| Scan type | Passive. The radio starts and shuts down again for every scan. Hidden networks are not requested |
| Series | Sites 1 and 2: 60 rounds each. Site 3: 12 to 13 rounds (63 scans). Site 4: 3 to 4 rounds (16 scans). Each round runs the 5 settings in the same order, so they share the same minutes |
| Privacy filter | On the collar, before logging: drops locally administered addresses, SSIDs ending in `_nomap`, and SSIDs that are not valid UTF-8 |
| Instrument | The firmware's own counters and clock, over the USB serial log. No power profiler |
| SIM and network | Not used: the scans run before the modem is powered |

### Access points and scan time by setting

"Before" and "after" are the access points per scan before and after the
privacy filter, each counted once. "Two or more" counts the scans with at least
2 left after it. Scan time runs from the start of the first channel to the
result, without the radio start.

**Full runs, indoors.** 60 scans per row.

| Site | Setting | Before, median | After, min | After, median | After, max | Two or more | Scan time, median |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1, home | 1/6/11 at 100 ms | 16.0 | 0 | 4.0 | 9 | 58 of 60 (96.7 %) | 314 ms |
| 1, home | 1/6/11 at 200 ms | 25.0 | 2 | 7.0 | 14 | 60 of 60 (100 %) | 616 ms |
| 1, home | 1/6/11 at 300 ms | 31.0 | 5 | 9.0 | 14 | 60 of 60 (100 %) | 917 ms |
| 1, home | 1/6/11 at 360 ms | 33.0 | 4 | 9.0 | 15 | 60 of 60 (100 %) | 1,097 ms |
| 1, home | 1-13 at 300 ms | 35.0 | 4 | 11.5 | 17 | 60 of 60 (100 %) | 3,914 ms |
| 2, café | 1/6/11 at 100 ms | 23.5 | 4 | 12.5 | 20 | 60 of 60 (100 %) | 315 ms |
| 2, café | 1/6/11 at 200 ms | 35.0 | 6 | 17.0 | 24 | 60 of 60 (100 %) | 617 ms |
| 2, café | 1/6/11 at 300 ms | 38.5 | 10 | 20.0 | 27 | 60 of 60 (100 %) | 918 ms |
| 2, café | 1/6/11 at 360 ms | 42.0 | 12 | 21.0 | 26 | 60 of 60 (100 %) | 1,099 ms |
| 2, café | 1-13 at 300 ms | 49.5 | 13 | 25.0 | 34 | 60 of 60 (100 %) | 3,917 ms |

**Short samples, outdoors.** Below the protocol's minimum of 60 scans per
setting, so read them as a first look.

| Site | Setting | Scans | Before, median | After, min | After, median | After, max | Two or more | Scan time, median |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 3, park | 1/6/11 at 100 ms | 13 | 26.0 | 8 | 11.0 | 15 | 13 of 13 (100 %) | 316 ms |
| 3, park | 1/6/11 at 200 ms | 13 | 35.0 | 12 | 15.0 | 21 | 13 of 13 (100 %) | 618 ms |
| 3, park | 1/6/11 at 300 ms | 12 | 40.5 | 14 | 17.0 | 22 | 12 of 12 (100 %) | 919 ms |
| 3, park | 1/6/11 at 360 ms | 12 | 46.0 | 16 | 20.0 | 21 | 12 of 12 (100 %) | 1,100 ms |
| 3, park | 1-13 at 300 ms | 13 | 51.0 | 17 | 23.0 | 29 | 13 of 13 (100 %) | 3,917 ms |
| 4, street | 1/6/11 at 100 ms | 3 | 20.0 | 8 | 13.0 | 13 | 3 of 3 (100 %) | 314 ms |
| 4, street | 1/6/11 at 200 ms | 3 | 37.0 | 19 | 20.0 | 20 | 3 of 3 (100 %) | 618 ms |
| 4, street | 1/6/11 at 300 ms | 3 | 40.0 | 19 | 22.0 | 22 | 3 of 3 (100 %) | 918 ms |
| 4, street | 1/6/11 at 360 ms | 4 | 47.0 | 20 | 22.5 | 28 | 4 of 4 (100 %) | 1,100 ms |
| 4, street | 1-13 at 300 ms | 3 | 48.0 | 20 | 26.0 | 26 | 3 of 3 (100 %) | 3,917 ms |

### Driver, start-up, heap and image size

The first table is from the indoor runs, except the count on channels 12 and 13,
which covers all 4 sites. The outdoor samples' own failure count, start-up times
and heap use are not given here.

| Measurement | Value |
| --- | --- |
| Failed scans | 0 of 600 (300 per indoor site) |
| Access points heard on channels 12 and 13 | 0 in all 679 scans, before the filter |
| Radio start, cold (first of a boot, with the full RF calibration) | 41 ms |
| Radio start, warm | 11 ms |
| Boot to the first result (1/6/11 at 100 ms) | 1,130 to 1,132 ms, self-tests included |
| Heap in use, radio on | 46,940 B, the same in all 60 rounds |
| Heap in use, after the last radio shutdown | 8,976 B |
| Heap, peak | 53,252 B at site 1, 54,252 B at site 2, of 102,400 B |

| Image | Size | Against `self-test` |
| --- | --- | --- |
| `self-test` | 727,888 B | - |
| `bench-wifi-scan` | 1,098,560 B | +370,672 B |
| `bench-wifi-scan,bench-modem-test` | 1,160,400 B | +432,512 B |

### What the Wi-Fi scans show

- **The driver works on this board.** No failure in the 600 indoor radio starts,
  and the heap in use did not grow.
- **Outdoors, the short samples are in line with the indoor sites.** With every
  setting, the park's median after the filter falls between home and the café,
  and the street's is slightly above the café's. With 1/6/11 at 300 ms: 9.0 at
  home, 17.0 in the park, 20.0 in the café and 22.0 on the street.
- **Channels 12 and 13 are really scanned (inferred).** No access point was
  heard there, so the counts alone prove nothing. The driver accepted both
  channels, and the 1-13 sweep took 3.9 s, the dwell of 13 channels; 11 would
  take 3.3 s.
- **A longer dwell finds more, with less gain each time.** Going from 100 to
  200 to 300 ms raised the median after the filter from 4.0 to 7.0 to 9.0 at
  site 1, and from 12.5 to 17.0 to 20.0 at site 2. Going on to 360 ms added
  0 and 1.0. The short samples rise the same way up to 300 ms (11.0, 15.0 and
  17.0 in the park; 13.0, 20.0 and 22.0 on the street), and 360 ms added 3.0 and
  0.5.
- **The full sweep costs 4.3 times the scan time of 1/6/11** at the same dwell,
  for a median of 2.5 more usable access points at site 1 and 5.0 at site 2. In
  the short samples it added 6.0 in the park and 4.0 on the street.
- **The filter removes a lot.** Comparing medians, it kept about a quarter to a
  third of the access points at site 1, about half at site 2, a little over
  40 % in the park, and about half to two thirds on the street. The log does not
  say which rule dropped them.
- **Start-up is a small part of the time.** A cold start adds 41 ms to a scan of
  917 ms. Its charge was not measured.

### Limitations of the Wi-Fi scans

- **The home check has to be repeated.** `BENCH_HOME_BSSIDS` held an address
  that did not match the local 2.4 GHz radio (wrong band or interface). The run
  is published for its counts only.
- **One check is left out.** A separate single round with
  `bench-wifi-raw-bssid`, whose log names access points and is private, heard
  one at -73 dBm on channel 5, outside 1/6/11. It is one round, and does not
  say whose access point it is.
- **The outdoor samples are short.** 12 to 13 scans per setting in the park and
  3 to 4 on the street, against the 60 of the protocol. The counts differ by one
  between settings, so neither sample is a whole number of rounds. A result of
  3 of 3 does not rule out a true rate below 80 %.
- **One park, and a small one.** It is a single block with buildings about 40 to
  50 m away. A larger park, or one in a less built-up area, may have far fewer
  access points.
- **One series per site.** Even 60 rounds cover minutes, not days, so they are
  not independent samples of that place.
- **Usable is not resolvable.** The counts say what the collar hears, not
  whether a provider knows those access points.
- **Not measured:** current and charge, the enclosure, a body or neck phantom,
  and position error, because no scan was paired with a GNSS fix.

### What the Wi-Fi scans mean for H1 and Experiment B

- **Home rule** (home seen in at least 95 % of scans, at 100 mC or less): open.
  Neither half has a measurement.
- **Wi-Fi lookup rule** (two or more usable access points in at least 80 % of
  street and indoor scans): the two indoor sites are above it with every
  setting. The street points the same way, with 16 of 16 scans over the 5
  settings, but that is 3 to 4 scans per setting instead of 60, so the rule
  stays open. The park is not part of this rule; it matters for Phase 3.
- **H1:** no criterion is met. The scan charges in
  [section 3.2](../research/hybrid-positioning.md#32-scan-time-and-charge) stay
  estimates.

To finish Experiment B (all of it pending):

1. **Full street and park runs.** Run the 60 rounds at sites 3 and 4. The
   samples above have 12 to 13 and 3 to 4.
2. **Home detection.** Repeat site 1 with the verified 2.4 GHz address in
   `BENCH_HOME_BSSIDS`, to settle the 95 % half of the home rule.
3. **Enclosure and charge.** Repeat the winning setting in the enclosure, against
   a body or a water-filled neck phantom. Profile current and charge at the
   battery terminals, for the 100 mC half of the home rule.
4. **Phase 3, provider check.** On the street and in the park, collect paired
   samples of a GNSS fix, the filtered BSSIDs with their RSSI, and the serving
   cell. Look them up in HERE with `wlan` and with `wlan` plus `lteCatM`, to
   measure the real match rate and the error in metres in Argentina.
