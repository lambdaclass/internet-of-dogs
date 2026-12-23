# Hardware Research

Phase 1 hardware research, component trade-offs, power budgets, and prototyping paths for the `internet-of-dogs` collar device.

> **Status:** working research document. No final hardware selection has been locked in yet; figures below are datasheet typicals and first-order estimates to guide Phase 1 decisions and Phase 2 dev-kit benchmarks.

For how these targets compare with commercial trackers (Tractive, Fi, PitPat, Garmin, AirTag) on weight, battery, cost, and lock-in, see [COMPARISONS.md](COMPARISONS.md). For the full phase-by-phase wake-cycle energy model, battery-sizing matrix, peak-current/brownout analysis, and monthly cellular data estimate across the dev kit and rev 1 candidates, see [power-budget.md](power-budget.md). For how BLE, Wi-Fi BSSID scanning, and cellular positioning would back up GNSS when the antenna cannot see the sky, with antenna and receiver options and the next bench experiments, see [hybrid-positioning.md](hybrid-positioning.md).

## 1. Physical and mechanical constraints

A pet collar imposes tighter size, weight, and durability limits than vehicle or industrial asset trackers:

- **Target weight:** ~25–45 g complete (including battery and enclosure) for small-to-medium dogs; under ~20–25 g if targeting cats or toy breeds.
- **Battery envelope:** single-cell 3.7 V LiPo, typically **300 mAh** (cats / small dogs), **500 mAh** (medium collar), or **800–1000 mAh** (medium / large dogs). A 500–800 mAh pouch cell already weighs ~10–18 g.
- **PCB geometry:** narrow layout (<= 25–30 mm wide) so the enclosure sits flush along the collar strap rather than dangling.
- **Environmental protection:** target **IP67/IP68** to handle rain, mud, swimming, and chewing/impacts.

## 2. Connectivity trade-offs

Connectivity is the highest-impact hardware decision because it determines regional coverage, recurring cost, peak battery current, and whether an external host MCU is required.

| Option | Reference hardware | Typical sleep / TX profile | Coverage & recurring cost | Assessment |
| --- | --- | --- | --- | --- |
| **LTE-M (Cat-M1) / NB-IoT** | **Nordic nRF9151** (SiP: Cortex-M33 + modem + GNSS) | ~2.7 uA PSM; Power Class 5 (20 dBm) lowers peak TX current vs. Class 3 (23 dBm); no external MCU needed | Strong in North America & Europe; requires IoT SIM / data plan | Best integration, footprint, and standby efficiency where LTE-M coverage is reliable. Also adds future DECT NR+ and NTN (satellite IoT) paths. |
| **LTE Cat-1 bis** | **Quectel EG800Q / EG915U**, **u-blox LENA-R8**, **SIMCom A7670SA** + external MCU (`nRF52840`, `STM32`, or `ESP32-C6`) | ~60 uA–1 mA sleep (depends on module and PSM); higher peak TX (~1.5–2 A) offset by shorter time-on-air | Runs on standard 4G LTE towers worldwide with a single antenna (local or global SIM) | Strongest option for regions with uneven LTE-M roaming (such as Latin America) and for high-frequency live tracking; requires careful power-rail design and bulk capacitance for TX bursts. |
| **LoRa / LoRaWAN / Meshtastic** | **Semtech SX1262** or **LR1110** + `nRF52840` | <2 uA sleep; ~118 mA TX (+22 dBm) for ~100–200 ms | Zero SIM or recurring carrier fee; depends on LoRaWAN gateway density or a user-owned receiver | Great for rural/hiking or off-grid variants, but unreliable as the sole radio in urban areas without dense gateway coverage. |
| **BLE / Wi-Fi scan** *(companion)* | `nRF52840` / `nRF5340` / `nRF7002` (or ESP32) | Very low passive scan / advertising draw | Short range (home / owner phone proximity) | High-leverage companion radio: recognizing a known home Wi-Fi BSSID or BLE beacon lets the collar skip GNSS and cellular completely while at home, and BLE RSSI aids last-meter recovery. |

### Regional coverage caveat (Latin America vs. US/EU)

