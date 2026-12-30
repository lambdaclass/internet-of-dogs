# Hybrid Positioning Research

How the `internet-of-dogs` collar should find itself when a sky-facing GNSS antenna is not enough. This document covers a four-layer cascade (BLE proximity, Wi-Fi BSSID scanning, orientation-tolerant GNSS, and cellular positioning), what each layer costs on the dev kit and on rev 1, what it changes in the protocol, the backend and the privacy model, and three experiments that need no new PCB.

> **Status:** working research document. Of §3 to §6, only cell capture is implemented (2026-12-23): the firmware reads the serving cell and its neighbors with `AT+CENG?` (or `AT+CPSI?`) and sends them as `cell` on telemetry uploads ([protocol §3.3](../protocol/README.md#33-serving-cell-and-neighbors-cell)), and the backend stores them in the private table `cell_observations`. The Wi-Fi scan and the geolocation lookup are not: the firmware does not use the ESP32-S3 radio, the backend calls no geolocation service, and a wake without a fix still uploads no cell. Other repository statements were read at `3435cb8`; external sources were checked on 2026-12-22, and those of §2.3 on 2026-12-28 (see [Sources](#sources)).
>
> **Provenance tags:**
>
> - **`[Bench]`**: observed on the physical LILYGO T-SIM7080G-S3 and logged in this repository.
> - **`[Bench, no log]`**: observed on the same hardware in the project's battery tests, but with no log committed under [`docs/`](../docs/) yet. Commit the log before relying on the figure elsewhere.
> - **`[Code]`**: read from the current tree.
> - **`[Datasheet]`**: a component datasheet or AT command manual.
> - **`[Vendor claim]`**: a tracker maker's or API provider's own statement, not reproduced here.
> - **`[Literature]`**: a published measurement.
> - **`[Estimate]`**: an unmeasured engineering assumption, or arithmetic on top of one.
> - **`[Proposed]`**: a design element that does not exist yet.
>
> **Related documents:**
>
> - [hardware-research.md](hardware-research.md#bench-hardware-and-antenna-observations-lilygo-t-sim7080g-s3): the bench GNSS runs, the XTRA failure, and the antenna constraints this document starts from.
> - [power-budget.md](power-budget.md): the wake-cycle energy model. Every charge below uses its battery-terminal accounting (§1.2 there).
> - [location-privacy.md](location-privacy.md): the threat model that §6.5 extends to BSSIDs and cell identities.
> - [firmware-architecture.md](firmware-architecture.md#7-extensibility-and-open-firmware-questions): the port design that home detection would plug into.
> - [COMPARISONS.md](COMPARISONS.md): the commercial trackers discussed in §2.

## Executive summary

**Verdict.** GNSS alone cannot carry a collar. The dev kit proves that GNSS -> LTE-M -> HTTPS works end to end, but it returns nothing indoors, and its patch antenna has only been shown to work outdoors. The ESP32-S3 already on the board can scan Wi-Fi, so the cheapest next layer needs firmware, not hardware.

**Recommendations** `[Proposed]`:

1. **Scan Wi-Fi first on every wake.** A passive scan of channels 1/6/11 costs about 73–91 mC (0.020–0.025 mAh) `[Estimate]`. If it sees the home access point, skip GNSS and LTE. That is about 26x cheaper than a full dev-kit wake.
2. **Give up on GNSS early when no satellite is in view,** and upload the Wi-Fi and cell observations instead. With a 45 s cut-off, that wake costs about the same as today's failed 75 s GNSS window (5 % less in the model) and yields a coarse position instead of nothing (§6.2).
3. **Resolve observations on the backend, never on the collar.** Use HERE Network Positioning for the first trial, because it has explicit `lteCatM` and `nbIot` inputs. Google's Geolocation API is ruled out while the web app draws OpenStreetMap tiles (§5.3).
4. **Treat cellular positioning as "which neighborhood", not "which street".** Plan for 300–1,500 m.
5. **Do not commit rev 1 to an antenna type yet.** Experiment C decides. The helical parts checked here are too large and heavy for a collar, so they serve as a bench reference (§4.1).

**Three findings that change the plan:**

- **Wi-Fi needs a heap.** `esp-radio` requires a memory allocator and a preemptive scheduler, and the firmware's recorded decision is no heap at all (§3.5).
- **The GNSS connector carries 3.3 V.** A passive antenna that is a DC short would load that rail through only 10 Ω. Check every antenna with a multimeter before connecting it (§4.2).
- **Coarse positions would raise false escape alerts.** The geofence query ignores `accuracy_m` (§6.4).

## 1. Problem statement

### 1.1 What the hardware has shown

All rows are the same board: LILYGO T-SIM7080G-S3, modem `SIMCOM_SIM7080`, `Revision:1951B17SIM7080`, with the 18×18 mm ceramic patch antenna supplied with it.

| Test | Conditions | Result | Basis |
| --- | --- | --- | --- |
| Battery tests, outdoors | On battery, sky view, patch facing up | End-to-end GNSS -> LTE -> HTTPS works. Fixes with 10.5 m and 23.5 m accuracy; 14.7–19 s upload latency | `[Bench, no log]` |
| Battery test, window | Indoors, next to a window | **No fix**; timed out at 90 s | `[Bench, no log]` |
| [Run 1](../docs/hardware-modem-diagnostic.md#run-1-indoors-before-the-bldo1-fix-2026-12-18t0347z) | Indoors | **No fix** in 120 s, 0 satellites in view throughout | `[Bench]` |
| [Run 2](../docs/hardware-modem-diagnostic.md#run-2-outdoors-merged-build-first-gnss-fix-2026-12-18t1408z) | Outdoors, patio | First fix at 28.0 s, 6 satellites in view, accuracy 35.8 m improving to 15.9 m | `[Bench]` |
| [Run 5](hardware-research.md#bench-hardware-and-antenna-observations-lilygo-t-sim7080g-s3) | Outdoors, terrace | First fix at 24.0 s, 4 satellites in view, accuracy 46.0 m improving to 30.9 m | `[Bench]` |
| [Field walk](../docs/hardware-field-walk.md) | Outdoors, 34 min, on battery | 9 fixes at 3.5–8.3 m, each stored 7–9 s after it was taken. **No fix for about 20 min indoors** | `[Bench]` |

**The outdoor evidence is mixed.** The field walk shows that this receiver and antenna can reach single-digit accuracy outdoors. No log records how the antenna was oriented, and no run was made on an animal. The consistent failure is indoors: three tests, no fix.

### 1.2 Why a collar is harder than the bench

- **The patch has a preferred direction.** A ceramic patch is a right-hand circularly polarized (RHCP) antenna whose gain peaks at the zenith and falls to about unity at 10–15° elevation (ESA Navipedia) `[Literature]`. In our tests it needed a direct view of the sky, facing straight up.
- **A collar does not stay upright.** It rotates around the neck, tilts when the dog lowers its head, and can end up underneath, where the neck and fur shield it. At 90° of tilt, about half of the antenna's main hemisphere points at the ground or the dog. At 180°, nearly all of it does.
- **The body absorbs and detunes.** See the notes in [hardware-research.md §5](hardware-research.md#5-antennas-charging-and-enclosure-notes).

The conclusion that a sky-facing patch is too fragile as the *only* position source follows from the geometry and the indoor failures. The size of the tilt penalty **has not been measured**; Experiment C measures it, and its [first pilot](#experiment-c-gnss-antenna-ab-test-at-0-90-and-180) is too small to settle it.

### 1.3 Receiver limits on `1951B17SIM7080`

| Limit | Consequence | Basis |
| --- | --- | --- |
| L1 band only | No second frequency to correct ionospheric delay | `[Datasheet]` |
| GPS plus one more constellation at most | Fewer satellites when part of the sky is blocked | `[Bench]` |
| One RF front end shared with LTE | GNSS needs `AT+CFUN=0`, LTE needs `AT+CFUN=1`. Position and upload are strictly sequential | `[Bench]`, `[Code]` |
| XTRA (A-GNSS) unusable: `+CGNSXTRA: -2`, and `AT+CGNSXTRA=1` refused | No assistance data | `[Bench]` |
| Modem supply (`DC3`) cut on every deep sleep | Ephemeris is lost, so every such wake is a cold start: an estimated 33–48 s to an accepted fix on the field walk | `[Bench]`, inferred |

## 2. How commercial trackers solve positioning

### 2.1 The four-layer cascade

| Layer | Question it answers | Typical accuracy | Energy | Works indoors |
| --- | --- | --- | --- | --- |
| **1. BLE proximity** (home base, owner's phone) | "Is the pet with something we know?" | Radio range, about 10–50 m `[Estimate]` | Lowest: µA to low mA average on a BLE-class SoC (see the ESP32-S3 caveat in §3.2) | Yes |
| **2. Wi-Fi BSSID scan** (passive, no association) | "Which access points are around?" | 15–40 m planning range in cities `[Estimate]`; see §3.4 for published figures | Low | Yes, including under roofs |
| **3. GNSS**, with an orientation-tolerant antenna and working A-GNSS | "Where exactly?" | 3–25 m outdoors | High | Rarely |
| **4. Cellular positioning** (LBS) | "Which neighborhood?" | Hundreds of metres to kilometres (§5.2) | Low once the modem is attached | Yes, wherever there is coverage |

### 2.2 What each vendor documents

None of these four products relies on GNSS alone. **The full four-layer cascade is a composite, though: no vendor below publicly documents all four layers.**

| Tracker | BLE | Wi-Fi | GNSS | Cellular *positioning* |
| --- | --- | --- | --- | --- |
| **Tractive** `[Vendor claim]` | "Near You" status: location updates while the tracker is near the phone | Power Saving Zones on home Wi-Fi or a Base Station. Documented as *presence*, not positioning | Yes | Not documented |
| **Fi** `[Vendor claim]` | Fi Base and owner's phone | Home Wi-Fi presence | GPS, Galileo, GLONASS | Not documented |
| **Whistle** (service ended 2025-08-31) `[Vendor claim]` | Not found | Tracking paused within home Wi-Fi | "Assisted GPS" using cell towers and satellites | Only as GPS assistance |
| **Invoxia** `[Vendor claim]` | First choice: a nearby phone computes the position | **Wi-Fi Positioning System** | Yes, when neither BLE nor Wi-Fi is available or reliable | Not documented |

- **Invoxia publishes the priority order this document adopts:** Bluetooth, then Wi-Fi, then GPS.
- **Antennas and GNSS chips are mostly undisclosed.** An interview with Fi's engineers describes three custom antennas (BLE, GPS, cellular) made of copper traces on plastic carriers, modelled on phone antennas. That is one data point for a non-patch design. No public source was found that names a helical antenna or a u-blox M10 in any of these products, so treat both as common industry options rather than as facts about these trackers.
- **The battery claims depend on layers 1 and 2.** Fi claims up to 3 months at home and about 2 days in Lost Dog Mode ([COMPARISONS.md §3.1](COMPARISONS.md#31-multi-week-battery-comes-from-keeping-gnss-and-cellular-off)).

### 2.3 Can the collar join Apple Find My or Google Find Hub?

**Not as a position source for our app.** Either network could act as a separate backup that the owner checks in Apple's or Google's own app, but neither can feed our backend.

**Why the positions cannot reach us** `[Vendor claim]`. The Apple Find My Network Accessory program (FMNA) and the Google Find Hub network (formerly Find My Device Network, FMDN, an extension of Fast Pair) work alike. A passerby's phone detects the BLE beacon, encrypts its own location on the phone, and uploads it only to Apple or Google.

- **End-to-end encryption.** Only the owner, and people the owner shares the item with, can decrypt the position, in Apple's Find My or Google's Find Hub app. Apple and Google cannot read it.
- **No API for third parties.** We found no documented server or app API that returns these positions, so they cannot feed our map, safe zones, history or alerts. The one documented exception is a link that the owner creates and shares by hand; Apple's expires after seven days.
- **The conflict is already on record.** [location-privacy.md §6](location-privacy.md#6-out-of-scope-threats-and-future-defense-layers) notes that Find My-style encryption is incompatible with PostGIS geofencing on the server.

**What joining requires:**

| | Apple Find My | Google Find Hub |
| --- | --- | --- |
| **Agreements** | MFi Program enrollment, open to companies and organizations only `[Vendor claim]`; Find My supplementary agreement under NDA (†) | Device proposal, NDA, terms of service, and a registered Model ID `[Vendor claim]` |
| **Certification** | Approved BLE stack and verification by an Apple Certified Test Lab, ACTL (†) | Tests at a designated third-party lab. Google advises starting Fast Pair certification around the Product Verification Testing (PVT) stage `[Vendor claim]` |
| **BLE chips with vendor support** `[Vendor claim]` | Nordic nRF52 and nRF54L, TI CC2340R5, Telink | Certified list includes Nordic nRF52832, nRF52833, nRF5340 and nRF54L15, Realtek RTL8762EMF, and Telink AP2T21F40 |
| **ESP32-S3** | No Espressif SDK found, only unofficial firmware | Not on the certified list; only unofficial firmware found |

(†) Supplied by the project team. Apple shows these terms only to MFi licensees, so they were not checked.

**Unwanted-tracking alerts apply on both networks** `[Vendor claim]`. iPhones and Android phones warn a person when a tag separated from its owner keeps moving with them. On a collar, that would also alert a dog walker or sitter, and tell a thief that the dog is tracked.

**Options for this product** `[Proposed]`:

1. **Primary path, unchanged: our own Wi-Fi, GNSS and LTE Cat-M1 stack.** It reports directly to our backend, with full support for safe zones, history and alerts.
2. **Out-of-band backup, on a future PCB revision.** A separate certified BLE SoC sits beside the main tracker, for when the main battery dies or there is no cellular coverage. The owner sees it in Apple's or Google's app, not in ours.
   - It needs its own cell or a reserved charge, or it dies with the main battery.
   - Expect one network at a time: Chipolo says its dual-network tags cannot use both at once `[Vendor claim]`.
   - Path B's nRF52840 is on Nordic's Apple list, but not on Google's certified list.
   - Until then, an off-the-shelf tag on the collar gives the same backup ([COMPARISONS.md §3.4](COMPARISONS.md#34-airtag-is-a-non-gps-baseline)).
3. **Our own community BLE relay.** Our mobile app scans for the beacon of a lost collar and relays each sighting to our backend. It needs no Apple or Google network certification, but coverage depends on how many people nearby run our app. Neither the app nor the firmware has BLE code today, and sightings are entered by hand `[Code]`. To solve first:
   - **Background scanning is limited.** iOS requires a service UUID filter and scans less often in the background.
   - **The beacon needs a local trigger.** The collar learns its tracking mode from the LTE downlink `[Code]`, so without coverage it cannot be told that it is lost.
   - **The beacon identifier must rotate.** With a fixed one, anyone could follow the collar.
   - **On the ESP32-S3,** BLE needs the heap of §3.5, and the radio is off in deep sleep.

## 3. Layers 1 and 2: BLE and Wi-Fi on the ESP32-S3

### 3.1 The radio is already on the board

The ESP32-S3 has a 2.4 GHz Wi-Fi 4 and BLE 5 radio that the firmware does not use. It is separate from the SIM7080G's front end, so a scan does not conflict with `AT+CFUN` and could run while GNSS acquires. It adds no bill-of-materials cost on the dev kit.

A **passive** scan only listens for beacons. Compared with an active scan:

- it never transmits, so it avoids the 283–340 mA Wi-Fi TX peaks `[Datasheet]`;
- it does not reveal the collar to nearby networks;
- it takes longer per channel, because it must wait for a beacon (usually sent every 102.4 ms).

### 3.2 Scan time and charge

**Inputs.** The ESP32-S3 datasheet gives 88 mA for HT20 receive with the CPU idle (Table 5-7) `[Datasheet]`. This model uses 80–100 mA at 3.3 V, which is 81–101 mA at the battery after the buck conversion in [power-budget.md §1.2](power-budget.md#12-battery-terminal-accounting). ESP-IDF's default passive dwell is 360 ms per channel (`WIFI_SCAN_TYPE_PASSIVE`); 250–360 ms allows two or three beacons.

| Scan | Time | Charge at the battery `[Estimate]` | Versus a 35 s cold fix (2,499 mC) | Versus a 75 s GNSS timeout (5,355 mC) |
| --- | --- | --- | --- | --- |
| Channels 1/6/11, 300 ms each | 0.9 s | 73–91 mC (**0.020–0.025 mAh**) | 27–34x less | 59–73x less |
| 11 channels, 300 ms each | 3.3 s | 268–335 mC (**0.074–0.093 mAh**) | 7–9x less | 16–20x less |
| 13 channels, 360 ms each | 4.7 s | 380–474 mC (0.105–0.132 mAh) | 5–7x less | 11–14x less |

- **About 0.02 mAh buys the three-channel scan, not a full sweep.** A 3 s scan at 80–100 mA costs about 0.07–0.08 mAh.
- **The often-quoted "10–20x less than GNSS" depends on the comparison.** A full sweep is 7–9x cheaper than a successful cold fix and 16–20x cheaper than the timed-out window it replaces indoors.
- **Not included:** Wi-Fi start-up and calibration time, which Experiment B measures.
- **Channels 12 and 13.** The Linux regulatory database allows 2402–2482 MHz in Argentina, which covers channels 1–13, while ESP-IDF's default "world safe" domain covers 1–11. A home access point on channel 12 or 13 would be missed by an 11-channel sweep.
- **Rev 1 comparison.** [power-budget.md §2.5](power-budget.md#25-home-offload-rev-1) estimates 20 mC for the same three channels on an nRF7002, about 4x less.

**BLE is not cheaper than Wi-Fi on this chip.** The ESP32-S3 draws 93 mA while receiving BLE, against 88 mA for Wi-Fi `[Datasheet]`. Catching a beacon that advertises once per second needs a window of about 1 s, or about 94 mC: the same as the three-channel Wi-Fi scan. The µA-class BLE figures belong to SoCs such as the nRF52840 in rev 1 Path B. On the dev kit, start with Wi-Fi and keep BLE for last-metre recovery with the owner's phone.

### 3.3 Home detection

`[Proposed]`

1. **Learn.** At provisioning, or after several nights in one place with the owner's confirmation, store the home access points' BSSIDs and channels in the `config` partition.
2. **Check.** On each wake, scan the learned channels first, then 1/6/11.
3. **Match on BSSID, not SSID.** SSIDs such as a carrier's default name repeat across a city. Require one strong or two weaker known BSSIDs.
4. **Debounce.** Declare "away" only after two consecutive scans miss home. Declare "home" on one match.
5. **Act.** At home, skip GNSS and LTE, and send a small heartbeat a few times a day so the backend can tell "at home" from "dead battery".

**Modeled effect on the dev kit** `[Estimate]`, using the Normal at-home day of [power-budget.md §3.2](power-budget.md#32-profile-1-normal-at-home):

| Case | mAh/day | Days on 500 mAh |
| --- | --- | --- |
| Today: 40 full wakes at home | 61.4 | 6.9 |
| Three-channel home check, two heartbeats a day | about 33.4 | about 12.7 |
| Full 11-channel home check, two heartbeats a day | about 36.1 | about 11.8 |

This replaces 40 wakes of 2,726 mC with 40 wakes of boot plus scan, and adds two uploads. It inherits that document's optimistic 10 s warm fix, so the real saving is probably larger.

**Failure to design for:** a power cut or a router replacement makes home look like "away". The collar must then fall back to the normal wake, never to silence.

### 3.4 Wi-Fi positioning away from home

For unknown BSSIDs, the collar uploads the list with signal strengths, and the backend asks a geolocation provider for a position.

| Source | Accuracy | Notes |
| --- | --- | --- |
| Google Geolocation API | Radius typically around 20 m with two or more access points `[Vendor claim]` | |
| HERE Network Positioning | 30–50 m `[Vendor claim]` | |
| Zandbergen, 2009 | **74 m median** over 58 indoor positions `[Literature]` | An early commercial database on a 3G iPhone |

The 15–40 m planning range therefore sits at the optimistic end. Accuracy depends on how well the database covers the neighborhood, and coverage in Argentina **has not been checked**.

**Common provider rules:** at least two access points per request (HERE also accepts one plus a cell), and a cap on the list (15 for Unwired Labs, 256 for HERE). The collar should drop:

- locally administered addresses (second-least-significant bit of the first octet set), which are mostly phone hotspots and randomized radios;
- networks whose SSID ends in `_nomap`, the owner's opt-out. This has to happen on the collar, because SSIDs are never uploaded (§6.5).

### 3.5 Firmware cost: this breaks the no-heap rule

The `WIFI_SCAN_TYPE_PASSIVE` constant is ESP-IDF's C API. This firmware is `no_std` Rust, where the equivalent is `esp-radio` with `ScanTypeConfig::Passive(Duration)`. Its documentation states that Wi-Fi and BLE **require a dynamic memory allocator and a preemptive task scheduler**, and its example reserves 64 KiB plus 36 KiB of heap.

[firmware-architecture.md §2.1](firmware-architecture.md#21-embedded-rust-stack-esp-hal--esp-rtos--embassy-no_std) records the opposite decision: no allocation anywhere in the firmware.

**Recommended resolution** `[Proposed]`: amend that decision narrowly instead of working around it.

- Allow a heap in the **board crate only**, used only by the radio. The portable crates stay allocation-free.
- Run the scan **before** the modem is powered, then shut the radio down. A failed scan counts as "no information" and the wake continues.
- Outside warm Live cycles, every wake is a fresh boot, so fragmentation cannot build up over weeks.

**Version constraint:** `esp-radio` 1.0.0-beta.2 requires `esp-hal` ~1.2.0 and `esp-rtos` 0.4, which matches the board crate's pins. Version 1.0.0-rc.0 needs Rust 1.100, newer than the 1.95 build image.

## 4. Layer 3: GNSS antenna and receiver

### 4.1 Antenna options

| | Ceramic patch | Chip / SMD dielectric | Helical / QFH | Flex / FPC |
| --- | --- | --- | --- | --- |
| **Polarization** | RHCP, matches the satellites | Linear: 3 dB theoretical loss | RHCP | Linear: 3 dB theoretical loss |
| **Orientation sensitivity** | High: gain peaks at the zenith | Low to moderate: broad pattern with nulls | Moderate: wide, but still a hemisphere | Low: sold as omnidirectional |
| **Resilience on a moving collar** | Poor when tilted or underneath `[Estimate]` | Good for rotation, **poor near the body**: about 80 % loss reported for a chip antenna in a body-loading study | Good for tilt; loses most of its advantage when upside down `[Estimate]` | Good for rotation, if kept off metal and skin |
| **Ground plane** | Required; performance falls as it shrinks | Required. Example part tuned for 80×40 mm | Not required (sold as ground-plane independent) | Not required, but needs at least 1 cm of clearance from metal |
| **Size and weight of a checked part** | 18×18 mm (the supplied patch) | Taoglas GGBLA.125.A: 10×3.2×1.5 mm, 0.17 g | gnss.store ELT0014: 59.7 mm × Ø27.5 mm, about 18 g. Taoglas EAHP.125: Ø60×31.5 mm | Taoglas FXP611: 38×37×0.15 mm, 0.9 g, about 50 % efficiency at 1575 MHz |
| **Ergonomics** | Flat, but must face outward and up | Best | Protrudes from the collar | Bonds to the inside of a plastic lid |
| **Cost** | Low `[Estimate]` | Low `[Estimate]` | High: €70 for the ELT0014 | Low `[Estimate]` |

What the table means for rev 1:

- **The checked helical parts do not fit.** About 18 g is 40–70 % of the whole 25–45 g target, and 27.5 mm is as wide as the PCB limit. They are multi-band parts built for survey and drone use. A smaller L1-only helical may suit, but none was verified here. For now, the helical is the *reference* that shows how much an orientation-tolerant RHCP antenna helps.
- **Chip antennas suffer from the small board.** A 25–30 mm wide PCB cannot provide the 80×40 mm ground plane the example was tuned for.
- **Flex is the most plausible rev 1 alternative to the patch,** provided the enclosure keeps it 1 cm from the battery and PCB ground.
- **Do not expect any antenna to work well underneath a dog** `[Estimate]`. Tolerance to tilt reduces failures; layers 1, 2 and 4 cover the rest.

### 4.2 Hazard: the GNSS connector carries 3.3 V

LILYGO's schematic feeds `BLDO2` (3.3 V, on during every GNSS window) through a 10 Ω resistor and a 47 nH inductor straight onto the centre pin of the GNSS connector. That powers an *active* antenna. It has two consequences:

- **A DC-shorted antenna overloads the rail.** Some passive helical and loop designs are a short circuit at DC. Through 10 Ω, that is about 330 mA and 1.1 W in the resistor. **Measure the resistance from centre pin to shield first.** If it is low, use an inline DC block or leave the antenna off.
- **A purely passive antenna loses the amplifier.** SIMCom's hardware design guide calls an external LNA "a must to get better performance" with a passive antenna. The FXP611 is passive. A fair comparison uses active antennas, or passive ones behind an LNA.

### 4.3 Dedicated receiver or integrated GNSS

| | SIM7080G integrated GNSS | u-blox MAX-M10S |
| --- | --- | --- |
| Bands | L1 only | **Also L1 only** |
| Constellations | GPS + 1 `[Bench]` | Up to 4 concurrently `[Datasheet]` |
| Cold start, open sky | < 30 s `[Datasheet]`; first fix at 24–28 s `[Bench]` | 23–28 s `[Datasheet]` |
| Hot start | < 1 s `[Datasheet]`, never reached after a `DC3` cut | 1 s, with `V_BCKP` kept at 28 µA `[Datasheet]` |
| Assistance | XTRA refused `[Bench]` | AssistNow Live Orbits (1 s), Predictive Orbits (2–3 s), Autonomous (3–4 s) `[Datasheet]` |
| Cold-start sensitivity | -148.5 dBm `[Datasheet]` | -148 dBm `[Datasheet]` |
| Tracking sensitivity | -159 dBm `[Datasheet]` | -167 dBm `[Datasheet]` |
| Runs alongside LTE | No | Yes |
| Passive antenna | Needs an external LNA | Integrated LNA |
| Battery current | 14.7–47.9 mA (the manual contradicts itself) | 12.3 mA |

The M10 start times assume -130 dBm signals, a strong open-sky level. The last row is from [power-budget.md §1.2](power-budget.md#12-battery-terminal-accounting).

- **The M10 does not acquire weaker signals from cold.** Cold-start sensitivity is the same on both. Its gains are assistance, retained ephemeris, 8 dB better tracking, more constellations, and independence from LTE.
- **Assistance is the main reason to choose it.** Going from about 35 s to a few seconds shortens the time the antenna must stay well oriented. That matters more on a moving dog than on a bench.
- **It fits rev 1 Path B, which already includes it.** Path A's nRF9151 has its own A-GNSS and shares its front end with LTE, as the SIM7080G does.
- **AssistNow data needs a download.** Fetching it through our backend keeps the credentials off the collar.
- **The MAX-M10S column is datasheet only.** [max-m10s-active-antenna-plan.md](max-m10s-active-antenna-plan.md) is the proposed five-day bench plan that would measure it against the SIM7080G.

## 5. Layer 4: cellular positioning on the SIM7080G

### 5.1 What `AT+CENG=1,1` returns

The SIM7080G is an **LTE Cat-M1 / NB-IoT** modem. It has no 2G radio, so 2G-era "GSM triangulation" recipes do not apply. `AT+CENG=1,1` turns engineering mode on, and `AT+CENG?` reads it `[Datasheet]`:

```text
+CENG: <mode>,<Ncell>,<cell num>,<System Mode>
+CENG: 0,"<earfcn>,<pci>,<rsrp>,<rssi>,<rsrq>,<sinr>,<tac>,<cellid>,<mcc>,<mnc>,<tx power>"
+CENG: <1-6>,"<earfcn>,<pci>,<rsrp>,<rssi>,<rsrq>,<sinr>"
```

| | Serving cell (`0`) | Neighbor cells (`1`–`6`) |
| --- | --- | --- |
| Radio measurements | `EARFCN`, `PCI`, `RSRP`, `RSSI`, `RSRQ`, `SINR` | The same six |
| Global identity | `TAC`, `CellID`, `MCC`, `MNC` | **None** |

- **Neighbors have no global identity.** A provider has to resolve each `EARFCN` + `PCI` pair relative to the serving cell.
- **The number base is decimal,** for both `<tac>` and `<cellid>`, on firmware `1951B17SIM7080` `[Bench, no log]`. The manuals disagree: V1.02 describes `<cellid>` as hexadecimal, V1.05 as decimal. Reading it wrongly yields a valid-looking but wrong cell. `AT+CPSI?` prints the TAC in `0x` hexadecimal and the cell id in decimal.
- **It needs cellular RF on.** Read it after GNSS, once registered. Before that, the modem reports `NO SERVICE`.
- **No timing-advance ranging.** `AT+CGTA` exists, but the manual limits it to GSM.

> **Neighbors take time to appear.** Indoors on Movistar Argentina's Cat-M1 network, `AT+CENG?` reported the serving cell only for the first 10 s, and 2 neighbors from 28 s on (§7) `[Bench, no log]`. On an outdoor battery walk, a wait of up to 30 s found at least 1 neighbor on 71.7 % of wakes and at least 2 on 16.7 % (§7) `[Bench, no log]`. No public capture with neighbors was found. Without neighbors, layer 4 is a single-cell position. The rest of Experiment A settles it.

### 5.2 Realistic accuracy

| Method | Planning range `[Estimate]` | HERE, for LTE-M and NB-IoT `[Vendor claim]` | Published measurements `[Literature]` |
| --- | --- | --- | --- |
| Single Cell-ID | 200–600 m urban; 1–5+ km rural | 500–1,500 m | 340 m mean error by proximity in a city NB-IoT network; 600 m median for cellular positioning on a 3G iPhone |
| Multi-cell NMR (`RSRP` + `PCI`) | about 100–300 m urban | 300–700 m | about 20 m with multi-cell NB-IoT fingerprinting, **but only against a purpose-built survey of that city** |

Google describes macro cells as typically hundreds of metres, up to several thousand where cells are sparse, and rarely under 100 m.

**Use the HERE figures for design.** The planning range is what a dense network might deliver. This is good enough to say "still in the neighborhood" or "20 km away", and not to say "left the garden".

### 5.3 Cloud API comparison

| | Google Geolocation | HERE Network Positioning v2 | Unwired Labs LocationAPI |
| --- | --- | --- | --- |
| **Cat-M1 input** | No dedicated type: `gsm`, `cdma`, `wcdma`, `lte`, `nr` only | **`lteCatM`** | `lte` (its documentation heading reads "LTE, 4G, CAT-M") |
| **NB-IoT input** | None | **`nbIot`** | `nbiot`, in private beta |
| **Neighbor cells** | More `cellTowers`, each needing a `cellId` that `AT+CENG` does not give | `nmr` list of `earfcn`, `pci`, `rsrp`: **exactly what `AT+CENG` returns** | More `cells`, each needing a `cid` |
| **Area code** | `locationAreaCode` carries the TAC for LTE | Not needed in the Cat-M example | `lac` carries the TAC |
| **No match** | HTTP 404 `notFound` | HTTP 404 | Falls back to a TAC-wide position by default (`lacf`) |
| **Result caching** | Up to 30 days | Up to 24 hours for positioning results, unless a caching header says otherwise (§5.4) | Not known: terms not readable (§5.4) |

- **Google is excluded by its terms, not only by coverage.** Its service terms (§7.2) forbid using Geolocation API results "in conjunction with a non-Google map". The web app draws OpenStreetMap tiles `[Code]`.
- **Google's gaps for IoT cells.** With no Cat-M or NB-IoT type, those cells must be sent as `lte`, and a cell missing from its index returns `notFound`. How often that happens for Movistar's cells is unknown. The `TAC`/`LAC` mismatch is a naming trap rather than a blocker: the field is documented as the TAC for LTE and is optional.
- **If Google is ever used, set `considerIp: false`.** It defaults to `true`, and a server-side request would then return *the backend's own location* when no cell matches.
- **Unwired Labs' `lacf` fallback is on by default.** Read the `fallback` field and treat such a result as an area, not a position.
- **Open data.** Unwired Labs also maintains OpenCelliD, downloadable under CC BY-SA 4.0. A self-hosted copy would resolve serving cells without telling any third party. beaconDB is an open, Ichnaea-compatible service, but calls itself experimental and warns that Wi-Fi coverage is unlikely in most areas. §5.4 covers how to use local data.

**Avoid `AT+CLBS`.** The modem's built-in location command sends the cell to SIMCom's own server (`lbs-simcom.com`) directly from the collar, outside our backend's control, caching and privacy rules.

### 5.4 Reducing lookups: cache and local cell data

Everything in this section is `[Proposed]`, unless tagged otherwise. It also depends on a firmware change: a wake without a fix uploads no cell today `[Code]`, so there is nothing to look up yet.

**A cache pays off because a collar sees few cells.** The 2026-12-28 battery walk stored 60 fixes in about an hour from only 4 distinct serving cells (§7) `[Bench, no log]`. In a HERE test on that walk's cells, adding neighbors changed none of the 5 `lteCatM` answers compared `[Bench, no log]`, so the serving cell alone can be the key: `(rat, mcc, mnc, tac, cell_id) -> (lat, lon, accuracy_m)`.

- **Moving:** looking up every wake of that walk would take 4 calls instead of 60 `[Estimate]`. Looking up only the wakes without a fix would have taken none, because all 60 had one.
- **At home:** about one call per cell each time its entry expires `[Estimate]`. That is one every few weeks with a 30-day limit, but one a day under HERE's default limit.

**Provider terms limit that cache.**

- **HERE** (terms effective 14 November 2026) follows the response's caching header. Without one, positioning results may be cached for up to 24 hours. Longer storage is only for audit and legal records, and derivative works are forbidden. A HERE cache can therefore avoid repeat calls, but must not grow into our own cell database.
- **Unwired Labs:** its terms page showed no readable text on 2026-12-28. Assume a similar restriction until someone has read them (§8, question 3).

**Two local sources need no external call per lookup:**

1. **Our own GNSS fixes, first choice.** Since migration `016`, `cell_observations` holds the serving cell of each upload, and joins to its GNSS fix in `telemetry` by device and time `[Code]`. The admin console already derives an RSRP-weighted centroid and a spread radius per cell from that join (`list_cells/1` in `db/admin.ex`) `[Code]`. The same estimate could place a collar without a fix on any cell the fleet has already seen with GNSS, with no third-party terms involved. To settle first:
   - **Accuracy.** The centroid is where collars heard the cell, not where the antenna is. Require a minimum number of fixes and a minimum radius.
   - **Backlogs.** A collar that drains its queue sends the cell of the current attach with older fixes. Skip pairs with a long gap between `observed_at` and `received_at`.
   - **Privacy.** On a cell that only one other owner's collar has seen, the centroid could point to that owner's home. Use the owner's own fixes, or require several owners per cell. Store the result without device ids, so that raw rows can still be deleted (§6.5).
2. **A self-hosted OpenCelliD copy.** Import its Argentina file (MCC 722, CC BY-SA 4.0) into Postgres. Each row has a cell's identity, estimated position, range and sample count.
   - **Check coverage first.** The format documents an `LTE` radio type but none for Cat-M1. Count how many of our observed Movistar Cat-M1 cells (`722-07`) the file contains. This check runs locally and discloses nothing.
   - **Licence.** It requires visible attribution, and share-alike for adapted data. Keep it in its own table.
   - **beaconDB cannot be imported yet:** it publishes no data dump.

**Lookup order:** our own table, then OpenCelliD, then a commercial provider for cells that neither knows, possibly only while the pet is reported lost. Cache commercial answers separately, within the provider's limit, and never copy them into the other two tables. Besides cost, this also reduces how many cells a third party sees (§6.5).

## 6. Proposed hybrid architecture

Everything in this section is `[Proposed]`.

### 6.1 Decision tree per wake

```mermaid
flowchart TD
    wake["Wake: boot, battery check"] --> scan["Passive Wi-Fi scan, modem still off"]
    scan --> home{"Home BSSID seen?"}
    home -- "yes" --> hb{"Heartbeat due?"}
    hb -- "no" --> sleep["Deep sleep"]
    hb -- "yes" --> uphb["LTE: send at-home heartbeat, no coordinates"]
    uphb --> sleep
    home -- "no, or scan failed" --> gnss["Modem on, GNSS window"]
    gnss --> sats{"Any satellite in view by about 45 s?"}
    sats -- "no" --> cell["LTE attach, read AT+CENG"]
    sats -- "yes" --> fix{"Accepted fix before timeout?"}
    fix -- "yes" --> upfix["LTE: upload the GNSS fix"]
    fix -- "no" --> cell
    cell --> obs["Upload Wi-Fi list and cells"]
    upfix --> sleep
    obs --> sleep
```

- **One scan serves two purposes.** The list from the home check is kept for the fallback, so indoors costs no second scan.
- **The early exit must not be too early.** In Run 2 the modem reported no satellites in view until t = 26 s, then a good fix at 28 s, so a 25 s cut-off would have discarded it. The field walk's fixes took an estimated 33–48 s to be accepted. The 45 s here is provisional: log satellites in view over time in Experiment C before fixing it.
- **Live and Lost modes change the rules.** Skip the home shortcut when a pet is reported lost. Always try GNSS, and send the Wi-Fi and cell observations with every wake that has no fix.
- **Critical battery tier:** GNSS is already skipped after one last fix. A scan plus the serving cell could add a coarse position to the hourly upload for about 91 mC.

### 6.2 Modeled charge per wake on the dev kit

`[Estimate]`, from the phase charges of [power-budget.md §2](power-budget.md#2-phase-by-phase-energy-model-aligned-with-tracker_corerun_wake_cycle), with a 91 mC three-channel scan:

| Wake outcome | Charge | Position produced |
| --- | --- | --- |
| Home recognized, no heartbeat | **106 mC** | "At home" |
| Outdoor fix, 10 s warm start | 2,817 mC | GNSS |
| Outdoor fix, 35 s cold start (closer to the field walk) | 4,602 mC | GNSS |
| No satellites at 45 s, fallback upload | **5,316 mC** | Wi-Fi or cell |
| *Today:* 75 s GNSS timeout | 5,576 mC | **None** |
| *Today:* 90 s GNSS timeout | 6,647 mC | **None** |

The time to read `AT+CENG` is not included, nor is the modem shutdown on today's failed wakes. The fallback wake is slightly cheaper than a failed wake today, because stopping GNSS 30 s earlier (2,142 mC) saves a little more than the upload costs (1,791 mC). The gain is the position, not the energy. The energy saving comes from recognizing home.

### 6.3 Firmware impact

- **A new port in `tracker-core`,** next to the planned `MotionDetector`: a scanner that returns home, away or unknown, plus a bounded list of access points. `run_wake_cycle` stays testable on the host with a simulated scanner.
- **`AT+CENG` support in `sim7080g`: done** (`read_cell_info` in `crates/sim7080g/src/cell.rs`), available only in the `CellularActive` typestate. The parser accepts zero to six neighbors and both number bases, and `SimModem` has matching replies.
- **A new stored record.** The queue holds fixes of at most 40 B. An observation is several times larger, so it needs its own record type and a small quota, so that days indoors cannot evict real fixes.
- **Network positions never move the stationary anchor.** Its 25 m radius is far smaller than their error.

### 6.4 Protocol and backend impact

> **What exists today** is smaller than this proposal: one optional `cell` object per upload, beside `points` ([protocol §3.3](../protocol/README.md#33-serving-cell-and-neighbors-cell)). It describes the cell of the upload, not of each fix, and still needs at least one fix. The `observations` array below remains the proposal for wakes without a fix.

**Why new optional fields on `points` are not enough** `[Code]`:

- every point requires `latitude` and `longitude`, so an observation without a fix is rejected with `400`, and the firmware then drops it as malformed;
- the point decoder ignores unknown keys, so `wifi_aps` on a normal fix would be accepted and silently lost by an old backend.

**Proposal:** optional `wifi_aps` and `cell_towers` fields inside a separate record type, for example an `observations` array:

```json
{
  "device_id": "<uuid>",
  "observations": [
    {
      "recorded_at": "2026-12-22T18:00:00Z",
      "reason": "gnss_timeout",
      "battery_pct": 81,
      "wifi_aps": [{ "bssid": "02:00:00:00:00:01", "rssi": -67, "channel": 6 }],
      "cell_towers": [
        { "radio": "lte_cat_m", "mcc": 722, "mnc": 7, "tac": 1, "cid": 1, "earfcn": 1, "pci": 1, "rsrp": -98 },
        { "earfcn": 1, "pci": 2, "rsrp": -105 }
      ]
    }
  ]
}
```

- **Size.** The firmware caps a body at 960 B. One observation with 6 access points, the serving cell and 3 neighbors is about 725 B including the envelope. Ten access points with 6 neighbors is about 1,060 B and does not fit. Cap the list at the 6 strongest.
- **At-home heartbeat.** A third shape, with battery and state but no BSSID and no coordinates.
- **Contract first.** Any of this starts with new vectors in [`protocol/`](../protocol/README.md#changing-the-protocol), and the backend must deploy before the firmware.

**Backend changes:**

| Concern | Design |
| --- | --- |
| **Lookup** | Store the observation, acknowledge the collar, and resolve it in a background worker, so a slow provider never keeps the modem on |
| **Provenance** | A `source` column (`gnss`, `wifi`, `cell`) next to `accuracy_m` in telemetry |
| **Caching** | Key on the sorted BSSID set or the serving cell. Expire within the provider's limit (30 days at most for Google, 24 hours by default for HERE). Try local cell data first (§5.4) |
| **Rate limits** | A per-device limit and a global daily budget. Skip the lookup when the strongest access points have not changed. When the budget is spent, keep the observation unresolved |
| **Geofences** | **Must change first.** The zone query compares the point with `ST_DWithin` / `ST_Covers` and ignores accuracy `[Code]`. A 500 m cell position would raise false `exited_safe_zone` alerts. Raise an exit from a network position only when its whole uncertainty circle is outside the zone |
| **Display** | Show an accuracy circle and label the source. Never draw a cell position as an exact pin |

### 6.5 Privacy

A BSSID is a location. Rye and Levin (IEEE S&P 2024) used Apple's Wi-Fi positioning service to learn the precise positions of over 2 billion BSSIDs. **A home BSSID therefore equals a home address,** and [location-privacy.md](location-privacy.md) exists to protect that address. The serving cell is coarser, but still reveals the neighborhood.

| Rule | Why |
| --- | --- |
| **Home detection stays on the collar.** At home it reports a state, never BSSIDs, cells or coordinates | The server never receives the home fix, as proposed in [location-privacy.md §6](location-privacy.md#6-out-of-scope-threats-and-future-defense-layers) |
| **Never upload SSIDs** | They often contain names, and nothing here needs them |
| **Raw `wifi_aps` and `cell_towers` never leave the backend's private tables,** except to the geolocation provider | Not in the WebSocket, webhooks, logs, or any community payload. **Exception today:** the owner and administrators can read a device's cells (`GET /api/v1/devices/:id/cells` and its admin twin). Decide whether that stays before Wi-Fi data follows the same path |
| **Delete raw observations once resolved,** or after a short limit | A breach should not expose a BSSID history. **Not implemented for cells:** `cell_observations` rows stay until the device is deleted |
| **Network positions pass through the same materialized community projection as GNSS fixes** | There must be no second path to public data |
| **Do not publish `source` or the at-home state** | "At home" and its absence reveal whether the household is out (V6 in [location-privacy.md §2.8](location-privacy.md#28-v6-opt-out-default-global-websocket-fan-out-cadence-leakage-multi-pet-correlation-and-absence-high-amplifier-code)) |
| **Send providers only what they need** | No device id, owner id or token. Unwired Labs' optional `id` field stays empty |

**Two residual risks:**

- **A lost collar would carry its home's BSSID.** Flash encryption is documented but not enabled, so anyone who reads the flash could look up the owner's address. Hashing does not fix this, because the key would sit in the same flash. Home detection should not ship on field collars before flash encryption does.
- **The provider sees every lookup.** It can link requests by content even without identifiers. Self-hosted OpenCelliD data would remove this for cells, but not for Wi-Fi.

**Verification:** [`privacy_probe.py`](../backend/scripts/privacy_probe.py) `--verify` uploads marker cell values (probe T8) and fails if any of them, or a `cell` key, appears in a community response or frame. Extend it the same way for BSSIDs and `source`.

### 6.6 What this means for rev 1

| Decision | Position |
| --- | --- |
| Wi-Fi scanning | **Required.** Path A has it in the nRF7002. Path B's nRF52840 has BLE only and would need a Wi-Fi scanner or a different MCU |
| BLE home beacon | Useful on Path B, where a scan costs about 0.8 mC. It needs a beacon in the home |
| GNSS antenna | Open until Experiment C. Reserve space for both a patch and a flex antenna |
| GNSS receiver | Working A-GNSS is a requirement, whichever chip provides it |
| Accelerometer | Unchanged and complementary: it avoids wakes, while Wi-Fi makes each wake cheaper |

## 7. Next experiments (no new PCB)

Results go to [docs/BENCHMARKS.md](../docs/BENCHMARKS.md), with the firmware commit, instrument, SIM and location class of every row, as ROADMAP H1 requires. Decision rules are fixed here, before any data exists. **Never commit real BSSIDs, SSIDs, cell ids, TACs or coordinates;** follow the redactions of the [field walk](../docs/hardware-field-walk.md#privacy-redactions).

### Experiment A: `AT+CENG=1,1` neighbor cells on Movistar AR

- **Question:** does the modem report neighbor cells on this network, and do the providers know them?
- **Needs:** the current board and SIM, plus a bench feature that sends the commands.
- **Procedure:**
  1. With `AT+CFUN=1` and registration confirmed, send `AT+CENG=1,1`.
  2. Read `AT+CENG?` every 2 s, 30 times, at each of at least 5 sites: indoors, at a window, on a street, in a park, and at a low-density edge of the city. Avoid anyone's home, because step 4 sends the cells to third parties.
  3. At each site, also read `AT+CPSI?` and `AT+CEREG?` to settle the base of `<cellid>`.
  4. Send each site's cells to HERE (`lteCatM`) and Unwired Labs (`lte`), once with the serving cell only and once with neighbors. Compare with a GNSS reference.
- **Record:** neighbor count per read, time to the first non-empty answer, match rate, and error in metres.
- **Decision:**
  - A median of 2 or more neighbors at 3 or more sites: include `nmr` in the protocol.
  - Otherwise: serving cell only.
  - No provider resolves the serving cell at 3 or more sites: drop layer 4 from the first release.

**Bench result (2026-12-23, indoor bench site)** `[Bench, no log]`. One site of the five, Movistar AR LTE Cat-M1, modem firmware `1951B17SIM7080`:

- **Commands.** `AT+CENG=1,1` and `AT+CENG=0` answer in 3 ms each, `AT+CENG?` in 28 to 37 ms.
- **Number base.** `AT+CENG?` prints the TAC and the cell id in decimal, checked against the hexadecimal `AT+CEREG?`. `AT+CPSI?` prints the TAC in hexadecimal with a `0x` prefix and the cell id in decimal.
- **Settling.** Right after the PDP context came up (about 2.7 s), `AT+CENG?` was already right while `AT+CSQ` still answered `99,99`. `AT+CPSI?` had the right identity but placeholder measurements (`PCI` 0, RSRQ 0, RSRP 0, RSSI 125, RSSNR 0) and the wrong band; about 3 s later it had real values.
- **Neighbors.** None: `cell num` was 1, the serving cell alone.

**Bench result (2026-12-28, indoor, `bench-ceng-survey`)** `[Bench, no log]`. Same network and modem firmware, `AT+CENG?` every 2 s, with `t` counted from `AT+CENG=1,1` right after registration:

- **Reads.** 30 of 30 answered: `min_neighbors=0`, `median_neighbors=2`, `max_neighbors=2`, `min_cell_num=1`, `max_cell_num=3`.
- **Ramp-up.** Neighbors appear one at a time, which explains why production's single fast read right after attach saw `neighbors=0`:

  | `t` | Neighbors |
  | --- | --- |
  | 0–10 s | 0 |
  | 12–26 s | 1 |
  | 28–58 s | 2 |

- **XTRA.** `+CGNSXTRA: -2` was still there at boot and triggered the automatic `AT+CGNSCOLD` recovery before GNSS ([quirk](../docs/hardware-modem-quirks.md#cgnsxtra--2-never-clears)).

**Bench result (2026-12-28, USB warm-stay and untethered battery walk, `ceng-neighbor-wait`)** `[Bench, no log]`. LILYGO T-SIM7080G-S3, same network and modem firmware. The opt-in `ceng-neighbor-wait` feature (not on `main` yet) polls `AT+CENG?` every 2 s for up to 30 s and stops as soon as 2 neighbors are listed. Times are UTC, and upload latency is `received_at - recorded_at`:

- **USB warm-stay, before the walk** (`Live` mode, `DC3` on between cycles). 5 fixes, `19:58:18Z` to `20:02:35Z`. All 5 wakes listed 2–4 neighbors (4, 3, 4, 2, 3), with 23.9–28.4 s of upload latency.
- **Battery walk** (`Normal` mode, deep sleep with `DC3` off between cycles). 60 fixes in 62.7 min, `20:07:20Z` to `21:10:00Z`, each paired 1:1 with a cell observation. The path was 1.54 km long and reached at most 308 m from its start.
- **GNSS.** `accuracy_m` was 9.0 m at best, 11.6 m median, 23.4 m p90 and 26.9 m at worst. The median interval between fixes was 57.0 s, with only 3 gaps over 120 s (121, 221 and 326 s). No point was queued offline.
- **Battery.** 99 % to 94 % over 60 full cycles of GNSS, LTE Cat-M1, TLS and neighbor wait.
- **Cells.** All serving cells were `lte_cat_m`, in 1 TAC: 4 distinct serving cells and 11 distinct neighbor `EARFCN` + `PCI` pairs.
- **Neighbors.** 43 of 60 wakes (71.7 %) listed at least 1, and 10 of 60 (16.7 %) at least 2:

  | Neighbors | Wakes | Serving RSRP, range | Serving RSRP, median | Upload latency, median |
  | --- | --- | --- | --- | --- |
  | 0 | 17 (28.3 %) | -86 to -68 dBm | -75.0 dBm | 39.5 s |
  | 1 | 33 (55.0 %) | -101 to -76 dBm | -84.0 dBm | 39.6 s |
  | 2 | 8 (13.3 %) | -89 to -83 dBm | -84.0 dBm | 23.0 s |
  | 3 | 2 (3.3 %) | -84 dBm | -84 dBm | Not computed |

What the walk shows:

- **A strong serving cell hides its neighbors.** No wake with a serving RSRP above -76 dBm listed one. This fits the LTE idle-mode rule (`S_IntraSearch`) that lets a modem skip neighbor measurements to save power while the serving cell is strong. The network's threshold was not read, so the cause is inferred. RSRP is not the only factor: from -86 to -76 dBm, wakes with and without neighbors overlap.
- **A cold modem lists fewer neighbors.** 16.7 % of battery wakes listed at least 2, against 100 % on USB. The likely cause is that `DC3` is cut on every battery wake, but the location changed too, and the USB run is only 5 wakes.
- **The wait is expensive when it fails.** 50 of 60 wakes (83 %) used the full 30 s. Their median upload latency was about 39.5 s, against 23.0 s when 2 neighbors came early.
- **For production** `[Proposed]`. Capturing neighbors on battery is feasible, but a blind 30 s wait wastes radio time and energy when the serving RSRP is strong (above -78 dBm). If the wait is adopted, make it conditional on a weak serving RSRP or a GNSS failure. The walk cannot say how many neighbors a wake without a fix would list, because such a wake uploads no cell.

**Provider result (2026-12-28, HERE Network Positioning v2, battery-walk cells)** `[Bench, no log]`. Each point's serving cell went to `POST https://positioning.hereapi.com/v2/locate`, alone and, where the wake listed a neighbor, again with `nmr`. The error is the distance to the paired GNSS fix. Points within 100 m of the walk's start were left out for privacy. That leaves 16 of the 60 pairs, 5 of them with at least 1 neighbor. They cover all 4 of the walk's serving cells, but 11 of the 16 share one cell.

| Input, serving cell only | Resolved | Error, min | Error, median | Error, p90 (nearest rank) | Error, max |
| --- | --- | --- | --- | --- | --- |
| `lteCatM` | 16 of 16 (100 %) | 43.4 m | 148.7 m | 1,604.1 m | 1,760.8 m |
| `lte` | 14 of 16 (87.5 %) | 43.4 m | 137.3 m | 201.5 m | 385.0 m |

- **Reported accuracy.** With `lteCatM`, HERE's own `accuracy` had a median of 1,361 m and a range of 1,079–2,498 m.
- **`lte` is not more accurate, it only misses the worst points.** On the 14 points it resolved, it returned the same coordinates as `lteCatM`. The other 2, both on one macro cell and about 1.6 and 1.76 km off with `lteCatM`, returned HTTP 404 (`E606404`).
- **`nmr` changed nothing.** Coordinates and accuracy were identical to the metre with and without it: 0 of 5 points improved with `lteCatM` (median 143.3 m both ways), and 0 of the 4 that `lte` resolved (median 123.8 m both ways).
- **Schema.** `lteCatM[0]` accepted `mcc`, `mnc`, `cid`, `rsrp` and `nmr` (`earfcn`, `pci`, optional `rsrp` and `rsrq`). Adding `tac`, `earfcn`, `pci` or `rsrq` to the serving cell returned HTTP 400 (`additionalProperties`). HERE's published schema, read the same day, agrees on `earfcn` and `pci`, which it puts inside a `localId` object, but lists `tac` and `rsrq` as optional. Retest those two one at a time before the backend relies on either reading.

What the lookup shows:

- **Layer 4 works as a single-cell fallback on Movistar AR.** On this walk, HERE `lteCatM` reliably placed every point, with a median error of about 149 m. That is usable for neighborhood-level recovery when GNSS fails, though far coarser than Wi-Fi. It is one neighborhood and 4 cells, and one of them was more than 1.6 km off, so keep planning with the ranges of §5.2.
- **Neighbors bought no accuracy.** This reinforces that a blind 30 s neighbor wait on battery is not justified for HERE alone. The sample is small: 5 points, 4 of them with a single neighbor.

**Next steps.** The `nmr` decision above is not made: there is still only one survey site of the 3 that its rule needs. The walk does not count as one, because it kept moving and stopped polling at 2 neighbors; its median was 1. The protocol carries neighbors anyway, as an optional field. Nothing so far points to dropping layer 4, since HERE resolved every serving cell of the walk.

1. Run `bench-ceng-survey` at the 4 remaining sites: window, street, park, and low-density city edge. Send their cells to HERE (`lteCatM`) too, with and without `nmr`, to see how coverage and error behave outside this neighborhood.
2. Send the walk's eligible cells and each new site's to Unwired Labs (`lte`), and measure match rate and error in metres against GNSS. This is still pending, and is the only way to learn whether that provider gains anything from neighbors. Its documentation says that a cell without a `cid` is dropped, and `AT+CENG` gives none for neighbors (§5.3), so expect only the serving cell to count. Send only the cells, and leave out any pair taken near a home, as the procedure asks.
3. Do not add a blind neighbor wait for HERE. Reconsider a second `AT+CENG?` read later in the cellular session (about 15–30 s), limited to a GNSS failure or a weak serving RSRP, only if step 1 or 2 shows that neighbors reduce the error `[Proposed]`.

### Experiment B: passive Wi-Fi scan on the ESP32-S3

- **Question:** how many access points does the collar see, how fast, and at what charge?
- **Needs:** a bench feature with `esp-radio`, and a power profiler at the battery terminals.
- **Procedure:** the four phases below. Phase 1 is on `main` (PR [#123](https://github.com/lambdaclass/internet-of-dogs/pull/123), merged on 2026-12-30) and has run on hardware. Phase 2 has full runs at 2 of its 4 sites, both indoors, and short samples at the other 2, a park and a street (partial result below). The rest is `[Proposed]`.
- **Record:** access points per scan before and after filtering, RSSI range, home detection rate, time from boot to result, charge per scan including radio start-up, peak current, heap use, and image size. From Phase 3, match rate and error in metres.
- **Decision:**
  - Home seen in at least 95 % of scans at 100 mC or less: adopt the three-channel check. Otherwise, use learned channels or a longer dwell.
  - Two or more usable access points in at least 80 % of street and indoor scans: build the Wi-Fi lookup. Then measure the providers' accuracy on the same scans.

**Phase 1: bench firmware (`bench-wifi-scan`).** An opt-in Cargo feature of the board crate, `firmware/boards/lilygo-t-sim7080g-s3/`, off in the fleet image like every `bench-*` feature.

- **Radio.** `esp-radio` with `ScanTypeConfig::Passive(...)`, and a heap that only the radio uses. The heap exists only in the board crate and only with this feature. The portable crates stay allocation-free (§3.5).
- **Version.** Pin `esp-radio` 1.0.0-beta.1. The beta.2 named in §3.5 has been yanked from crates.io (checked on 2026-12-29); beta.1 has the same `esp-hal` and Rust requirements.
- **Country.** Set the regulatory domain to `AR`, channels 1–13, because ESP-IDF's world-safe default stops at 11. Set it explicitly: `esp-radio`'s own default is `CN` in beta.1 and world safe in rc.0. `AR` is not among the codes that ESP-IDF lists for `esp_wifi_set_country_code`, but `esp-radio` calls `esp_wifi_set_country`, with channels 1–13 filled in. Confirm on the bench that the driver accepts it and that channels 12 and 13 are scanned.
- **Privacy filter, on the collar.** Before anything is logged or emitted, drop locally administered addresses (second-least-significant bit of the first octet set) and SSIDs ending in `_nomap` (§3.4).
- **Settings.** Five, compared under the same conditions. `esp-radio` scans either one channel or all of them, so 1/6/11 is three scans in a row:

  | Channels | Dwell per channel | Total dwell | Charge of the dwell alone `[Estimate]` |
  | --- | --- | --- | --- |
  | 1/6/11 | 100 ms | 0.3 s | 24–30 mC |
  | 1/6/11 | 200 ms | 0.6 s | 49–61 mC |
  | 1/6/11 | 300 ms | 0.9 s | 73–91 mC |
  | 1/6/11 | 360 ms | 1.08 s | 87–109 mC |
  | 1–13 | 300 ms | 3.9 s | 316–394 mC |

  The charge uses §3.2's 81–101 mA and leaves out radio start-up, so 360 ms may miss the 100 mC limit. A 100 ms dwell is shorter than the usual 102.4 ms beacon interval, so it can miss an access point in range.
- **Log per scan.** Setting, access points before and after the filter, RSSI range, time from boot to result (including Wi-Fi start-up and calibration), heap use, and whether home was seen, as a yes or no. Report the image size once per build, against a `self-test` build of the same commit, because every `bench-*` feature turns `self-test` on.
- **No raw BSSID or SSID in any log that could be published.** The home BSSIDs to match against, and the BSSIDs that Phase 3 needs, stay in private files outside the repository.

**Phase 2: field and power measurements.**

1. Run at least 60 scans per setting at each of 4 sites: at home, in another building, on an urban street and in a park. That is at least 1,200 scans.
2. If a power profiler is available, measure current and charge at the battery terminals, from radio start-up to shutdown. Without one, charge stays an `[Estimate]`, and the 100 mC half of the home rule stays open.
3. Repeat the winning setting with the board in its enclosure, against a body or a water-filled neck phantom.

**Phase 3: provider coverage and accuracy in Argentina (HERE `wlan`).** This is the accuracy check of the second decision rule.

1. On the street and in the park, collect pairs of a GNSS fix and the filtered BSSIDs with their RSSI, plus the serving cell. The scan feature alone has neither: build it together with `bench-modem-test`, which already takes a fix and reads the cell, and keep that log private because it names both. Leave out private homes and their surroundings, as Experiment A did. Indoor scans have no GNSS reference, so this phase says nothing about indoor accuracy.
2. Send each pair's access points to `POST https://positioning.hereapi.com/v2/locate` twice: `wlan` alone, then `wlan` with the serving cell in `lteCatM`. Each `wlan` item takes a `mac` and an optional `rss`. A single access point without a cell returns HTTP 400 unless `fallback=singleWifi` is set.
3. Report the match rate and the error against GNSS in metres (min, median, p90 and max) for each input, with the number of pairs per site. Take Wi-Fi coverage from `wlan` alone: with `lteCatM` added, a match may come from the cell.

**Phase 4: decision and documentation.**

1. Apply the decision rules above as written. Their thresholds do not change once data exists.
2. Record the redacted results in `docs/BENCHMARKS.md`, in this section and in [ROADMAP.md](../ROADMAP.md) (H1). Never commit real BSSIDs, SSIDs or coordinates.
3. A pass does not settle the heap. Whether the scan can become a product feature is still question 1 of §8.

**Partial result (2026-12-29 and 2026-12-30, `bench-wifi-scan`)** `[Bench, no log]`. Phase 1 on hardware, and part of Phase 2, on the LILYGO T-SIM7080G-S3. The same firmware ran at every site, and is on `main` since 2026-12-30 (PR [#123](https://github.com/lambdaclass/internet-of-dogs/pull/123)). The two indoor sites ran 60 rounds of the 5 settings each, 300 scans per site. The two outdoor sites (2026-12-30) are **short samples, below the 60-scan minimum**: 63 scans in a park and 16 on a street. Provenance, counts before the filter and limits are in [docs/BENCHMARKS.md](../docs/BENCHMARKS.md#passive-wi-fi-scan-2026-12-29-and-2026-12-30-experiment-b).

Access points per scan after the privacy filter, as min / median / max, and the share of scans with two or more. Full runs, indoors:

| Setting | Site 1, home | Two or more | Site 2, café | Two or more | Scan time, median (site 1 / site 2) |
| --- | --- | --- | --- | --- | --- |
| 1/6/11, 100 ms | 0 / 4.0 / 9 | 58 of 60 (96.7 %) | 4 / 12.5 / 20 | 60 of 60 (100 %) | 314 / 315 ms |
| 1/6/11, 200 ms | 2 / 7.0 / 14 | 60 of 60 (100 %) | 6 / 17.0 / 24 | 60 of 60 (100 %) | 616 / 617 ms |
| 1/6/11, 300 ms | 5 / 9.0 / 14 | 60 of 60 (100 %) | 10 / 20.0 / 27 | 60 of 60 (100 %) | 917 / 918 ms |
| 1/6/11, 360 ms | 4 / 9.0 / 15 | 60 of 60 (100 %) | 12 / 21.0 / 26 | 60 of 60 (100 %) | 1,097 / 1,099 ms |
| 1–13, 300 ms | 4 / 11.5 / 17 | 60 of 60 (100 %) | 13 / 25.0 / 34 | 60 of 60 (100 %) | 3,914 / 3,917 ms |

Short samples, outdoors. Site 3 is a one-block urban park (about 7,400 m²), measured near its center, about 40–50 m from the surrounding buildings. Site 4 is an urban street:

| Setting | Site 3, park | Two or more | Site 4, street | Two or more | Scan time, median (site 3 / site 4) |
| --- | --- | --- | --- | --- | --- |
| 1/6/11, 100 ms | 8 / 11.0 / 15 | 13 of 13 (100 %) | 8 / 13.0 / 13 | 3 of 3 (100 %) | 316 / 314 ms |
| 1/6/11, 200 ms | 12 / 15.0 / 21 | 13 of 13 (100 %) | 19 / 20.0 / 20 | 3 of 3 (100 %) | 618 / 618 ms |
| 1/6/11, 300 ms | 14 / 17.0 / 22 | 12 of 12 (100 %) | 19 / 22.0 / 22 | 3 of 3 (100 %) | 919 / 918 ms |
| 1/6/11, 360 ms | 16 / 20.0 / 21 | 12 of 12 (100 %) | 20 / 22.5 / 28 | 4 of 4 (100 %) | 1,100 / 1,100 ms |
| 1–13, 300 ms | 17 / 23.0 / 29 | 13 of 13 (100 %) | 20 / 26.0 / 26 | 3 of 3 (100 %) | 3,917 / 3,917 ms |

- **Outdoors, a first look.** All 79 scans had at least 8 usable access points. The samples are too short for a rate, and the park is small and surrounded by buildings, so it does not stand for a large park or a low-density area.
- **The driver is stable.** 0 of the 600 indoor scans failed. It accepted `AR` and channels 12 and 13. No access point was heard on those two channels at any of the 4 sites, but the 1–13 sweep took the 3.9 s of 13 channels, not the 3.3 s of 11, so they are scanned (inferred).
- **Start-up is short.** The radio takes 41 ms to start cold, which is what a wake from deep sleep pays, and 11 ms warm. The first result came 1,130–1,132 ms after boot, self-tests included. This is the start-up time that §3.2 leaves out; its charge is still unknown.
- **Heap.** 46,940 B in use with the radio on, the same in all 60 rounds, and 8,976 B after shutdown. The peak was 53,252 B at site 1 and 54,252 B at site 2, of the 102,400 B reserved. This informs question 1 of §8, and does not settle it.
- **Image size.** 1,098,560 B with `bench-wifi-scan`, against 727,888 B for `self-test` (+370,672 B), and 1,160,400 B with `bench-modem-test` added.
- **Dwell.** The median grows up to 300 ms per channel, and 360 ms adds 0 at site 1 and 1.0 at site 2. The full sweep adds 2.5 and 5.0 over 1/6/11 at 300 ms, for 4.3 times the scan time. In the short samples, 360 ms adds 3.0 in the park and 0.5 on the street, and the full sweep adds 6.0 and 4.0.
- **Home detection was not tested.** Home was seen in 0 of 60 rounds because `BENCH_HOME_BSSIDS` did not match the local 2.4 GHz radio (the address of another band or interface). That is a configuration error, not a detection rate.
- **Scan the learned home channel first.** A separate single round with `bench-wifi-raw-bssid`, whose log stays private, heard a strong nearby access point (-73 dBm) on channel 5, which is not one of 1/6/11. It is one round, but it supports the order of §3.3: learned channels first, then 1/6/11.

**Decision rules so far.** Neither can be applied. The home rule has no valid detection rate and no charge. For the lookup rule, both indoor sites are above 80 % with every setting. The street sample points the same way (16 of 16 scans over the 5 settings), but it has 3–4 scans per setting instead of 60, so the rule stays open. The park does not count for this rule.

**Still open:**

- **Full street and park runs:** 60 rounds at each. The samples so far have 3–4 rounds on the street and 12–13 in the park.
- **Home detection:** site 1 again, with the verified 2.4 GHz address in `BENCH_HOME_BSSIDS`, to settle the 95 % half of the home rule.
- **Enclosure:** the winning setting in the enclosure, against a body or a water-filled neck phantom.
- **Charge:** current and charge at the battery terminals, for the 100 mC half of the home rule. This needs a power profiler.
- **Phase 3:** paired samples on the street and in the park (GNSS fix, filtered BSSIDs with RSSI, and serving cell), looked up in HERE with `wlan` and with `wlan` plus `lteCatM`, to measure the real match rate and the error in metres in Argentina.

### Experiment C: GNSS antenna A/B test at 0°, 90° and 180°

- **Question:** how much does tilt cost the supplied patch, and does another antenna do better?
- **Needs:** the supplied patch, an active helical antenna, and a flex antenna (with an LNA if passive), all with U.FL or an adapter.
- **Safety check first:** measure each antenna's DC resistance from centre pin to shield (§4.2). Do not connect a low-resistance antenna without a DC block.
- **Procedure:**
  1. Fix the board to a jig in one open-sky location, at 0° (facing up), 90° and 180°.
  2. Take at least 30 cold starts (`AT+CGNSCOLD`) for each of the 9 combinations, with a 90 s timeout.
  3. **Rotate through the antennas within each session.** Satellite geometry changes by the hour, so testing one antenna per afternoon would measure the sky instead.
  4. Repeat the 90° and 180° cases against a water-filled neck phantom.
- **Record:** fix rate within 75 s, TTFF median and p90, `HPA`, HDOP, and satellites in view every second (which also sets the early-exit threshold of §6.1).
- **Decision:**
  - The patch keeps a fix rate of at least 90 % at 90° on the phantom: **keep the patch.** The premise of §1.2 was too pessimistic.
  - Another antenna's fix rate beats it by at least 25 percentage points at 90°, and its median TTFF at 0° is no more than 5 s longer: that type goes to rev 1, subject to size.
  - A smaller difference: 30 starts cannot separate it from noise. Extend those cells to 100 starts before deciding.
  - All fail at 180°: expected. It confirms the need for layers 2 and 4.
- **Extension:** [max-m10s-active-antenna-plan.md](max-m10s-active-antenna-plan.md#5-five-day-plan) adds a u-blox MAX-M10S and an external active antenna to this test, at 0°, 90° and near a window.

**Bench pilot (2026-12-29, `bench-modem-test`)** `[Bench, no log]`. The stock patch against an external active patch (`1575.42 MHz`, 3–5 V), on the LILYGO T-SIM7080G-S3 at one outdoor urban sidewalk, `19:18Z` to `19:51Z`. All 13 runs were forced cold starts (`AT+CGNSCOLD`) with a 120 s timeout. Every run, the provenance and the limits are in [docs/BENCHMARKS.md](../docs/BENCHMARKS.md#gnss-antenna-pilot-2026-12-29-experiment-c):

| Antenna | Placement | Fixes | TTFF, range | TTFF, median | Satellites in view, highest per run | Best HPA per run |
| --- | --- | --- | --- | --- | --- | --- |
| Active | 0° | 3 of 3 | 18.0–24.0 s | 22.0 s | 8–11 | 3.5–7.1 m |
| Active | 90°, free space | 3 of 3 | 22.0–34.0 s | 32.0 s | 12 | 3.5 m |
| Active | 90°, against a torso | 3 of 3 | 22.0–28.0 s | 22.0 s | 13 | 3.5–3.7 m |
| Stock | 0° | 3 of 3 | 34.0–38.0 s | 36.0 s | 8–12 | 3.5–4.0 m |
| Stock | 90° | **0 of 1** | No fix in 120 s | n/a | 0 | n/a |

- **It decides nothing.** With `n = 3`, and `n = 1` for the stock patch at 90°, it is far from the 30 starts per cell above. The external active patch is not one of this experiment's three antennas, so only the 4 stock starts touch the 9-cell matrix.
- **Time is mixed up with the antenna.** The configurations ran as blocks over about half an hour, not in rotation. The active patch did better against the torso than in free space, which a body cannot explain, so the sky or chance matters at least as much as the placement here.
- **The stock patch's failure at 90° is the result to repeat first.** It fits the premise of §1.2, but it is one run, the last of the session, with no return to 0° to rule out a disturbed connector.
- **The safety check above was skipped.** No DC resistance was measured on either antenna.

**Still open:**

- at least 30 cold starts per cell, rotating through the antennas;
- 180° of tilt;
- the water-filled neck phantom, since the pilot used the operator's torso;
- the DC resistance of every antenna;
- the helical and flex antennas;
- the comparison with the MAX-M10S.

**Order.** B first, because home detection gives the largest modeled saving. A can run alongside it, since it shares no code. C has a first pilot, and still needs the helical and flex antennas to be bought. None of the three depends on another.

## 8. Open questions

1. **Heap:** does the team accept a radio-only heap in the board crate (§3.5)? This blocks Experiment B's code from becoming a product feature, not the experiment itself.
2. **Third-party disclosure:** may observations go to a commercial provider by default, or only with the owner's opt-in? The recommended default is opt-in, except while a pet is reported lost. No legal review has been done.
3. **Provider terms:** Unwired Labs' current terms on caching, and both providers' terms on map display, need reading before any integration. HERE's caching limit is now known: 24 hours by default for positioning results. §5.4 proposes local cell data that avoids these limits.
4. **Coverage:** how well do the Wi-Fi and cell databases cover Argentina outside city centres?
5. **Mobile app:** `react-native-maps` uses the platform's own map, so map-display terms need a separate check there.

## Sources

- **In this repository:** [hardware-research.md](hardware-research.md), [power-budget.md](power-budget.md), [location-privacy.md](location-privacy.md), [firmware-architecture.md](firmware-architecture.md), [COMPARISONS.md](COMPARISONS.md), [hardware-modem-diagnostic.md](../docs/hardware-modem-diagnostic.md), [hardware-field-walk.md](../docs/hardware-field-walk.md), [protocol/README.md](../protocol/README.md), and the backend's `domain/telemetry.ex` and `db/geofence.ex`.
- **Not in this repository:** the battery-test figures tagged `[Bench, no log]` were supplied by the project team for this document.
- **Modem and board:**
  - SIMCom SIM7080 Series AT Command Manual V1.02 (§5.2.30 `AT+CENG`, §20.2 `AT+CLBS`): <https://files.waveshare.com/upload/3/39/SIM7080_Series_AT_Command_Manual_V1.02.pdf>
  - SIMCom SIM7070/SIM7080/SIM7090 AT Command Manual V1.05 (§5.2.30 `AT+CENG`, §5.2.61 `AT+CGTA`): <https://edworks.co.kr/wp-content/uploads/2022/04/SIM7070_SIM7080_SIM7090-Series_AT-Command-Manual_V1.05.pdf>
  - SIMCom SIM7080G Hardware Design V1.04 (§4.3 GNSS, Table 33): <https://edworks.co.kr/wp-content/uploads/2022/04/SIM7080G_Hardware_Design_V1.04.pdf>
  - LILYGO T-SIM7080G schematic (sheet 4: R41, L3): <https://github.com/Xinyuan-LilyGO/LilyGo-T-SIM7080G/blob/master/schematic/T-SIM7080G_Schematic.pdf>
- **ESP32-S3 and Wi-Fi:**
  - Espressif ESP32-S3 Series Datasheet v2.2 (Tables 5-7 and 5-8): <https://www.espressif.com/sites/default/files/documentation/esp32-s3_datasheet_en.pdf>
  - ESP-IDF Wi-Fi API reference (scan defaults, country codes): <https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/api-reference/network/esp_wifi.html>
  - `esp-radio` documentation (allocator, scheduler, `ScanTypeConfig`): <https://docs.espressif.com/projects/rust/esp-radio/1.0.0-rc.0/esp32s3/esp_radio/index.html>. Version requirements are from crates.io. The country defaults and the country call in §7 were read from the published 1.0.0-beta.1 source and the rc.0 changelog on 2026-12-29.
  - Linux wireless regulatory database, `country AR` (a GitHub mirror; not checked against the regulator's text): <https://github.com/sforshee/wireless-regdb/blob/master/db.txt>
- **GNSS receivers and antennas:**
  - u-blox MAX-M10S Data Sheet, UBX-20035208 R08 (Tables 2, 3 and 5): <https://content.u-blox.com/sites/default/files/MAX-M10S_DataSheet_UBX-20035208.pdf>
  - ESA Navipedia, *Antennas*: <https://gssc.esa.int/navipedia/index.php/Antennas>
  - Taoglas GGBLA.125.A: <https://cdn.taoglas.com/datasheets/GGBLA.125.A.pdf>; FXP611.07.0092C: <https://cdn.taoglas.com/datasheets/FXP611.07.0092C.pdf>; EAHP.125: <https://www.farnell.com/datasheets/4322415.pdf>
  - gnss.store ELT0014: <https://gnss.store/products/elt0014>
  - GPS World, *Optimizing Small Antennas for Body-Loading Applications* (read through search excerpts only; the study used a head phantom, not an animal): <https://www.gpsworld.com/optimizing-small-antennas-for-body-loading-applications/>
- **Geolocation services:**
  - Google Geolocation API: <https://developers.google.com/maps/documentation/geolocation/requests-geolocation>; Google Maps Platform Service Specific Terms, §7: <https://cloud.google.com/maps-platform/terms/maps-service-terms>
  - HERE Network Positioning API v2: <https://docs.here.com/positioning/reference/here-network-positioning-api-v2-postlocate>; cell examples: <https://docs.here.com/positioning/docs/here-network-positioning-api-v2-example-cell>; Wi-Fi examples (checked on 2026-12-29): <https://docs.here.com/positioning/docs/here-network-positioning-api-v2-example-wlan>; NB-IoT and LTE-M accuracy: <https://www.here.com/developer/blog/here-network-positioning-api-nbiot-ltem>; platform terms effective 14 November 2026 (§2.a caching, §3.c restrictions; checked on 2026-12-28): <https://www.here.com/en-gb/terms/here-platform-terms>
  - Unwired Labs LocationAPI: <https://docs.unwiredlabs.com/docs/geolocation/cells>, <https://docs.unwiredlabs.com/docs/geolocation/wifi>, <https://docs.unwiredlabs.com/docs/geolocation/request>
  - OpenCelliD: <https://opencellid.org/>; downloads, database format and licence (checked on 2026-12-28): <https://opencellid.org/downloads.php>, <https://docs.opencellid.org/docs/downloads/database-format>, <https://wiki.opencellid.org/wiki/Licensing>; beaconDB (checked again on 2026-12-28): <https://beacondb.net/>
- **Trackers:**
  - Tractive (read through search excerpts only): <https://help.tractive.com/hc/en-us/articles/360019061079-Power-Saving-Zone-How-To-Guide>, <https://help.tractive.com/hc/en-us/articles/360000551885-Online-Offline-Connecting-What-do-the-different-statuses-in-the-app-mean->
  - Fi: <https://blog.tryfi.com/how-does-the-fi-collar-gps-lte-m-tracking-work>; Built In interview on its antennas: <https://builtin.com/hardware/desigining-wearable-battery-life-dogs>; home detection from a review (read through search excerpts only): <https://www.inverse.com/input/reviews/fi-smart-dog-collar-review-gps-wi-fi-cellular-tracker>
  - Whistle (read through search excerpts only): <https://www.engadget.com/2019-08-07-whistle-go-explore-review.html>. The "assisted GPS" wording comes from Whistle's own `how-whistle-works` page, which now returns 404.
  - Invoxia: <https://www.invoxia.com/blog/gpstrackers/how-mini-gps-tracker-works-long-battery-life-vs-high-accuracy/>, <https://www.invoxia.com/pet-app-blog/en-US/to-know-about-geolocalisation>
- **Crowdsourced BLE networks (checked on 2026-12-28):**
  - Apple: Find My network for accessory makers, <https://developer.apple.com/find-my/>; MFi Program, <https://mfi.apple.com/en/how-it-works> and <https://mfi.apple.com/faqs>; Find My security, <https://support.apple.com/guide/security/find-my-security-sec6cbc80fd0/web>; shared item links, <https://support.apple.com/en-us/121488>; unwanted-tracking alerts, <https://support.apple.com/en-us/119874>
  - Google: Find Hub partner guide, <https://developers.google.com/nearby/fast-pair/landing-page-find-hub>; accessory specification, <https://developers.google.com/nearby/fast-pair/specifications/extensions/fmdn>; certified chipsets, <https://developers.google.com/nearby/fast-pair/specifications/devicefeaturerequirement/devicefeaturerequirement_locatortags>; Fast Pair certification process, <https://developers.google.com/nearby/fast-pair/certification-process>; encryption and unknown tracker alerts, <https://security.googleblog.com/2024/04/find-my-device-network-security-privacy-protections.html>; item sharing, <https://support.google.com/android/answer/14796936>
  - Chips with Apple Find My support: Nordic (read through search excerpts only), <https://www.nordicsemi.com/Products/Technologies/Apple-Find-My-network>; TI CC2340R5 (read through search excerpts only), <https://www.ti.com/lit/SWRT027>; Telink, <https://telink-semi.com/applications/location-service/apple-find-my-device>
  - Unofficial ESP32 firmware (read through search excerpts only): Macless Haystack for Apple, <https://github.com/dchristl/macless-haystack>; Leon Böttger's firmware for Google, <https://www.hackster.io/news/leon-bottger-s-experimental-firmware-turns-any-espressif-esp32-into-a-google-find-my-device-tag-0cb0ea9c08c1>
  - Chipolo POP (one network at a time): <https://chipolo.net/products/chipolo-pop>
  - Core Bluetooth background scanning: <https://developer.apple.com/documentation/corebluetooth/cbcentralmanager/scanforperipherals(withservices:options:)>, <https://developer.apple.com/library/archive/documentation/NetworkingInternetWeb/Conceptual/CoreBluetooth_concepts/CoreBluetoothBackgroundProcessingForIOSApps/PerformingTasksWhileYourAppIsInTheBackground.html>
- **Literature (abstracts read, not the full papers):**
  - Erik Rye and Dave Levin. *Surveilling the Masses with Wi-Fi-Based Positioning Systems.* IEEE S&P 2024. <https://arxiv.org/abs/2405.14975>
  - Paul A. Zandbergen. *Accuracy of iPhone Locations: A Comparison of Assisted GPS, WiFi and Cellular Positioning.* Transactions in GIS 13(s1), 2009, pp. 5–25. <https://doi.org/10.1111/j.1467-9671.2009.01152.x>
  - *RSS-Based Localization and Mobility Evaluation Using a Single NB-IoT Cell.* Sensors 20(21), 6172, 2020. <https://doi.org/10.3390/s20216172>
  - Luca De Nardis et al. *Positioning by Multicell Fingerprinting in Urban NB-IoT Networks.* Sensors 23(9), 4266, 2023. <https://pmc.ncbi.nlm.nih.gov/articles/PMC10181386/>
