# Hardware Research

Phase 1 hardware research, component trade-offs, power budgets, and prototyping paths for the `pet-tracker` collar device.

> **Status:** working research document. No final hardware selection has been locked in yet; figures below are datasheet typicals and first-order estimates to guide Phase 1 decisions and Phase 2 dev-kit benchmarks.

For how these targets compare with commercial trackers (Tractive, Fi, PitPat, Garmin, AirTag) on weight, battery, cost, and lock-in, see [COMPARISONS.md](COMPARISONS.md). For the full phase-by-phase wake-cycle energy model, battery-sizing matrix, peak-current/brownout analysis, and monthly cellular data estimate across the dev kit and rev 1 candidates, see [power-budget.md](power-budget.md).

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

## 6. Candidate development kits (Phase 2 prototyping)

Before spinning a custom PCB, Phase 2 can validate real-world coverage, TTFF, and power draw with off-the-shelf kits:

| Prototyping path | Recommended hardware | Best for |
| --- | --- | --- |
| **LTE-M / NB-IoT + GNSS + Wi-Fi/BLE** | **Nordic Thingy:91 X** (nRF9151 + nRF7002 + nPM1300 + IMU + battery) or **nRF9151 DK** | Fastest path to test single-chip LTE-M/A-GNSS/Wi-Fi locationing and Zephyr (`nRF Connect SDK`) power profiling. |
| **LTE Cat-1 bis (4G global / LATAM)** | **Quectel EG915U** or **SIMCom A7670SA** dev board + **u-blox MAX-M10S** breakout + **nRF52840 / ESP32-C6** | Immediate field testing on standard 4G networks with a local SIM, especially in Latin America. |
| **LoRa / modular off-grid** | **RAKwireless WisBlock** (`RAK4631` nRF52840 + SX1262 + GNSS module + accelerometer) | Rapid snap-together LoRaWAN / Meshtastic range and low-power tests. |