While LTE-M and NB-IoT roaming works reliably across much of North America and Europe, LPWAN roaming in Latin America (including Argentina) via global IoT SIM aggregators (such as 1NCE, Onomondo, or Hologram) is fragmented: local carriers often prioritize standard 4G LTE, and inbound LPWAN roaming may fall back to standard LTE or 2G (where 2G has not been sunset).

Before committing to an LTE-M-only PCB for deployments in Latin America, either:
1. Validate live LTE-M attach and PSM behavior in the target region with a dev kit and real SIM, or
2. Target **LTE Cat-1 bis** so the tracker works on standard 4G LTE networks out of the box.

## 3. GNSS architectures and power consumption

### Receiver architectures

- **Integrated SiP GNSS (`nRF9151`):** minimizes board area and BOM cost and integrates tightly with cellular A-GNSS/P-GPS, though the RF front-end is time-shared with the cellular modem.
- **Standalone ultra-low-power GNSS (`u-blox MAX-M10S` / `MIA-M10Q`, `Sony CXD5605`):** dedicated L1 multi-constellation receivers with integrated DC/DC converters, best paired with Cat-1 bis or LoRa designs.
- **Cost-optimized standalone GNSS (`Quectel L76K` / `LC76G`):** compact footprints at lower unit cost, with higher active current draw than wearable-class M10/Sony receivers.
- **Cloud-solved GNSS scanner (`Semtech LR1110`):** captures short raw RF snapshots and offloads position solving to a server; only practical for LoRaWAN-centric designs where cloud solving is acceptable.

### Single-band GNSS power consumption and battery life

In **continuous tracking mode (1 Hz)**, single-band (L1) GNSS receivers fall into two broad power tiers:

- **Ultra-low-power / wearable class:** **6–30 mW**.
- **Standard / older modules (or designs without an internal buck converter):** **65–120 mW**.

#### Reference figures (datasheet typical, 1 Hz continuous tracking)

| Receiver / Module | Supply | Typical Power | Notes |
| --- | --- | --- | --- |
| **Sony CXD5605** | 1.8 V | ~6 mW | Ultra-low-power L1 benchmark |
| **u-blox MAX-M10S / MIA-M10Q** | 1.8 V / 3.0 V | ~16–30 mW | Integrated DC/DC; ~16 mW GPS-only up to ~25–30 mW with 4 constellations |
| **u-blox NEO-M8N** | 3.0 V | ~69–90 mW | 23–30 mA depending on active constellations |
| **Quectel LC76G** (Airoha AG3352) | 3.3 V | ~79–112 mW | 24–34 mA depending on variant and active constellations |

#### Real-world power budget factors

- **Concurrent constellations:** tracking 3–4 constellations (GPS + Galileo + BeiDou + GLONASS) improves urban/canopy fixes but typically increases draw by 30–60% over GPS-only.
- **Assisted GNSS (A-GNSS):** fetching ephemeris/almanac data over the cellular link cuts time-to-first-fix from ~30–45 s (cold start) down to ~3–8 s, reducing per-fix GNSS energy by ~4–5x.
- **Active antennas:** an external active antenna or LNA adds ~10–30 mW; a passive antenna with an internal LNA avoids this overhead.
- **Acquisition vs. tracking:** cold starts and weak indoor signals draw more power than open-sky continuous tracking.
- **Regulation losses:** powering a 1.8 V GNSS chip from a 3.7 V LiPo through an LDO wastes ~50% of the energy as heat; power budgets should be calculated at the battery, using a buck converter (or a module with one integrated).

#### Estimated battery life (GNSS only, continuous tracking)

Assuming a **3.7 V LiPo** and **~85% effective usable energy** (accounting for DC/DC efficiency and usable battery capacity):

| LiPo Battery | Usable Energy (~85%) | ~6 mW GNSS | ~25 mW GNSS | ~85 mW GNSS |
| --- | --- | --- | --- | --- |
| **300 mAh** (cats / small dogs) | ~940 mWh | ~6.5 days (157 h) | ~1.6 days (38 h) | ~11 h |
| **500 mAh** (medium collar) | ~1570 mWh | ~11 days (262 h) | ~2.6 days (63 h) | ~18.5 h |
| **1000 mAh** (medium / large dogs) | ~3150 mWh | ~22 days (524 h) | ~5.2 days (126 h) | ~1.5 days (37 h) |

## 4. Sensors, PMIC, and two-mode power strategy

Pets typically rest or sleep 16–20 hours per day. Achieving multi-week battery life depends primarily on keeping the GNSS receiver and radio off whenever the pet is stationary or inside a known safe area.

### Supporting silicon

- **Ultra-low-power 3-axis accelerometer (`ST LIS2DW12` or `ADXL362`):** ~1 uA in wake-on-motion mode; keeps the MCU, GNSS, and cellular modem in deep sleep and wakes the system via hardware interrupt only when sustained motion occurs. If the exploratory behavioral and routine modeling in [jepa-behavior-intelligence.md](jepa-behavior-intelligence.md) is pursued, a low-power 6-axis IMU (accelerometer + gyroscope) is worth evaluating against this part's power and BOM cost before the rev 1 freeze.
- **PMIC + fuel gauge (`Nordic nPM1300` or equivalent):** handles LiPo charging with NTC temperature protection, buck regulation, ultra-low-drain ship mode, and accurate state-of-charge reporting (more reliable than raw battery voltage under cellular TX sag).
- **Recovery aids (optional, low cost):** piezo buzzer and high-visibility LED triggered remotely during lost-pet recovery.

### Full-system runtime and operating modes

In a real collar (e.g. a **500 mAh** LiPo with a **~25 mW** GNSS receiver), the MCU and wireless radio significantly reduce continuous runtime:

- **Continuous tracking + LoRaWAN** (reporting every 30–60 s, ~30–35 mW total): **~45–50 h (~2 days)**.
- **Continuous tracking + LTE-M / NB-IoT** (reporting every 30–60 s, ~45–75 mW total): **~20–35 h (~1–1.5 days)**.

To balance battery life with rescue responsiveness, the firmware should implement two distinct operating modes:

1. **Normal / power-save mode (default):** sleeps at <0.5 mW when stationary (accelerometer) or at home (known Wi-Fi BSSID / BLE beacon), waking for periodic A-GNSS hot fixes every 1–5 min while moving. At an average system draw of ~2–8 mW, a **500 mAh** LiPo yields **~1–3 weeks** (longer with larger batteries or lower reporting cadence).
2. **Live / lost-pet mode (on-demand or geofence breach):** increases reporting cadence to every 5–30 s (up to continuous 1 Hz GNSS) to prioritize fast recovery over battery life, yielding hours to ~1–2 days of tracking.

[power-budget.md](power-budget.md) models both modes per platform (dev kit, nRF9151, Cat-1 bis, LoRaWAN) from the firmware's actual wake cycle.

## 5. Antennas, charging, and enclosure notes

- **Body detuning:** a pet's neck absorbs RF energy and detunes small chip/ceramic antennas. Reserve clean ground-plane keep-out areas, place the GNSS antenna facing outward/skyward, and plan for RF matching adjustments with the PCB mounted on a collar phantom.
- **Waterproof charging:** exposed USB-C receptacles trap mud, hair, and moisture. Prefer sealed **magnetic pogo pins** (or a well-gasketed port / inductive charging) for production enclosures.
- **Collar attachment:** integrate strap loops or a low-profile clip into the enclosure (TPU/ABS or potted shell) so the tracker cannot swing or detach during rough play.

### Bench hardware and antenna observations (LILYGO T-SIM7080G-S3)

What the firmware has run on so far, and what GNSS reception looked like. Runs 1 and 2 are the two live `bench-modem-test` runs in [hardware-modem-diagnostic.md](../docs/hardware-modem-diagnostic.md). Runs 3 to 5 are three later `bench-modem-test` runs on the same board, on 2026-12-18. They used temporary diagnostic builds with XTRA (A-GNSS) and cold-start steps, and their serial logs are not in that document.

**Test setup**

- **Board:** LILYGO T-SIM7080G-S3, with an `ESP32-S3` (chip revision `v0.2`, 16 MB flash), a `SIMCOM_SIM7080` modem at firmware `1951B17SIM7080`, and an `AXP2101` PMU (chip id `0x4a`).
- **GNSS antenna:** the ceramic patch antenna supplied with the board, on the GNSS U.FL connector. The firmware treats it as an active antenna powered from `AXP2101` `BLDO2`: preset to 3300 mV (register `0x97 = 0x1c`) and switched on only while GNSS runs. On this silicon `BLDO1`, the ESP32-S3 <-> SIM7080G UART level-shifter rail, reads 1800 mV (`0x96 = 0x0d`), not the 3300 mV the firmware first assumed.
- **LTE antenna:** the flexible (FPC) antenna supplied with the board.
- The captures only record "LTE and GNSS antennas connected". The antenna types above describe the bench setup; the logs do not show them.
- **Power:** Run 1 ran on USB-C alone (`battery voltage ADC: no battery`). Run 2 ran on USB-C plus a Samsung 18650 cell, which the PMU measured at 3696 mV. Neither run shows the modem running from the battery alone.
- **Network:** a consumer Movistar Argentina SIM on LTE Cat-M1.

**GNSS reception**

| Run | Where | What the receiver did |
| --- | --- | --- |
| [Run 1](../docs/hardware-modem-diagnostic.md#run-1-indoors-before-the-bldo1-fix-2026-12-18t0347z) (`2026-12-18T03:47Z`) | Indoors | No fix within 120 s and 0 satellites in view throughout. The engine reported only its coarse default position. |
| [Run 2](../docs/hardware-modem-diagnostic.md#run-2-outdoors-merged-build-first-gnss-fix-2026-12-18t1408z) (`2026-12-18T14:08Z`) | Outdoors, in a patio | First fix 28.0 s after `AT+CGNSPWR=1` (28,035 ms; with 2 s polls, an upper bound accurate to one poll), with 6 satellites in view and HDOP 1.9. HPA then fell from 35.8 m to 22.3 m to 15.9 m over 4 s (polls at t = 28, 30 and 32 s). |
| Run 3 (2026-12-18) | Indoors | XTRA trial with `xtra3grc.bin`. The download succeeded (`+HTTPTOFS: 200,34335`, 34,335 B), and `AT+CGNSCPY` answered a bare `OK`. `AT+CGNSXTRA` then reported `+CGNSXTRA: -2`, and `AT+CGNSXTRA=1` was refused with `+CME ERROR: operation not allowed`. |
| Run 4 (2026-12-18; `AT+CCLK?` `"26/12/18,17:39:04-12"`, i.e. 20:39Z) | Outdoors, on a terrace | XTRA trial with `xtra3gr.bin`, with the modem clock set by network time (`AT+CLTS=1`). The download succeeded (`200`, 34,335 B in 4135 ms), and `AT+CGNSCPY` answered `+CGNSCPY: 0` (309 ms). `AT+CGNSXTRA` still reported `+CGNSXTRA: -2`, and `AT+CGNSXTRA=1` was refused with `+CME ERROR: operation not allowed`, both before and after `AT+CGNSPWR=1`. The engine saw 0 satellites in 120 s, although it decoded UTC time at t = 22 s. No fix. |
| Run 5 (2026-12-18) | Outdoors, on a terrace (A/B against Run 4) | No XTRA download and no `AT+CGNSXTRA=1`. `AT+CGNSCOLD` was sent right after `AT+CGNSPWR=1` (accepted in 1107 ms; it purges the engine's assistance data). First fix 24.0 s after `AT+CGNSPWR=1` (24,037 ms, the cold start included; 2 s polls), with 4 satellites in view and HDOP 2.8. Over the 5 confirming samples (10 s), HPA fell monotonically: 46.0, 41.2, 37.4, 34.7, 32.5, 30.9 m. |

- Runs 1 and 2 had no assistance data. The diagnostic sent no XTRA or start-mode command, and Run 1 saw no satellites, so it left no recent ephemeris behind for Run 2.
- Runs 1 and 2 did not record which constellations the engine tracked: the diagnostic did not query `AT+CGNSMOD` then. In the later runs, `AT+CGNSMOD=?` answered `+CGNSMOD: 1,(0-1),(0-1),(0-1),(0-1)` and `AT+CGNSMOD?` answered `+CGNSMOD: 1,1,0,0,0` (GPS + GLONASS). `AT+CGNSMOD=1,1,1,1,1` and `AT+CGNSMOD=1,1,1,1,0` were both refused with `+CME ERROR: operation not allowed`. GPS plus one secondary constellation is the most `1951B17SIM7080` supports.
- **XTRA does not work on `1951B17SIM7080`.** In Runs 3 and 4, downloading and copying the file (`+HTTPTOFS: 200,34335`, then `AT+CGNSCPY` with `OK` or `+CGNSCPY: 0`) led to `+CGNSXTRA: -2`, even with the clock synced through `CLTS=1`. `AT+CGNSXTRA=1` was always refused. Outdoors, the engine then saw 0 satellites (Run 4) until a run that skipped XTRA and sent `AT+CGNSCOLD` (Run 5). The firmware therefore never enables or loads XTRA. `start_gnss` sends no `AT+CGNSXTRA=1`, and `bench-modem-test` sends no download, load or enable. The driver has no XTRA download, load or enable code.
- **Automatic recovery from `+CGNSXTRA: -2`.** On the first start after each modem power-on, after `AT+CFUN=0` (cellular RF off) and before `AT+CGNSPWR=1`, `start_gnss` reads `AT+CGNSXTRA` (`query_xtra_stalled`). If the answer is the lone `+CGNSXTRA: -2` of Runs 3 and 4, it sends `AT+CGNSCOLD` right after `AT+CGNSPWR=1` succeeds, as Run 5 did by hand, to purge the stalled assistance data. Both steps are best-effort. Only a dead link during the read fails `start_gnss`, before the antenna is powered, and whatever `AT+CGNSCOLD` answers, the engine stays on. `ERROR` (no file) and any validity line (valid, expired, or of unknown age) send no `AT+CGNSCOLD`, so warm and hot starts keep their assistance data. `bench-modem-test` makes the same recovery, logs it, and reads `AT+CGNSXTRA` again after GNSS.
- **`GnssCriteria::DEFAULT` now accepts Run 5's fixes.** The earlier gates, `max_hdop: 2.5` and `max_accuracy_m: 25.0`, rejected all six: HDOP 2.8 is above 2.5, and every HPA sample (46.0 m down to 30.9 m) is above 25 m, so `acquire_fix` would have kept polling until its timeout. To tolerate this 4-satellite patch geometry, the defaults are now `max_hdop: 3.5` and `max_accuracy_m: 50.0`. The other gates are unchanged: at least 4 satellites, 2 consecutive fixes, a 12 m target and 5 settle polls. Replayed on the host from the recorded satellites, HDOP and HPA (`acquisition_on_the_run5_sequence_settles_to_30_9_m`), the two-fix streak ends at 41.2 m and the settle window returns 30.9 m. With 4 satellites in view the geometry is still poor, so antenna gain and placement remain the main lever for accuracy, not the gates or the constellation set.
- Run 5 changed two things at once against Run 4: no XTRA, and an `AT+CGNSCOLD`. It does not show whether `AT+CGNSCOLD` alone clears `+CGNSXTRA: -2`, or whether that state survives a modem power cycle. A traced run on 2026-12-22 ([hardware-modem-upload-log.md](../docs/hardware-modem-upload-log.md)) answered both: `-2` was still there after an accepted `AT+CGNSCOLD`, and after an `AT+CGNSCOLD` followed by an `AT+CPOWD=1` power cycle. `start_gnss` therefore checks and cold-starts once per modem power-on. Every wake from deep sleep still cold-starts such a modem; a warm Live cycle no longer does.
- Each outdoor fix (Runs 2 and 5) is a single sample, not a TTFF figure. ROADMAP H1 asks for distributions.

**What limits accuracy and TTFF on this hardware**

- **A single band.** The SIM7080G receives only the L1 band. DigiKey's [parametric listing](https://www.digikey.com/en/products/detail/simcom-wireless-solutions-limited/SIM7080G/15841448) (a distributor summary, not a SIMCom datasheet) gives frequency ranges only within 1559–1606 MHz, which covers GPS L1, Galileo E1, BeiDou B1 and GLONASS G1, and nothing near L5/E5a (1176 MHz). There is no second frequency to correct ionospheric delay, so accuracy rests on satellite geometry, the number of satellites, and the antenna.
- **The small ceramic patch.** With the supplied patch, accuracy and TTFF depend heavily on pointing it at the sky, the ground plane under it, its distance from the LTE antenna, and (on a collar) the body detuning noted above. Indoors (Run 1) it saw no satellites at all. Outdoors, Run 5 saw only 4 satellites, at HDOP 2.8, and HPA was still 30.9 m 10 s after the first fix. That was above the former 25 m gate; the default now accepts up to 50 m. A better-placed or higher-gain antenna is the main lever for both accuracy and TTFF on this board.
- **Constellations.** More L1 constellations put more satellites in view. The SIM7080 AT Command Manual V1.02 (section 8.2.6, `AT+CGNSMOD`), however, allows only one of GLONASS, BeiDou, Galileo and QZSS besides GPS. It also saves the setting in NVRAM and says it takes effect after a reboot. On the bench, `1951B17SIM7080` confirmed it: `AT+CGNSMOD=?` answered `1,(0-1),(0-1),(0-1),(0-1)`, `AT+CGNSMOD?` reported `1,1,0,0,0` (GPS + GLONASS), and both `1,1,1,1,1` and `1,1,1,1,0` were refused with `+CME ERROR: operation not allowed`. `1,1,0,0,0` is the maximum. The driver ([`gnss.rs`](../firmware/crates/sim7080g/src/gnss.rs)) therefore asks only for GPS + GLONASS, and writes it only if the modem tracks fewer constellations.
- **Post-fix convergence.** HPA falls quickly after the first fix. After its two-fix streak, `GnssCriteria::DEFAULT` now polls up to 5 more times (1 s apart), unless a fix is already 12 m or better, and returns the most accurate qualifying fix. On Run 2's sequence the streak now ends at 22.3 m (the 35.8 m first fix qualifies under the 50 m ceiling), and the first settle poll brings 15.9 m. This costs up to 5 s more GNSS-on time per fix. Run 5 converged more slowly (46.0 m to 30.9 m over 10 s, about 1.5 m/s). Under the former 25 m gate it never qualified, so the settle window never started. Under the current defaults the streak ends at 41.2 m and the settle window returns 30.9 m.
- **A-GNSS (XTRA).** Not usable on `1951B17SIM7080` (Runs 3 and 4 above). `AT+CGNSXTRA=1` is refused, and a loaded file left the engine at `+CGNSXTRA: -2` with no satellites in view. `start_gnss` does not enable XTRA. It only recovers from the stalled `+CGNSXTRA: -2` with `AT+CGNSCOLD` (above). The driver's opt-in XTRA download helper (`AT+HTTPTOFS`, `AT+CGNSCPY`, `AT+CGNSXTRA=1`), which nothing called, was removed. XTRA's effect on TTFF therefore remains unmeasured on this module. The 30–45 s to 3–8 s figure in [§3](#real-world-power-budget-factors) is a general A-GNSS estimate that this modem firmware has not been able to deliver.

## 6. Candidate development kits (Phase 2 prototyping)

Before spinning a custom PCB, Phase 2 can validate real-world coverage, TTFF, and power draw with off-the-shelf kits:

| Prototyping path | Recommended hardware | Best for |
| --- | --- | --- |
| **LTE-M / NB-IoT + GNSS + Wi-Fi/BLE** | **Nordic Thingy:91 X** (nRF9151 + nRF7002 + nPM1300 + IMU + battery) or **nRF9151 DK** | Fastest path to test single-chip LTE-M/A-GNSS/Wi-Fi locationing and Zephyr (`nRF Connect SDK`) power profiling. |
| **LTE Cat-1 bis (4G global / LATAM)** | **Quectel EG915U** or **SIMCom A7670SA** dev board + **u-blox MAX-M10S** breakout + **nRF52840 / ESP32-C6** | Immediate field testing on standard 4G networks with a local SIM, especially in Latin America. |
| **LoRa / modular off-grid** | **RAKwireless WisBlock** (`RAK4631` nRF52840 + SX1262 + GNSS module + accelerometer) | Rapid snap-together LoRaWAN / Meshtastic range and low-power tests. |
