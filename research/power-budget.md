# Power Budget Analysis

A first-order energy model for the `internet-of-dogs` collar. It follows `tracker_core::run_wake_cycle` phase by phase and compares the dev kit with three candidate boards. It covers battery sizing, peak current and brownout limits, sensitivity to adverse conditions, monthly cellular data volume, and how the M4 and H1 bench measurements will replace each estimate.

> **Provenance (read first):**
>
> - **`[Code]`**: constants and state-machine behavior read from `firmware/` on `main` (`9379c1d`).
> - **`[Datasheet]`**: typical electrical figures from official component datasheets (see [Sources](#sources)).
> - **`[Vendor ref]`**: a vendor's board-level reference figure, for example LilyGO's ~360 µA for `MinimalDeepSleepExample`. This project has not reproduced it.
> - **`[Estimate]`**: unmeasured engineering assumptions, such as active-phase durations, board leakage, and bytes on the wire. Each one is replaced by a measurement in [docs/BENCHMARKS.md](../docs/BENCHMARKS.md) during M4 and H1 (§7). None has been replaced yet: that file holds only a small GNSS antenna pilot so far.
> - **`internet-of-dogs` has zero physical hardware measurements.** Every runtime below is a first-order engineering projection, not a measured battery life. The rev 1 boards (Paths A and B) have not been designed, built, or measured. The LoRaWAN board is an off-grid reference that is outside rev 1 scope ([COMPARISONS.md](COMPARISONS.md#35-garmin-vhf-buys-off-grid-range-with-weight-price-and-lock-in)).
>
> **Related documents:**
>
> - [hardware-research.md](hardware-research.md): the component trade-offs and the 2–8 mW / 1–3 week Normal-mode target this model checks.
> - [firmware-architecture.md](firmware-architecture.md): the wake cycle, the transport, and the storage design whose costs are modeled here.
> - [COMPARISONS.md](COMPARISONS.md): commercial battery claims, the SIM-cost assumption (§6.2), and the measurement protocol.
> - [ROADMAP.md](../ROADMAP.md): milestones M4 (measured power) and H1 (bench validation), which replace the estimates here.

## 1. Methodology, battery model, and equations

### 1.1 Battery model

- **Cell:** single-cell LiPo, nominal voltage $V_{\text{nom}} = 3.7\text{ V}$. Open-circuit voltage is 4.2 V full, about 3.80 V at 50 % state of charge (SoC), about 3.55 V at 10 % SoC, and 3.0 V nominal empty.
- **Usable capacity:** $C_{\text{usable}} = C_{\text{nom}} \times k_{\text{usable}}$.
  - $k_{\text{usable}} = 0.85$ at 25 °C. It covers a 3.3–3.4 V system cutoff above the 3.0 V empty point, cell tolerance, and about 100–200 cycles of aging.
  - $k_{\text{usable}} = 0.65$ at 0 °C, about 23.5 % below the 25 °C figure.
  - [hardware-research.md](hardware-research.md#estimated-battery-life-gnss-only-continuous-tracking) also uses about 85 %, but there it covers both DC/DC losses and usable capacity. Here regulator losses are already in $I_{\text{bat}}$ (§1.2), so 0.85 covers capacity only, and nothing is counted twice.
- **Self-discharge is not in the model.** A practical LiPo loses about 2–3 % per month, or 0.33–0.50 mAh/day on a 500 mAh cell. That matters only where the modeled drain is already tiny:
  - Path A at home with batching (§3.2) drops from 106.2 to about 94–98 days.
  - Path A Critical survival (§3.6) drops from 117.4 to about 49–61 days.

  Treat any runtime above about 60 days as an upper bound. Retries, Live sessions, and cell aging all pull it lower.

### 1.2 Battery-terminal accounting

Every current $I_{\text{bat}}$ and charge $Q_{\text{bat}}$ in this document is referred to the battery terminals at $V_{\text{nom}} = 3.7\text{ V}$. Each load is converted once, according to how it is supplied:

| Supply path | Conversion to battery current | Used for |
| --- | --- | --- |
| Buck regulator | $I_{\text{bat}} = \dfrac{V_{\text{rail}} \cdot I_{\text{rail}}}{V_{\text{nom}} \cdot \eta_{\text{buck}}}$ | AXP2101 DC1 (ESP32-S3, 3.3 V) and DC3 (SIM7080G, 3.0 V) with $\eta_{\text{buck}} = 0.88$. nPM1300 bucks and the bucks integrated in the MAX-M10S and SX1262 with $\eta_{\text{buck}} = 0.90$. |
| LDO | $I_{\text{bat}} = I_{\text{rail}} + I_{Q,\text{LDO}}$. Power efficiency is only $V_{\text{rail}}/V_{\text{nom}}$, for example 48.6 % for a 1.8 V rail from 3.7 V. | AXP2101 `BLDO2` (3.3 V active GNSS antenna) and any LDO-fed 1.8 V rail |
| Direct VBAT | $I_{\text{bat}} = I_{\text{load}}$ | nRF9151; the Cat-1 bis module VBAT |

Worked conversions used throughout:

- ESP32-S3 at 240 MHz: 28 mA at 3.3 V gives **28.4 mA** at the battery. At 80 MHz, 14 mA gives **14.2 mA**. Both are `[Estimate]` model inputs, and both are optimistic. The ESP32-S3 datasheet gives 32.9 mA at 240 MHz and 22.0 mA at 80 MHz (Modem-sleep, CPU idle, peripheral clocks off); 28.4 mA is its 80 MHz single-core active figure. §1.5 sizes the effect.
- SIM7080G GNSS: 25 mA at 3.0 V gives **23.0 mA** `[Estimate]`. The SIM7080G hardware design manual is inconsistent here: one section gives 16 mA and a table gives 52 mA typical while acquiring, which is 14.7–47.9 mA at the battery.
- MAX-M10S acquisition: 13.7 mA (11.5 mA VCC + 2.2 mA VIO) at 3.0 V gives **12.3 mA**. The datasheet lists 2.3 mA for VIO; the 0.1 mA gap is inside the rounding to 14.0 mA in §2.3.

### 1.3 Core equations

| Quantity | Equation |
| --- | --- |
| Charge per phase | $Q\text{ [mC]} = I_{\text{bat}}\text{ [mA]} \times t\text{ [s]}$; $Q\text{ [µAh]} = Q\text{ [mC]} / 3.6$; $Q\text{ [mAh]} = Q\text{ [mC]} / 3600$ |
| Sleep time per day | $t_{\text{sleep}} = \max(0,\ 86400 - t_{\text{active}})$. The active time is subtracted exactly, which matters in Live mode, where the collar is awake about half the day. |
| Daily charge | $Q_{\text{day}}\text{ [mAh/day]} = \dfrac{I_{\text{sleep}}\text{ [mA]} \cdot t_{\text{sleep}}\text{ [s]} + \sum_k N_k \cdot Q_k\text{ [mC]}}{3600}$, where $N_k$ is how many times phase $k$ runs per day |
| Average current and power | $I_{\text{avg}}\text{ [mA]} = Q_{\text{day}} / 24$; $P_{\text{avg}}\text{ [mW]} = I_{\text{avg}} \cdot V_{\text{nom}}$ |
| Runtime to cutoff | $\text{Days} = \dfrac{C_{\text{nom}} \cdot k_{\text{usable}}}{Q_{\text{day}}}$ |
| Critical-tier survival | The tier starts at `CRITICAL_BATTERY_PCT = 10`, so the remaining reserve is $0.10 \times C_{\text{usable}}$: 42.5 mAh on a 500 mAh cell. |

### 1.4 Firmware constants that shape the budget `[Code]`

| Constant (crate, file) | Value | Effect on the budget |
| --- | --- | --- |
| `DeviceConfig::DEFAULT` (`tracker-core`, `config.rs`) | `normal_interval_s` 300 s (60–3600), `live_interval_s` 30 s (15–300), `eco_interval_s` 900 s (300–7200), `stationary_max_interval_s` 1800 s, `stationary_radius_m` 25 m, `gnss_timeout_warm_s` 75 (45 before the field walk), `gnss_timeout_cold_s` 90, `max_batches_per_wake` 8 | Wake cadence and the worst-case GNSS window |
| Stationary backoff (`tracker-core`, `policy.rs`) | From `STATIONARY_STRETCH_MIN_STREAK = 2`, the sleep is `normal × 2^(streak−1)`, capped at 1800 s, so a rest block runs 300, 300, 600, 1200, then 1800 s | Wakes per day while resting, without an IMU |
| Sleep bounds (`policy.rs`) | `CRITICAL_SLEEP_S` 3600, `MIN_SLEEP_S` 15, `MAX_SLEEP_S` 7200 | Critical cadence: 24 wakes/day |
| Battery tiers (`battery.rs`) | `CRITICAL_BATTERY_PCT` 10 (exit at 15), `LOW_BATTERY_PCT` 20 (exit at 25) | The Critical reserve. The Low tier demotes Live to Normal (`effective_mode`, `cycle.rs`). |
| `BackoffPolicy::DEFAULT` (`backoff.rs`) | 120 s × 2^(n−1), capped at 1800 s; 3600 s after an auth rejection; ±15 % jitter | Bounds retry storms when attach or upload keeps failing |
| `RtcState` (`rtc_state.rs`) | `ENCODED_LEN` 59 B plus CRC32; 3 panics within 120 s cause a 900 s sleep | Boot-path work; the boot-loop guard |
| `run_wake_cycle` (`cycle.rs`) | The warm timeout applies whenever `RtcState::last_fix` is set. The queue is flushed only if the backoff has expired and the queue is not empty. Critical tier: one last-gasp fix on entry, then GNSS is skipped and at most 1 request is sent per wake. `MAX_BATCH_FIXES` 8. | Which phases run on each wake |
| `GnssCriteria::DEFAULT` (`sim7080g`, `gnss.rs`) | HDOP ≤ 3.5, accuracy ≤ 50 m, ≥ 4 satellites used, **2 consecutive** qualifying reports, polled every 1000 ms; then up to 5 settle polls unless a fix is already ≤ 12 m (`target_accuracy_m`, `settle_polls`) | The minimum GNSS-on time per fix, plus up to 5 s while HPA converges |
| `CellularConfig::new` (`cellular.rs`) | `AT+CFUN=1` (deadline 10,000 ms); `AT+CPIN?` up to 10 times, 1 s apart (the SIM re-initialises after the GNSS window's `AT+CFUN=0`); `AT+CEREG?` every 2000 ms for up to 180,000 ms; PDP activation wait 30,000 ms | The worst-case attach window |
| `sim7080g::timing` (`timing.rs`) | Supply settle 100 ms, PWRKEY pulse 1000 ms, `BOOT_SYNC_ATTEMPTS` 20, `AT+CPOWD=1` wait up to 5000 ms then a 1500 ms settle, `AT+SHCONN` and request timeouts 60,000 ms each | Modem boot and shutdown time |
| HTTP and JSON (`http.rs`, `json.rs`) | `MAX_HTTP_BODY_BYTES` 1024, `SAFE_BATCH_BODY_BYTES` 960, `HTTP_HEADER_LEN` 350, `SHREAD_CHUNK_BYTES` 512, `MAX_RESPONSE_SCAN_BYTES` 16 KiB, `BATCH_ENVELOPE_LEN` 64, `MAX_POINT_JSON_LEN` 195, `GUARANTEED_BATCH_FIXES` 4, `MAX_BATCH_FIXES` 11 | Request size and fixes per TLS session (§2.4, §6.2) |
| Storage (`storage`: `codec.rs`, `queue.rs`, `config_store.rs`; board `partitions.csv`) | A full fix record is 34 B, or 44 B of flash, so 92 fixes fit a 4 KiB sector and about 23,500 fit the 1 MiB `telemetry` partition. `config` is 64 KiB. `sequential-storage` 8.0.2 runs with `Cache::new_uncached()`. | Flash work at boot and per fix |
| `axp2101` (`rail.rs`, `driver.rs`) | DC3 3000 mV (`Dc3VoltageMv::SIM7080G_NOMINAL`), BLDO2 3300 mV (`LdoVoltageMv::GNSS_ANTENNA`), ALDO3 off at boot. `ControllableRail::may_disable` refuses to disable BLDO1. | Which rails can be cut during sleep |
| Board (`boards/lilygo-t-sim7080g-s3/src/main.rs`) | `CpuClock::max()`, which is 240 MHz on the ESP32-S3. The modem is powered off after every wake and `ConfigStore::save` runs after that. Until M4, the sleep between wakes is an `embassy_time` timer, not deep sleep. | The MCU draws 28.4 mA through every active phase |

### 1.5 Model scope and known limitations

- **The model assumes M4 deep sleep.** On `main`, the provisioned loop sleeps on a timer with the CPU powered, so the dev kit's sleep floor does not apply until M4 ([firmware-architecture.md](firmware-architecture.md#4-deterministic-wake-cycle-architecture-and-operating-profiles)).
- **Rev 1 profiles assume features that do not exist yet:** a `MotionDetector` port (accelerometer gating), home offload, a heartbeat record, and deferred batching. All four are open or planned ([firmware-architecture.md](firmware-architecture.md#7-extensibility-and-open-firmware-questions)).
- **Where the dev-kit MCU charge is counted.** The ESP32-S3's 28.4 mA during the modem boot, GNSS, and cellular phases is included in those phases, as the reference model does. The "MCU+Flash+Offload" share in §4.2 therefore counts only boot, flash, PMU checks, and offload scans. At 240 MHz the MCU actually accounts for 70 × 32.5 s × 28.4 mA ≈ 17.9 mAh/day, about 29 % of the dev kit's Normal at-home day.
- **Dev-kit shutdown on wakes that do not upload.** The model books the 2.5 s `AT+CPOWD=1` shutdown (129 mC) inside the cellular phase. Dev-kit wakes that power the modem for GNSS but skip cellular therefore leave it out. This understates:
  - the dev kit's batch-5 days (§3.2, §3.3) by about 2.0–2.6 mAh/day (+6 %);
  - the indoor-timeout row of §6.1 by about 1.4 mAh/day (+2 %).
- **Wake counts are rounded profile inputs.** For example, the 20 h at-home block is counted as 20 h ÷ 1800 s = 40 wakes. Applying the 300→1800 s ramp exactly gives about 42, which would add about 1.5 mAh/day (+2.5 %) to the dev kit's Normal at-home day.
- **Datasheet cross-check of the dev-kit inputs** (the tables keep the reference model's values):
  - At the datasheet's 32.9 mA for the ESP32-S3 at 240 MHz instead of 28 mA, the dev kit's Normal at-home day gains about 3.1 mAh/day (+5 %).
  - With the datasheet's 22.0 mA at 80 MHz, the 80 MHz lever in §6.1 saves about 7.0 mAh/day rather than 8.97.
  - The SIM7080G GNSS current spans 16–52 mA in its own manual. Over 70 ten-second fixes that moves the same day by −1.6 to +4.8 mAh/day (−3 % to +8 %). M4 settles both.
- **Not modeled:** A-GNSS or P-GPS assistance downloads, cellular retries inside one wake, PMIC charger and protection-circuit quiescent current, and the energy of Live-mode configuration latency. Each one makes real runtimes shorter.

## 2. Phase-by-phase energy model (aligned with `tracker_core::run_wake_cycle`)

The four platforms compared:

| Platform | Silicon | Status |
| --- | --- | --- |
| **Dev kit** | LILYGO T-SIM7080G-S3: ESP32-S3, SIM7080G (LTE-M/NB-IoT + GNSS on one RF front end), AXP2101 | The firmware target. Unmeasured; assumes M4 deep sleep. |
| **Rev 1 Path A** | nRF9151 (LTE-M + GNSS SiP) + nPM1300 + LIS2DW12 + nRF7002 (Wi-Fi scan) | Candidate. Not designed. |
| **Rev 1 Path B** | LTE Cat-1 bis module (EG800Q / EG915U / A7670SA class) behind a high-side load switch + u-blox MAX-M10S + nRF52840 + nPM1300 + LIS2DW12 | Candidate. Not designed. |
| **LoRaWAN baseline** | nRF52840 + SX1262 + MAX-M10S (+ nPM1300, LIS2DW12) | Off-grid reference only |

Phase charges are the model's inputs, rounded to 1 mC. The currents shown are rounded to 0.1 mA, so $I \times t$ reproduces each charge to within ±1 mC.

### 2.1 Deep-sleep floor

| Platform | Sleep current | Power | Charge per day | Breakdown |
| --- | --- | --- | --- | --- |
| Dev kit | **360 µA** `[Vendor ref]` | 1.33 mW | 8.64 mAh/day | LilyGO `MinimalDeepSleepExample`: DC3 and BLDO2 off, BLDO1 left on (the example never sets its voltage; this board holds 1.8 V, [hardware-modem-diagnostic.md](../docs/hardware-modem-diagnostic.md)), ALDO3 off |
| Rev 1 Path A | **15 µA** | 0.056 mW | 0.36 mAh/day | 2.7 µA nRF9151 PSM `[Datasheet]` + 2.0 µA nPM1300 quiescent with slow fuel-gauge sampling `[Datasheet/Estimate]` + 1.0 µA LIS2DW12 at 12.5 Hz in low-power mode 1, 12-bit `[Datasheet]` (low-power mode 2 draws 1.6 µA) + 1.7 µA nRF7002 `I_OFF` `[Datasheet]` + 7.6 µA board leakage margin `[Estimate]` |
| Rev 1 Path B | **38 µA** | 0.141 mW | 0.91 mAh/day | 28 µA MAX-M10S `I_BCKP` at 3.3 V `[Datasheet]` + 1.5 µA nRF52840 System ON with RTC wake and no RAM retention `[Datasheet]` (3.16 µA with all 256 KB retained) + 2.0 µA nPM1300 + 1.0 µA LIS2DW12 + 5.5 µA load switch and board `[Estimate]`. The Cat-1 bis modem is switched off. |
| LoRaWAN baseline | **35 µA** | 0.130 mW | 0.84 mAh/day | 28 µA MAX-M10S `I_BCKP` + 1.5 µA nRF52840 + 0.6 µA SX1262 sleep `[Datasheet]` + 4.9 µA for the PMIC, IMU, and board `[Estimate]` |

- **Most of the dev kit's floor is board overhead, not silicon.**
  - Bare ESP32-S3 silicon in deep sleep with RTC memory retained is about 7 µA `[Datasheet]`, and the AXP2101's own battery draw is about 40 µA typical with only its RTC LDO on `[Datasheet]`.
  - The rest of the ~360 µA is onboard leakage, DC1, and the BLDO1 level shifter, which stays powered.
  - Whether BLDO1 can be gated while DC3 is off is an **open M4 question** ([firmware-architecture.md](firmware-architecture.md#31-critical-pins-and-rails)). Today `axp2101` forbids it (`ControllableRail::may_disable`).
- **Path A fits a 20–50 µA (< 0.2 mW) rev 1 sleep budget,** well under the < 0.5 mW sleep figure in [hardware-research.md](hardware-research.md#full-system-runtime-and-operating-modes), as long as the nPM1300 fuel gauge is sampled on wake or at a slow cadence. Running Nordic's fuel-gauge algorithm every 1 s costs 8–10 µA on the host MCU (application note nAN045) `[Datasheet]`. The nPM1300 itself draws 0.8–1.1 µA with one or both bucks in auto mode.
- **Path B depends on the load switch.**
  - The 38 µA assumes a high-side switch cuts VBAT to the Cat-1 bis module.
  - Without the switch, the module's power-off leakage adds 20–55 µA (A7670SA / EG915U / EG800Q) `[Datasheet]`.
  - Keeping the module registered in DRX sleep adds about 1.4–2.0 mA `[Datasheet]`: EG915U 1.4–1.6 mA at paging cycle 128, A7670SA about 2 mA at a 0.32 s DRX. That is **34–48 mAh/day**, 4–6× the dev kit's whole sleep floor.
  - The MAX-M10S `V_BCKP` (28 µA) is what buys 1–2 s hot starts. Dropping it saves 0.67 mAh/day but returns every fix to a cold start (§2.3).

### 2.2 Boot and NOR flash (`sequential-storage`, `Cache::new_uncached()`)

**Dev kit.** From M4, every wake is a boot (`main.rs`):

1. `esp_hal::init` with `CpuClock::max()`: 240 MHz, about 28 mA at 3.3 V, which is 28.4 mA at VBAT.
2. AXP2101 bring-up, within a 500 ms timeout.
3. `RtcState` decode: 59 B plus CRC32.
4. Uncached `sequential-storage` 8.0.2 scans of `config` (64 KiB) and `telemetry` (1 MiB, 4 KiB sectors, 44 B per full fix, 92 fixes per sector, about 23,500 in total).

Where the charge goes:

- **Sector erases are negligible.** One 4 KiB erase (about 20 mA × 45 ms = 0.9 mC) amortizes over 92 fixes to about 0.01 mC per fix.
- **The boot itself dominates.** The uncached scans at 240 MHz take about **0.5 s at 30 mA, or 15.0 mC (4.17 µAh)** `[Estimate]`.
- **M4 levers:**
  - gate the on-target self-tests out of the wake path;
  - drop the clock to 80 MHz (14.2 mA at VBAT) while waiting on the modem (§6.1).

**Rev 1.** The nRF9151 resumes from PSM and the nRF52840 from System ON in about 0.05 s: **0.3 mC (0.08 µAh)** and **0.2 mC (0.06 µAh)** respectively `[Estimate]`.

### 2.3 GNSS acquisition

**Firmware gates** `[Code]` (`sim7080g/src/gnss.rs`, `tracker-core/src/config.rs`):

- Timeouts: `gnss_timeout_warm_s = 75`, `gnss_timeout_cold_s = 90`. The warm default was 45 s until the [field walk](../docs/hardware-field-walk.md) of 2026-12-21, whose fix intervals put the time to a fix after a DC3 cycle at about 33 to 48 s (estimated, not logged). Every "45 s warm timeout" charge and every indoor-timeout row in this document was computed for the old default and has not been recomputed; at 75 s the dev-kit timeout charge grows to about 5,355 mC (71.4 mA x 75 s).
- `GnssCriteria::DEFAULT` accepts a fix after **2 consecutive** qualifying reports polled at 1 Hz (`poll_interval_ms = 1000`), each with `HDOP <= 3.5`, accuracy `<= 50 m`, and `satellites_used >= 4`. The ceilings were widened from HDOP 2.5 and 25 m so that 4-satellite geometry on the bench's ceramic patch qualifies: [hardware-research.md §5](hardware-research.md#bench-hardware-and-antenna-observations-lilygo-t-sim7080g-s3), Run 5. Unless one of the two fixes is already `<= 12 m`, up to 5 more polls (`settle_polls`) look for a more accurate fix, so a fix can keep GNSS on up to 5 s longer. The phase charges in this document were not recomputed for that.
- `start_gnss` first sends `AT+CFUN=0` (cellular RF off; 425 ms and 529 ms on the bench) and then, on the first start after a modem power-on, reads `AT+CGNSXTRA` (about 2.5 s on the bench modem). Only on the stalled `+CGNSXTRA: -2` does it send `AT+CGNSCOLD` (accepted in 1107 ms on the bench), which also forces a cold start; that state survives a modem power cycle ([traced run](../docs/hardware-modem-upload-log.md)). None of these commands is in the phase charges.
- `stop_gnss` sends `AT+CGNSPWR=0` and cuts BLDO2 unconditionally, so a hung modem can never keep drawing the antenna's ~20 mA (code comment, `gnss.rs`).

**Antenna:**

- The dev kit uses an **active** antenna on BLDO2, a 3.3 V LDO, at about 20 mA `[Code comment / Estimate]`.
- The nRF9151 and MAX-M10S designs assume a **passive** antenna with the receiver's internal LNA, which avoids that 20 mA ([hardware-research.md](hardware-research.md#real-world-power-budget-factors)).

**Two dev-kit caveats:**

- **Cutting DC3 may force cold starts.** DC3 is cut on every wake, and the SIM7080G has no backup supply on this board. The receiver should therefore be assumed to lose ephemeris and almanac between wakes `[Estimate]`.
  - Neither XTRA nor A-GNSS injection is implemented in `sim7080g`. Without one of them, a wake reverts to a ~35 s cold start (**2,499 mC**) instead of a ~10 s warm start (**714 mC**).
  - The firmware still selects the *warm* timeout whenever a previous fix exists. A cold receiver therefore risks hitting that timeout (§6.1). The field walk fits that: an estimated 33 to 48 s to a fix after a DC3 cycle, against the 45 s default of the time (now 75 s), and a 245 s gap consistent with two timed-out wakes. In Live mode the board now keeps DC3 on between cycles of one boot, so the receiver can hot start there. M4 and H1 must measure TTFF right after a DC3 cycle.
- **The MCU costs as much as the receiver.** The ESP32-S3 at 240 MHz contributes 28.4 mA of the 71.4 mA GNSS-phase total, unless M4 adds light sleep or 80 MHz while polling `AT+CGNSINF`.

**GNSS phase comparison**:

| Platform (battery current) | Warm or aided fix | Cold start | 45 s warm timeout | 90 s cold timeout |
| --- | --- | --- | --- | --- |
| **Dev kit** (71.4 mA = SIM7080G 23.0 + BLDO2 20.0 + ESP32-S3 28.4) | 10 s: 714 mC (198.3 µAh) | 35 s: 2,499 mC (694.2 µAh) | 3,213 mC (892.5 µAh) | 6,426 mC (1,785.0 µAh) |
| **Rev 1 Path A**, nRF9151 (43.1 mA `[Datasheet]`) | A-GNSS / P-GPS, 6 s: 259 mC (71.9 µAh) | 35 s: 1,509 mC (419.2 µAh) | 1,940 mC (538.9 µAh) | 3,879 mC (1,077.5 µAh) |
| **Rev 1 Path B and LoRaWAN**, MAX-M10S (14.0 mA) | Hot or aided, 4 s: 56 mC (15.6 µAh) | 30 s: 420 mC (116.7 µAh) | 630 mC (175.0 µAh) | 1,260 mC (350.0 µAh) |

- **Dev-kit modem cold boot from DC3 off.** Each wake also pays 4.0 s at 51.4 mA = **206 mC (57.2 µAh)** `[Estimate]` for the modem cold boot: 100 ms DC3 settle, a 1 s PWRKEY pulse, then AT sync, with the ESP32-S3 awake throughout.
- **How the 14.0 mA MAX-M10S figure is built.** It is 12.3 mA for the MAX-M10S at VBAT plus 1.5 mA for the nRF52840 polling it, which is 13.8 mA; the model rounds that up to 14.0 mA for UART traffic.
- **Duration sources.** The Path A and Path B durations are `[Estimate]` and assume `V_BCKP` or PSM retention. The timeout columns follow directly from `[Code]`.

### 2.4 Cellular uplink: one fix per TLS session versus deferred 5-fix batching

**Code sequence on the dev kit** `[Code]` (`sim7080g/src/cellular.rs`, `http.rs`, `json.rs`, `modem.rs`):

1. **Attach:**
   - `AT+CFUN=1` (cellular RF back on after GNSS), `AT+CPIN?` (up to 10 tries, 1 s apart), `AT+CNMP=38`, `AT+CMNB=3`;
   - `AT+CEREG?` every 2 s for up to 180 s, then `AT+CSQ`;
   - `AT+CNCFG`, then `AT+CNACT=0,1`, waiting up to 30 s for the PDP context.
2. **Each request:**
   - `AT+SHDISC` to clear any stale session, the `AT+SHCONF` and `AT+CSSLCFG` settings, then `AT+SHCONN`, the TLS 1.2 connect (60 s timeout);
   - `AT+SHBOD` with the body, `POST /api/v1/telemetry/batch` (`AT+SHREQ`, method 3);
   - `AT+SHREAD` in 512 B chunks, up to 16 KiB, then `AT+SHDISC` again.

   **Every request pays a full TLS 1.2 handshake.**
3. **Detach and power-off:** `AT+SHDISC` and `AT+CNACT=0,0`; then `AT+CPOWD=1`, a wait for `NORMAL POWER DOWN`, a 1.5 s settle, and BLDO2 and DC3 off.

**What fits in one request.** A batch body is capped at `SAFE_BATCH_BODY_BYTES = 960`: a 64 B envelope plus about 170 B per full GNSS fix. That guarantees 4 worst-case fixes and fits about 5 typical ones.

**What happens at the end of a session (the RRC tail):**

- **Dev kit:** `AT+CPOWD=1` and the DC3 cut avoid a 10–20 s RRC inactivity tail. The price is a full ~10 s cold attach on the next wake.
- **Path A:** the nRF9151 stays in LTE PSM at 2.7 µA. It pays only about 2 s to resume from PSM, plus a conservative 5 s RRC tail (175 mC). AS-RAI or CP-RAI would cut that tail to about 50 mC `[Estimate]`.

**What the firmware does today.** `run_wake_cycle` flushes whenever the queue is not empty and the backoff has expired. Every wake queues one fix, so in steady state **every wake opens one TLS session for one fix**. Deferred batching (opening a session only after about 5 fixes have queued) is a candidate firmware policy, not current behavior.

| Platform | 1 fix per TLS session (current) | 5-fix batch per TLS session (hypothetical) | Cellular charge per fix, batched |
| --- | --- | --- | --- |
| **Dev kit** (modem already booted for GNSS) | **1,791 mC** (497.5 µAh), 18.5 s: attach 10.0 s at 88.3 mA = 883 + TLS 1.2, POST, `AT+SHREAD`, `AT+SHDISC` 6.0 s at 129.7 mA = 779 + `AT+CNACT=0,0`, `AT+CPOWD=1`, settle 2.5 s at 51.4 mA = 129 | **1,817 mC** (504.7 µAh): +0.2 s of UART and RF for the larger body and response | **363.4 mC**, 4.9× lower than 1 fix per session. If GNSS was skipped, add the 206 mC modem boot. |
| **Rev 1 Path A**, nRF9151 | **680 mC** (188.9 µAh), 10.5 s: PSM resume and RRC connect 2.0 s at 60 mA = 120 + TLS 1.2 and POST 3.5 s at 110 mA = 385 + RRC tail 5.0 s at 35 mA = 175 | **702 mC** (195.0 µAh) | **140.4 mC**, 4.8× lower |
| **Rev 1 Path B**, Cat-1 bis behind a load switch | **1,730 mC** (480.6 µAh), 11.0 s: cold boot and 4G attach 7.0 s at 120 mA = 840 + TLS 1.2 and POST 2.5 s at 320 mA = 800 + detach and switch off 1.5 s at 60 mA = 90 | **1,750 mC** (486.1 µAh) | **350.0 mC**, 4.9× lower |
| **LoRaWAN baseline**, SX1262 at +22 dBm, SF9 | **28 mC** (7.8 µAh), 2.2 s: one ~24 B frame (an ≈11 B binary fix plus 13 B of LoRaWAN overhead), 0.205 s of TX at 117 mA = 24 + RX1 and RX2 windows = 4 | Not applicable: one compact fix per Class A uplink, no JSON or HTTPS | 28 mC: 24× (Path A) to 64× (dev kit) below 1-fix cellular HTTPS |

All attach, TLS, and tail durations and currents are `[Estimate]`. The command sequence and timeouts are `[Code]`.

**Latency versus energy.** Deferring the upload until 4–5 fixes have queued adds up to 20–25 minutes of reporting latency in Normal mode (5 × 300 s). The same delay applies to downlink configuration, because `"config"` rides on upload responses ([firmware-architecture.md](firmware-architecture.md#22-device-to-backend-transport-https-tls-12--json-over-the-sim7080g-atsh-stack)). A deferral policy must therefore **upload immediately** in three cases:

- in Live mode;
- on a geofence exit, once one is detected on the collar or flagged by the server;
- on the first fix after a move.

### 2.5 Home offload (rev 1)

Offload means recognizing home and skipping both GNSS and cellular.

| Scan | Charge per scan | Cadence (20 h at home) | Daily charge |
| --- | --- | --- | --- |
| Passive BLE beacon scan, nRF52840, 100 ms at about 8 mA | **0.8 mC** (0.22 µAh) | 240 scans (every 5 min) | 0.05 mAh/day |
| Passive Wi-Fi BSSID scan, nRF7002, channels 1/6/11 at 2.4 GHz, about 350 ms at about 55 mA plus the wake | **20.0 mC** (5.56 µAh) | 40 scans (every 30 min, or when motion triggers one) | 0.22 mAh/day |

A full 11-channel Wi-Fi scan (about 1.2 s at about 55 mA) costs about 66 mC. All figures in this table are `[Estimate]`; the scan currents were not checked against datasheets.

**One skipped wake pays for many scans:**

| Platform | Cost of one GNSS + cellular wake | Equivalent scans |
| --- | --- | --- |
| Path A | 939 mC (0.3 + 259 + 680) | 47 Wi-Fi scans |
| Path B | 1,786 mC (0.2 + 56 + 1,730) | 2,233 BLE scans |
| Dev kit, for scale | 2,726 mC (15 + 206 + 714 + 1,791) | about 3,400 BLE scans |

## 3. Platform comparison across five daily profiles

### 3.1 Profile definitions

| Profile | Day | Wakes per day |
| --- | --- | --- |
| **1. Normal, at home** | 20 h resting at home, a 2 h walk (24 fixes at 300 s), and 2 h resting away from home | Dev kit (no IMU, no offload, GNSS stationary backoff 300→1800 s): 40 at home + 24 on the walk + 6 for the ramp while resting away = **70**. Rev 1 (IMU and offload): 26 GNSS fixes + 2 heartbeats, plus 40 Wi-Fi scans (Path A) or 240 BLE scans (Path B, LoRaWAN). |
| **2. Normal, away from home** | 4 h moving (48 fixes) and 20 h resting under the firmware's stationary backoff, with no home offload | **92** |
| **3. Live / lost pet** | `live_interval_s = 30`, 1 fix per TLS session. The period is $T = t_{\text{wake}} + 30\text{ s}$ (the sleep starts when the wake ends). | $\lfloor 86400 / T \rfloor$ |
| **4. Eco** | `eco_interval_s = 900`, with no home offload | $\lfloor 86400 / (t_{\text{wake}} + 900) \rfloor$ |
| **5. Critical survival** | At or below 10 % (`CRITICAL_SLEEP_S = 3600`). One last-gasp fix on entry, then GNSS is skipped and at most 1 upload is sent per wake. | 24 |

Each profile is run in two upload variants:

- **"1 fix/TLS":** the current firmware, one TLS session per fix.
- **"Batch 5/TLS":** hypothetical deferral, ⌈fixes / 5⌉ sessions per day plus any heartbeats.

Runtimes are on a **500 mAh cell at 85 % (425 mAh usable)** unless stated otherwise. §4.1 has every capacity.

### 3.2 Profile 1: Normal, at home

| Platform | Uploads per day | mAh/day | $P_{\text{avg}}$ | Days on 500 mAh | Days on 18650 (3000 mAh) |
| --- | --- | --- | --- | --- | --- |
| Dev kit, 1 fix/TLS (current) | 70 | **61.41** | 9.47 mW | **6.9** | 41.5 |
| Dev kit, batch 5/TLS | 14 | **33.76** | 5.20 mW | **12.6** | 75.5 |
| Rev 1 Path A, 1 fix/TLS | 28 | **7.74** | 1.19 mW | **54.9** | n/a |
| Rev 1 Path A, batch 5/TLS (2 heartbeats + 6 batches) | 8 | **4.00** | 0.62 mW | **106.2** | n/a |
| Rev 1 Path B, 1 fix/TLS | 28 | **14.82** | 2.29 mW | **28.7** | n/a |
| Rev 1 Path B, batch 5/TLS | 8 | **5.25** | 0.81 mW | **81.0** | n/a |
| LoRaWAN, 1 fix per uplink | 28 | **1.52** | 0.23 mW | **280.5** | n/a |

Path A batched (106.2 d) and LoRaWAN (280.5 d) are above 60 days, where self-discharge and aging take over (§1.1). Read them as "months", not as precise figures.

### 3.3 Profile 2: Normal, away from home (92 wakes per day)

| Platform | 1 fix/TLS (92 uploads) | Batch 5/TLS (19 uploads) |
| --- | --- | --- |
| Dev kit | 78.00 mAh/day, 12.03 mW, **5.4 d** | 41.96 mAh/day, 6.47 mW, **10.1 d** |
| Rev 1 Path A | 24.36 mAh/day, 3.76 mW, **17.4 d** | 10.69 mAh/day, 1.65 mW, **39.8 d** |
| Rev 1 Path B | 46.54 mAh/day, 7.18 mW, **9.1 d** | 11.58 mAh/day, 1.78 mW, **36.7 d** |
| LoRaWAN | 2.99 mAh/day, 0.46 mW, **142.3 d** | n/a |

**How this compares with the target in [hardware-research.md](hardware-research.md#full-system-runtime-and-operating-modes)** (2–8 mW, 1–3 weeks on 500 mAh):

- **Path A unbatched** (3.76 mW, 17.4 d) falls inside that target.
- **Path A batched** (1.65 mW, 39.8 d) beats it.
- **Batched Cat-1 bis** (1.78 mW, 36.7 d) lands in the same endurance class as batched LTE-M. Without batching, Path B is at 9.1 d, roughly half of Path A.

This is one estimate agreeing with another. Only M4 and H1 measurements can validate either.

### 3.4 Profile 3: Live / lost-pet mode (30 s, 1 fix per TLS session)

| Platform | $t_{\text{wake}}$ | $T$ | Wakes per day | mAh/day | $P_{\text{avg}}$ | Runtime |
| --- | --- | --- | --- | --- | --- | --- |
| Dev kit | 33.0 s | 63.0 s | 1,371 | **1,042.27** | 160.68 mW | **0.4 d (~10 h)** on 500 mAh; 2.4 d on an 18650 |
| Rev 1 Path A | 16.55 s | 46.55 s | 1,856 | **484.49** | 74.69 mW | **0.9 d (~21 h)** on 500 mAh; 1.8 d on 1000 mAh |
| Rev 1 Path B | 15.05 s | 45.05 s | 1,917 | **951.76** | 146.73 mW | **0.4 d (~11 h)** on 500 mAh; 0.9 d on 1000 mAh |
| LoRaWAN | 6.25 s | 36.25 s | 2,383 | **56.43** | 8.70 mW | **7.5 d** on 500 mAh |

- **Live cannot actually use the whole cell.** The firmware demotes Live to Normal at the Low tier (≤ 20 %, `effective_mode`). A Live session from full charge therefore lasts about 80 % of these figures before the collar falls back to Normal on its own.
- **Path A agrees with hardware-research.** Its ~21 h is consistent with the ~20–35 h LTE-M estimate in [hardware-research.md](hardware-research.md#full-system-runtime-and-operating-modes).
- **LoRaWAN is limited by airtime, not energy.**
  - A 24 B frame at SF9 is on air for 0.205 s per 36.25 s, about 0.57 %, which is inside the 1 % duty cycle of the EU868 sub-band.
  - At SF12 the same frame takes about 1.5 s, which forces about 148 s or more between uplinks.
  - Community networks such as The Things Network also apply a far tighter fair-use cap on airtime.

### 3.5 Profile 4: Eco mode (900 s, no home offload)

Wakes per day: dev kit 92, Path A 94, Path B 94, LoRaWAN 95.

| Platform | 1 fix/TLS | Batch 5/TLS (19 uploads) |
| --- | --- | --- |
| Dev kit | 78.00 mAh/day, 12.03 mW, **5.4 d** | 41.96 mAh/day, 6.47 mW, **10.1 d** |
| Rev 1 Path A | 24.88 mAh/day, 3.84 mW, **17.1 d** | 10.83 mAh/day, 1.67 mW, **39.2 d** |
| Rev 1 Path B | 47.54 mAh/day, 7.33 mW, **8.9 d** | 11.61 mAh/day, 1.79 mW, **36.6 d** |
| LoRaWAN | 3.06 mAh/day, 0.47 mW, **139.1 d** | n/a |

**Eco buys almost nothing over Normal when nothing else is gating GNSS.** Without home offload or an IMU, a fixed 900 s Eco day (94 wakes) costs about the same as a Normal day away from home (92 wakes). Normal's stationary backoff (300→1800 s) already stretches past 900 s during long rests. Eco pays off only for a pet that moves a lot, or once an IMU removes the resting wakes.

### 3.6 Profile 5: Critical-battery survival

The reserve is $0.10 \times C_{\text{usable}}$, which is **42.5 mAh** on 500 mAh and **255 mAh** on an 18650.

| Platform | 5a: queue drained (24 PMU wake checks, 0 GNSS, 0 uploads) | 5b: backlog pending (24 full wakes, 1 upload attempt each, 0 GNSS) |
| --- | --- | --- |
| Dev kit | 8.70 mAh/day, 1.34 mW, **4.9 d** (29.3 d on an 18650) | 22.00 mAh/day, 3.39 mW, **1.9 d** (11.6 d on an 18650) |
| Rev 1 Path A | 0.36 mAh/day, 0.06 mW, **117.4 d**: limited by self-discharge to about 49–61 d | 4.89 mAh/day, 0.75 mW, **8.7 d** |
| Rev 1 Path B | 0.91 mAh/day, 0.14 mW, **46.5 d** | 12.44 mAh/day, 1.92 mW, **3.4 d** |
| LoRaWAN | 0.84 mAh/day, 0.13 mW, **50.5 d** | 1.03 mAh/day, 0.16 mW, **41.4 d** |

- **What 5a means.** The last-gasp fix was delivered. Each hourly wake only reads the AXP2101 or nPM1300 and goes back to sleep. On the dev kit that wake is 0.3 s at 30 mA (9 mC) `[Estimate]`.
- **What 5b means.** Uploads keep failing (no coverage), or the backlog needs more than one request. Each wake boots fully and sends at most one request (`[Code]`: `max_requests = 1` in the Critical tier). On the dev kit that means the modem boot plus the 1-fix cellular session.
- **24 attempts per day is an upper bound.** A transient backoff is capped at 1800 s, below the 3600 s Critical sleep. An auth rejection backs off 3600 s ±15 %, which can stretch the period further.
- **On the dev kit the Critical tier saves little.** The 360 µA floor alone (8.64 mAh/day) drains the 42.5 mAh reserve in under 5 days.

### 3.7 Why M4 dev-kit measurements do not carry over to rev 1

The dev kit's Normal at-home day (61.41 mAh) is 7.9× Path A's (7.74 mAh) with the same upload policy. Five architectural differences compound:

1. **Sleep floor.** 360 µA versus 15–38 µA (9.5–24× higher), which is 8.64 versus 0.36–0.91 mAh/day before any wake.
2. **MCU and antenna while the radio works.**
   - The ESP32-S3 at 240 MHz polls the modem over UART at 28.4 mA through the modem boot, GNSS, and cellular phases. That is about 17.9 mAh/day, or 29 % of the day.
   - The BLDO2 active antenna adds 20 mA through every GNSS window: 70 × 10 s × 20 mA = 3.89 mAh/day.
   - On rev 1, the GNSS is integrated or self-contained with a passive antenna and an internal LNA.
3. **DC3 power cycling.** Every dev-kit wake pays a modem cold boot plus a cold attach (206 + 883 = 1,089 mC). It may also lose GNSS ephemeris (§2.3).
   - Path A instead resumes from PSM for 120 mC.
   - Path B keeps the GNSS warm on `V_BCKP`.
4. **No IMU.** Rest is detected only by taking a GNSS fix, so every resting wake powers the receiver.
5. **No home offload.** The 20 h at home cost 40 full wakes on the dev kit, against 40 Wi-Fi scans (0.22 mAh/day) on Path A.

M4 measures the dev kit to check the **model and the per-phase charges**. It does not measure rev 1 battery life. Rev 1 runtimes are recomputed by substituting the measured phases that carry over (TLS bytes, attach time, TTFF) into the rev 1 columns (§7).

## 4. Battery sizing matrix and subsystem breakdown

### 4.1 Days to cutoff by capacity

Cells: 300 mAh (cats and small dogs, 255 mAh usable), 500 mAh (medium collar, 425 mAh), 800 mAh (680 mAh), 1000 mAh (850 mAh), and an 18650 rated at 3000 mAh (2,550 mAh usable). Real 18650 cells range from about 2600 to 3500 mAh; the 18650 is a bench reference only. Critical rows use the 10 % reserve, $0.10 \times C_{\text{usable}}$.

| Platform | Profile | mAh/day | 300 mAh | 500 mAh | 800 mAh | 1000 mAh | 18650 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Dev kit | Normal at home, 1 fix/TLS | 61.41 | 4.2 | 6.9 | 11.1 | 13.8 | 41.5 |
| Dev kit | Normal at home, batch 5 | 33.76 | 7.6 | 12.6 | 20.1 | 25.2 | 75.5 |
| Dev kit | Normal away, 1 fix/TLS | 78.00 | 3.3 | 5.4 | 8.7 | 10.9 | 32.7 |
| Dev kit | Normal away, batch 5 | 41.96 | 6.1 | 10.1 | 16.2 | 20.3 | 60.8 |
| Dev kit | Eco, 1 fix/TLS | 78.00 | 3.3 | 5.4 | 8.7 | 10.9 | 32.7 |
| Dev kit | Eco, batch 5 | 41.96 | 6.1 | 10.1 | 16.2 | 20.3 | 60.8 |
| Dev kit | Live | 1,042.27 | 0.2 | 0.4 | 0.7 | 0.8 | 2.4 |
| Dev kit | Critical 5a (reserve) | 8.70 | 2.9 | 4.9 | 7.8 | 9.8 | 29.3 |
| Dev kit | Critical 5b (reserve) | 22.00 | 1.2 | 1.9 | 3.1 | 3.9 | 11.6 |
| Rev 1 Path A | Normal at home, 1 fix/TLS | 7.74 | 32.9 | 54.9 | 87.8 | 109.8 | 329.4 |
| Rev 1 Path A | Normal at home, batch 5 | 4.00 | 63.7 | 106.2 | 169.9 | 212.4 | 637.2 |
| Rev 1 Path A | Normal away, 1 fix/TLS | 24.36 | 10.5 | 17.4 | 27.9 | 34.9 | 104.7 |
| Rev 1 Path A | Normal away, batch 5 | 10.69 | 23.9 | 39.8 | 63.6 | 79.5 | 238.6 |
| Rev 1 Path A | Eco, 1 fix/TLS | 24.88 | 10.2 | 17.1 | 27.3 | 34.2 | 102.5 |
| Rev 1 Path A | Eco, batch 5 | 10.83 | 23.5 | 39.2 | 62.8 | 78.5 | 235.4 |
| Rev 1 Path A | Live | 484.49 | 0.5 | 0.9 | 1.4 | 1.8 | 5.3 |
| Rev 1 Path A | Critical 5a (reserve) | 0.36 | 70.4 | 117.4 | 187.8 | 234.8 | 704.4 |
| Rev 1 Path A | Critical 5b (reserve) | 4.89 | 5.2 | 8.7 | 13.9 | 17.4 | 52.1 |
| Rev 1 Path B | Normal at home, 1 fix/TLS | 14.82 | 17.2 | 28.7 | 45.9 | 57.3 | 172.0 |
| Rev 1 Path B | Normal at home, batch 5 | 5.25 | 48.6 | 81.0 | 129.6 | 162.0 | 486.0 |
| Rev 1 Path B | Normal away, 1 fix/TLS | 46.54 | 5.5 | 9.1 | 14.6 | 18.3 | 54.8 |
| Rev 1 Path B | Normal away, batch 5 | 11.58 | 22.0 | 36.7 | 58.7 | 73.4 | 220.2 |
| Rev 1 Path B | Eco, 1 fix/TLS | 47.54 | 5.4 | 8.9 | 14.3 | 17.9 | 53.6 |
| Rev 1 Path B | Eco, batch 5 | 11.61 | 22.0 | 36.6 | 58.6 | 73.2 | 219.7 |
| Rev 1 Path B | Live | 951.76 | 0.3 | 0.4 | 0.7 | 0.9 | 2.7 |
| Rev 1 Path B | Critical 5a (reserve) | 0.91 | 27.9 | 46.5 | 74.5 | 93.1 | 279.2 |
| Rev 1 Path B | Critical 5b (reserve) | 12.44 | 2.0 | 3.4 | 5.5 | 6.8 | 20.5 |
| LoRaWAN | Normal at home | 1.52 | 168.3 | 280.5 | 448.8 | 561.0 | 1,682.9 |
| LoRaWAN | Normal away | 2.99 | 85.4 | 142.3 | 227.7 | 284.6 | 853.9 |
| LoRaWAN | Eco | 3.06 | 83.4 | 139.1 | 222.5 | 278.1 | 834.4 |
| LoRaWAN | Live | 56.43 | 4.5 | 7.5 | 12.1 | 15.1 | 45.2 |
| LoRaWAN | Critical 5a (reserve) | 0.84 | 30.3 | 50.5 | 80.8 | 101.0 | 303.1 |
| LoRaWAN | Critical 5b (reserve) | 1.03 | 24.8 | 41.4 | 66.2 | 82.7 | 248.2 |

Values are days. Any figure above about 60 days is bounded by self-discharge and aging (§1.1).

### 4.2 Where the charge goes

Each cell gives the share of the daily charge as **Sleep % / GNSS % / Radio % / MCU+Flash+Offload %**, computed with the reference model. Radio includes the dev-kit modem boot. As explained in §1.5, the dev kit's 240 MHz MCU draw during the modem phases is counted under GNSS and Radio.

| Profile | Dev kit | Rev 1 Path A | Rev 1 Path B | LoRaWAN |
| --- | --- | --- | --- | --- |
| Normal at home, 1 fix/TLS | 13.7 / 22.6 / 63.2 / 0.5 | 4.6 / 24.2 / 68.3 / 2.9 | 6.1 / 2.7 / 90.8 / 0.4 | 55.3 / 26.7 / 14.4 / 3.6 |
| Normal at home, batch 5 | 25.2 / 41.1 / 32.8 / 0.9 | 9.0 / 46.7 / 38.7 / 5.6 | 17.3 / 7.7 / 73.9 / 1.0 | n/a |
| Normal away, 1 fix/TLS | 10.7 / 23.4 / 65.4 / 0.5 | 1.5 / 27.2 / 71.3 / 0.0 | 1.9 / 3.1 / 95.0 / 0.0 | 27.9 / 47.9 / 24.0 / 0.2 |
| Normal away, batch 5 | 20.2 / 43.5 / 35.4 / 0.9 | 3.3 / 61.9 / 34.7 / 0.1 | 7.8 / 12.4 / 79.8 / 0.0 | n/a |
| Live | 0.4 / 26.1 / 73.0 / 0.5 | 0.0 / 27.6 / 72.4 / 0.0 | 0.1 / 3.1 / 96.8 / 0.0 | 1.2 / 65.7 / 32.8 / 0.2 |
| Eco, 1 fix/TLS | 10.7 / 23.4 / 65.4 / 0.5 | 1.4 / 27.2 / 71.4 / 0.0 | 1.9 / 3.1 / 95.0 / 0.0 | 27.3 / 48.4 / 24.2 / 0.2 |
| Eco, batch 5 | 20.2 / 43.5 / 35.4 / 0.9 | 3.3 / 62.4 / 34.2 / 0.1 | 7.8 / 12.6 / 79.6 / 0.0 | n/a |
| Critical 5a | 99.3 / 0.0 / 0.0 / 0.7 | 99.4 / 0.0 / 0.0 / 0.6 | 99.9 / 0.0 / 0.0 / 0.1 | 99.8 / 0.0 / 0.0 / 0.2 |
| Critical 5b | 39.0 / 0.0 / 60.5 / 0.5 | 7.3 / 0.0 / 92.6 / 0.0 | 7.3 / 0.0 / 92.7 / 0.0 | 81.7 / 0.0 / 18.2 / 0.1 |

What the shares show:

- **The cellular session dominates every unbatched cellular Normal, Eco, and Live profile:** 63–97 % of the day.
- **Batching hands the lead to GNSS on Path A.** It cuts Radio to 34–39 %, and GNSS becomes the largest share (47–62 %).
- **Path B stays radio-bound even when batched** (74–80 %). Its cold boot, attach, and high TX current cost more than its cheap MAX-M10S fixes save.
- **On the dev kit at home, sleep is already 14–25 % of the day.** BLDO1 gating (§6.1) therefore matters on the dev kit even before deep-sleep tuning.

### 4.3 Sizing recommendations

| Cell | Who it suits | Viable radio paths | Notes |
| --- | --- | --- | --- |
| **300 mAh** | Cats, small dogs | Path A (LTE-M, Power Class 5) and LoRaWAN | Batched Path A lasts 23.9 days away from home and 63.7 at home. Path B is viable on energy alone (22.0 d batched away), but a cold 300 mAh cell cannot source a 1.5 A Cat-1 bis burst (§5). |
| **500 mAh** | Medium collar | **Path A, the best fit**; Path B only with batching | Path A: 17.4–39.8 days away and 54.9–106.2 days at home. Path B batched: 36.7 days away. Path B unbatched: 9.1 days away. |
| **800–1000 mAh** | Medium to large dogs | **Recommended for Path B** | Cat-1 bis needs the energy, and above all the margin against brownout from TX bursts: a cold 1000 mAh cell still sags to 3.22 V at 1.5 A (§5.2). |
| **18650 (2600–3500 mAh)** | Bench only, for the dev kit | Dev kit | 41.5 days at home and 32.7 days away, unbatched. Too heavy for a pet ([COMPARISONS.md](COMPARISONS.md#1-comparison-matrix)). |

## 5. Peak current, voltage sag, and brownout budget

### 5.1 TX peak currents

| Radio | TX peak at the battery | Basis and notes |
| --- | --- | --- |
| nRF9151, Power Class 5 (20 dBm) | about 200–280 mA | `[Estimate]`, a supply-sizing allowance. Nordic publishes only RRC-average currents: 90 mA for Cat-M1 at 20 dBm `[Datasheet]`. About 44 % lower peak current than Power Class 3 (280 versus 500 mA). |
| nRF9151, Power Class 3 (23 dBm) | about 290–435 mA averaged over a subframe; up to about 500 mA peak (at a 3:1 VSWR) | `[Estimate]`. The RRC average is 115–125 mA for Cat-M1 at 23 dBm `[Datasheet]`. |
| SIM7080G, Power Class 5 | about 500 mA (peak 0.5 A) | `[Datasheet]`. The hardware design manual asks for a supply that can deliver more than 500 mA. VBAT must never fall below 2.5 V. The reference circuit puts 3 × 100 µF + 1 µF + 100 nF on VBAT. Output power is 20 dBm ±2.7 dB in the manual's TX tables; SIMCom's product page says typ. 21 dBm. §5.2 uses 0.60 A, a 20 % margin. |
| Cat-1 bis (EG800Q / EG915U / A7670SA) | about 1.2–1.7 A in LTE (EG915U: 1.7 A typical, 2.5 A max) | `[Datasheet]`. A module with 2G fallback peaks at 2 A or more if it drops to GSM. Vendors ask for a supply of at least 2.0 A for LTE-only and 3.0 A with GSM (EG915U), or at least 2 A with < 300 mV droop and ≥ 300 µF (A7670 series). §5.2 and §5.3 use 1.5 A; at the EG915U's typical 1.7 A, a cold 500 mAh cell sags to 2.955 V. |
| SX1262 at +22 dBm | 118 mA (868/915 MHz, VBAT 3.3 V) | `[Datasheet]` |

### 5.2 Cell path resistance and $V_{\text{sag}}$

**Model** `[Estimate]`: $V_{\text{min}} = V_{\text{OCV}} - I_{\text{peak}} \cdot R_{\text{total}}$, where $R_{\text{total}}$ is the cell ESR plus the protection (PCM) MOSFETs plus connector and trace resistance.

**Two operating points:**

- **25 °C at 50 % SoC:** $V_{\text{OCV}} = 3.80\text{ V}$.
- **0 °C at 10 % SoC:** $V_{\text{OCV}} = 3.55\text{ V}$.

**Path resistance at those two points:**

| Cell | 25 °C, 50 % | 0 °C, 10 % |
| --- | --- | --- |
| 300 mAh | 200 mΩ | 450 mΩ |
| 500 mAh | 140 mΩ | 350 mΩ |
| 1000 mAh | 90 mΩ | 220 mΩ |
| 18650 (3000 mAh) | 45 mΩ | 110 mΩ |

These are uncompensated sags: no bulk capacitance, so they describe pulses long enough to exhaust any local capacitor.

Each cell gives the sag and the resulting minimum voltage, $V_{\text{sag}}$ → $V_{\text{min}}$:

| Load ($I_{\text{peak}}$) | 300 mAh, 25 °C | 300 mAh, 0 °C | 500 mAh, 25 °C | 500 mAh, 0 °C | 1000 mAh, 25 °C | 1000 mAh, 0 °C | 18650, 25 °C | 18650, 0 °C |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| SX1262 (0.118 A) | 23.6 mV → 3.776 V | 53.1 mV → 3.497 V | 16.5 mV → 3.783 V | 41.3 mV → 3.509 V | 10.6 mV → 3.789 V | 26.0 mV → 3.524 V | 5.3 mV → 3.795 V | 13.0 mV → 3.537 V |
| nRF9151 Power Class 5 (0.28 A) | 56 mV → 3.744 V | 126 mV → 3.424 V | 39 mV → 3.761 V | 98 mV → 3.452 V | 25 mV → 3.775 V | 62 mV → 3.488 V | 13 mV → 3.787 V | 31 mV → 3.519 V |
| nRF9151 Power Class 3 (0.50 A) | 100 mV → 3.700 V | 225 mV → 3.325 V | 70 mV → 3.730 V | 175 mV → 3.375 V | 45 mV → 3.755 V | 110 mV → 3.440 V | 22.5 mV → 3.7775 V | 55 mV → 3.495 V |
| SIM7080G (0.60 A) | 120 mV → 3.680 V | 270 mV → 3.280 V | 84 mV → 3.716 V | 210 mV → 3.340 V | 54 mV → 3.746 V | 132 mV → 3.418 V | 27 mV → 3.773 V | 66 mV → 3.484 V |
| Cat-1 bis LTE (1.50 A) | 300 mV → 3.500 V | ⛔ 675 mV → **2.875 V** | 210 mV → 3.590 V | ⚠ 525 mV → **3.025 V** | 135 mV → 3.665 V | ⚠ 330 mV → **3.220 V** | 67.5 mV → 3.7325 V | 165 mV → 3.385 V |
| 2G GSM burst (2.00 A) | 400 mV → 3.400 V | ⛔ 900 mV → **2.650 V** | 280 mV → 3.520 V | ⛔ 700 mV → **2.850 V** | 180 mV → 3.620 V | ⚠ 440 mV → **3.110 V** | 90 mV → 3.710 V | 220 mV → 3.330 V |

Brownout thresholds used for the flags:

- **⚠ below 3.3 V:** under the typical Cat-1 bis VBAT minimum.
- **⛔ below 3.0 V:** also under the MCU and nRF9151 supply floor.
- **2.5 V,** the SIM7080G's VBAT floor in its hardware design manual, is reached by no row.

Two notes on reading the table:

- **The dev kit's SIM7080G does not see VBAT directly.** It runs from DC3, a 3.0 V buck. Its margin is therefore set by the buck's dropout, not by the 2.5 V module floor.
- **No LTE-M row approaches a threshold.** Every Cat-1 bis row on a cold 300, 500, or 1000 mAh cell, and every 2G burst on a cold cell, does.

### 5.3 Bulk capacitance and PMIC design

Sizing uses the **parallel-source deficit** equations. The battery supplies whatever it can within the allowed droop, and the capacitor covers the rest:

$$I_{\text{bat,max}} = \frac{\Delta V_{\text{max}}}{R_{\text{bat}}}, \qquad I_{\text{cap}} = \max(0,\ I_{\text{burst}} - I_{\text{bat,max}}), \qquad C_{\text{min}} = \frac{I_{\text{cap}} \cdot \Delta t}{\Delta V_{\text{max}} - I_{\text{cap}} \cdot R_{\text{ESR}}}$$

The capacitor ESR is 30 mΩ in every case. All cases are at 0 °C and 10 % SoC.

| Case | $R_{\text{bat}}$ | $\Delta V_{\text{max}}$ | $I_{\text{bat,max}}$ | $I_{\text{cap}}$ | $C_{\text{min}}$ |
| --- | --- | --- | --- | --- | --- |
| LTE-M, 0.50 A for 1 ms, 300 mAh | 450 mΩ | 0.20 V | 0.44 A | 0.06 A | **280 µF** |
| LTE-M, 0.50 A for 1 ms, 500 mAh | 350 mΩ | 0.25 V | 0.71 A | 0 | The battery covers the load; 330–470 µF of decoupling is enough. |
| Cat-1 bis, 1.50 A for 1 ms, 500 mAh | 350 mΩ | 0.25 V | 0.71 A | 0.79 A | **3,470 µF** |
| Cat-1 bis, 1.50 A for 5 ms, 500 mAh | 350 mΩ | 0.25 V | 0.71 A | 0.79 A | **17,350 µF** |
| Cat-1 bis, 1.50 A for 1 ms, 1000 mAh | 220 mΩ | 0.25 V | 1.14 A | 0.36 A | **1,521 µF** |
| 2G GSM, 2.00 A for 577 µs, 500 mAh | 350 mΩ | 0.30 V | 0.86 A | 1.14 A | **2,482 µF** |
| 2G GSM, 2.00 A for 577 µs, 1000 mAh | 220 mΩ | 0.30 V | 1.36 A | 0.64 A | **1,307 µF** |

**Conclusion: capacitance alone cannot rescue Cat-1 bis on a small, cold cell.** Millifarad bulk capacitance is too large for a 25–30 mm-wide collar PCB. Path B therefore needs all of the following together:

- a low-ESR cell of at least 800–1000 mAh;
- 2G fallback disabled in the module configuration;
- a buck-boost or a supercapacitor stage, if cold operation is required.

LTE-M on Power Class 5 needs only ordinary decoupling.

### 5.4 Flash writes and erases versus TX bursts

A NOR erase or write interrupted by a brownout is exactly the case `sequential-storage`'s power-loss design exists for ([firmware-architecture.md](firmware-architecture.md#23-offline-persistence-internal-spi-nor-flash-with-sequential-storage-not-microsd)). The firmware already keeps the largest flash writes out of the TX windows `[Code]`:

- **`queue.push`:** runs in `acquire_and_queue`, after the GNSS fix and before `flush_queue`. The modem is `Idle`, and cellular is not attached yet.
- **`ConfigStore::save`:** runs in `main.rs` after `ModemSession::power_off`, with DC3 already off.
- **`queue.pop_batch`:** runs after each accepted upload, while the PDP context is still up.
  - The HTTP session is already closed (`AT+SHDISC`).
  - The modem may still be RRC-connected and transmitting signaling or TCP teardown, so a pop-triggered write or erase *can* overlap a smaller TX burst.

The backstops are:

- `sequential-storage`'s power-loss safety (6,702 simulated crash replays);
- M3's at least 20 physical power cuts during flash writes;
- M6's bench brownout test.

A Cat-1 bis driver with a separate GNSS receiver would lose the RF-exclusivity typestate. It must keep `queue.push` out of uplink windows explicitly.

## 6. Sensitivity analysis and monthly data volume

### 6.1 Adverse-condition sensitivity

All rows are on a 500 mAh cell at 85 % unless noted. The baseline is **Rev 1 Path A, Normal at home, batch 5/TLS: 4.00 mAh/day, 106.2 days.**

| Scenario | mAh/day | Days on 500 mAh | Drain versus baseline | Notes |
| --- | --- | --- | --- | --- |
| Baseline: Path A at home, batch 5 | 4.00 | 106.2 | 1.00× | |
| No deferred batching (1 fix/TLS) | 7.74 | 54.9 | **1.93×** | |
| Weak cellular signal: each upload is a 60 s attach at 80 mA plus TLS at +23 dBm (3.5 s at 120 mA) plus a 175 mC tail, 5,395 mC in all | 14.48 | 29.4 | **3.62×** | Dev kit, Normal at home with a 60 s attach (60 s at 88.3 mA + 779 + 129 = 6,206 mC per upload; the SIM7080G cannot exceed Power Class 5): 146.91 mAh/day, **2.9 d** (17.4 d on an 18650) |
| Attach timeout every time: the full 180 s `attach_timeout_ms` at 75 mA = 13,500 mC per attempt, 8 attempts | 32.49 | 13.1 | **8.12×** | In practice `BackoffPolicy::DEFAULT` (120 s → 1800 s) spaces retries out, so this row is an upper bound on a retry storm. |
| Indoor GNSS, Path A without offload (Normal away, batch 5): 44 of 92 wakes hit the 45 s warm timeout; 48 fixes in 10 uploads | 29.47 | 14.4 | 7.36× | Baseline for this row: Normal away, batch 5, 10.69 mAh/day, 39.8 d |
| As above, but the 44 failures hit the 90 s cold timeout | 53.16 | 8.0 | 13.28× | |
| Dev kit indoors: 40 of 70 wakes hit the 45 s warm timeout | 69.22 | 6.1 | n/a | 36.8 d on an 18650. Failed wakes skip cellular because the queue is empty (`run_wake_cycle`). Baseline: 61.41 mAh/day, 6.9 d. |
| Dev kit indoors: the 40 failures hit the 90 s cold timeout | 104.74 | 4.1 | n/a | 24.3 d on an 18650 |
| Dev kit, cold GNSS on every wake (35 s fix on all 70, because the DC3 cut clears ephemeris) | 95.95 | 4.4 | n/a | 26.6 d on an 18650 |
| No home offload, Path A | 10.69 → 24.36 | 39.8 → 17.4 | 2.67× → 6.09× | Home batch 5 (106.2 d) → Away batch 5 (39.8 d) → Away 1 fix/TLS (17.4 d) |
| Cold ambient (0 °C, $k_{\text{usable}} = 0.65$), Path A at home, batch 5 | 4.00 | 106.2 → **81.2** | n/a | Capacity derating, not extra drain |
| Cold ambient, Path B at home, batch 5 | 5.25 | 81.0 → **61.9** | n/a | Also brownout-limited (§5.2) |
| Dev kit M4 lever: ESP32-S3 at 80 MHz while waiting on the modem | 61.41 → 52.45 | 6.9 → **8.1** | Saves 8.97 mAh/day | 48.6 d on an 18650 (from 41.5). 14.2 mA saved × 32.5 s × 70 wakes. The datasheet's 32.9 → 22.0 mA idle figures would save about 7.0 mAh/day instead (§1.5). |
| Dev kit M4 lever, hypothetical: BLDO1 gated in sleep, 360 → 120 µA | 61.41 → 55.81 | 6.9 → **7.6** | Saves 5.61 mAh/day | 45.7 d on an 18650. Needs the `axp2101` guard change (§2.1). |

- **Signal quality is the largest single risk on Path A:** a weak cell edge costs 3.6×, and repeated attach timeouts cost up to 8.1×.
- **Home offload and batching are worth more together than either alone:** 6.1× between Away unbatched and Home batched.
- **The dev kit's GNSS state matters as much as its radio.** If cutting DC3 without XTRA, A-GNSS, or retention forces cold starts, drain rises about 56 % (61.41 → 95.95 mAh/day).

### 6.2 Annex: monthly cellular data volume

This annex gives a first-order estimate for the open assumption in [COMPARISONS.md](COMPARISONS.md#assumptions): that a SIM costs about $1–3 per month. It does not replace the measurement M3 and H1 owe.

**Bytes on the wire per `POST /api/v1/telemetry/batch`** `[Estimate]`. The firmware sends `AT+SHDISC` around every request, so each request pays a full TLS 1.2 handshake.

| Component | 1 fix | 5 fixes |
| --- | --- | --- |
| TCP/IP handshake, teardown, and ACKs | 420 B | 420 B |
| TLS 1.2 full handshake (hello, certificate chain, key exchange). The range is 3.5–5.5 KB, depending on ECDSA or RSA certificates. | 4,000 B | 4,000 B |
| HTTP request headers plus TLS record and TCP framing | 500 B | 500 B |
| Request JSON body (`json.rs`): 64 B envelope plus about 170 B per full fix | 234 B | 918 B (≤ 960 B) |
| HTTP response: about 300 B of headers, the echoed rows, geofence status, alerts, and `"config"` | ~1,000 B | ~2,200 B |
| **Total, full TLS handshake** | **6,154 B** (~6.2 KB); telemetry JSON is only **3.8 %** of it | **8,038 B** (~8.0 KB); telemetry JSON is **11.4 %**, about **1.61 KB per fix** |
| Total with TLS 1.2 session resumption (abbreviated handshake, about 3,000 B less) | 3,154 B | 5,038 B |

For comparison, CoAP over DTLS with a CBOR body would need about 0.4 KB per request (see the transport alternatives in [firmware-architecture.md](firmware-architecture.md#22-device-to-backend-transport-https-tls-12--json-over-the-sim7080g-atsh-stack)).

**Monthly volume** over 30 days, with 1 MB = 10^6 B. Wake counts match §3, and per-session carrier rounding is not modeled.

| Profile | Requests per day | KB per day | MB per month |
| --- | --- | --- | --- |
| Normal at home, rev 1 (26 fixes + 2 heartbeats), 1 fix/TLS | 28 | 172.3 | **5.17** |
| Normal at home, rev 1 (2 heartbeats + 6 batches of 5) | 8 | 60.5 | **1.82** (1.10 with TLS resumption) |
| Normal at home, dev kit (70 wakes), 1 fix/TLS | 70 | 430.8 | **12.92** |
| Normal away (92 wakes), 1 fix/TLS | 92 | 566.2 | **16.99** (8.71 with TLS resumption) |
| Normal away (92 wakes), batch 5/TLS | 19 | 152.7 | **4.58** (2.87 with TLS resumption) |
| Eco (900 s, 94 wakes), 1 fix/TLS | 94 | 578.5 | **17.35** |
| Eco (900 s, 94 wakes), batch 5/TLS | 19 | 152.7 | **4.58** |
| Live (30 s), dev kit | 1,371 | 8,437.1 | **8.44 MB/day** (253.11 MB/month, hypothetical) |
| Live (30 s), rev 1 Path A | 1,856 | 11,421.8 | **11.42 MB/day** (342.65 MB/month) |
| Live (30 s), rev 1 Path B | 1,917 | 11,797.2 | **11.80 MB/day** (353.92 MB/month) |
| Critical, queue drained | 0 | 0.0 | **0** |
| Critical, hourly retry | 24 | 147.7 | **4.43** |

**What this means for the ~$1–3/month SIM in [COMPARISONS.md](COMPARISONS.md#2-three-year-total-cost-of-ownership):**

- **Home offload plus batching** brings the volume to about 1.8 MB/month at home, which fits budget IoT plans. For example, 1NCE's 500 MB / 10-year lifetime plan amortizes to about 4.2 MB/month; those plan terms were not re-checked for this document.
- **A batched day away from home** (4.58 MB/month) slightly exceeds that amortized rate, unless TLS session resumption is added (2.87 MB/month).
- **Unbatched Away or Eco days** (~17 MB/month) need a plan of at least 20–50 MB/month.
- **A Live rescue day** uses about 11 MB per 24 hours. Plans should be sized for occasional Live days, not for Live as a steady state.

Measured bytes per request (§7) replace every figure in this annex.

## 7. Bench-measurement bridge for M4 and H1 (`docs/BENCHMARKS.md`)

Each row names a measured quantity, the model parameter it replaces, the current estimate, and the milestone that measures it. The substitution rule says whether the measurement also carries to the rev 1 columns.

**Default method:** a logging power profiler at the **battery terminals** (Nordic PPK2, Qoitech Otii Arc, or Joulescope) sampling at **≥ 10 kHz** to resolve TX bursts. Add an oscilloscope on VBAT for $V_{\text{sag}}$. Record the firmware commit, the SIM and operator, and the location class with every row ([ROADMAP.md](../ROADMAP.md), H1).

| Measured quantity | Model parameter it replaces | Current estimate | Method | Milestone | Substitution rule |
| --- | --- | --- | --- | --- | --- |
| `I_sleep`, dev kit with BLDO1 on | `i_sleep_ua` (dev kit) | 360 µA `[Vendor ref]` | Profiler averaged over at least 60 s of deep sleep | M4 | Replaces §2.1; recompute every dev-kit row |
| `I_sleep_bldo1_off` | `i_sleep_ua` (dev kit, experiment) | 120 µA (hypothetical) | Same, after a deliberate change to the `axp2101` BLDO1 guard | M4 | Adopt only if UART bring-up still passes after wake |
| `I_psm`: SIM7080G registered in LTE PSM with DC3 left on (and an nRF9151 DK, if available) | `i_sleep_ua` for a PSM variant of the dev-kit cycle; `i_sleep_ua` (Path A) | No dev-kit estimate (the firmware cuts DC3); Path A uses the nRF9151's 2.7 µA `[Datasheet]` | Profiler over at least one full PSM period, including tracking-area-update wake-ups | H1 | Decides whether keeping the modem in PSM (no cold boot or attach per wake) beats DC3 cycling; an nRF9151 measurement replaces Path A's 2.7 µA |
| `Q_boot_flash` at 240 MHz and 80 MHz | `q_boot_mc`, `t_boot_s` | 15.0 mC, 0.5 s | Integrate from the reset edge to the first AT command | M4 | Replaces §2.2; feeds the 80 MHz lever in §6.1 |
| `Q_modem_boot` (DC3 on, PWRKEY, AT sync) | `q_modem_boot_mc`, `t_modem_boot_s` | 206 mC, 4.0 s | Integrate from DC3 enable to the first `OK` after configuration | M4 (timing also M3) | Dev kit only |
| `Q_gnss_warm`, `Q_gnss_cold`, and `TTFF_warm`, `TTFF_cold`, `TTFF_agnss` | `q_gnss_warm_mc`, `q_gnss_cold_mc`, `t_gnss_*` | 714 / 2,499 mC; 10 / 35 s | At least 30 fixes per condition (open sky, urban canyon, indoors near a window), plus TTFF right after a DC3 cycle | H1 (energy in M4) | Median for the profiles, p90 for §6.1. TTFF carries to rev 1 only as a sanity check. |
| `Q_lte_attach` and `t_attach` (LTE-M or NB-IoT versus Cat-1 bis, target region) | `q_cell_attach_mc` | 883 mC (10 s) on the dev kit; 120 mC (Path A); 840 mC (Path B) | Integrate from `AT+CEREG?` polling until PDP is active; record RSRP and RSRQ | H1 | `t_attach` carries to rev 1 and scales the Path A and Path B rows |
| `Q_tls_post_1fix`, `Q_tls_post_5fix` (including `AT+SHREAD` and `AT+SHDISC`) | `q_cell_tls_post_mc`, `q_cell_batch5_mc` | 779 / 805 mC on the dev kit | Integrate from `AT+SHCONN` to the final `AT+SHDISC` `OK` | M4 | Fixes the measured batching ratio (§2.4) |
| `Q_rrc_tail` and power-off (PSM versus `AT+CPOWD=1`) | `q_cell_shutdown_mc` | 129 mC on the dev kit; 175 mC (Path A) | Integrate from `AT+CNACT=0,0` until the current returns to the floor | M4, H1 | Also measure the shutdown on GNSS-only wakes (§1.5) |
| `V_sag_tx`, `I_peak_tx` at 50 % and 10 % SoC, room temperature and cold | §5.2 resistances and peaks | §5.1 and §5.2 tables | Oscilloscope on VBAT at the module pin; profiler for the peak | M4 (dev kit), H1 (Cat-1 bis kit) | Replaces the §5.2 sag figures and re-sizes §5.3 |
| `bytes_per_post_1fix`, `bytes_per_post_5fix` | `B1`, `B5` (§6.2) | 6,154 / 8,038 B | Carrier CDR or SIM portal counters over at least 100 requests, or a packet capture on a test APN | M3 hardware half, H1 | Replaces the §6.2 annex and the [COMPARISONS.md](COMPARISONS.md#assumptions) assumption |
| Average current in Normal, Live, and Eco | Checks $Q_{\text{day}}$ end to end | §3 profiles | Profiler over at least 24 h per mode | M4 | Any gap above about 15 % between the summed phases and the measured average means a phase is missing |

**Replacement procedure:**

1. Publish each measured row in `docs/BENCHMARKS.md` with its method.
2. Substitute the measured values into the §1.3 equations. The model structure does not change.
3. Recompute §3, §4, and §6.2. Publish the new tables next to these estimates, together with the difference.

As [COMPARISONS.md](COMPARISONS.md#53-publication-commitments) commits, **measurements win over targets**: when a measurement misses an estimate here, the estimate is revised and the measurement is not tuned away.

## Sources

- In-repo, on `main` at `9379c1d`:
  - [`firmware/crates/tracker-core/`](../firmware/crates/tracker-core/): `config.rs`, `policy.rs`, `battery.rs`, `backoff.rs`, `rtc_state.rs`, `cycle.rs`;
  - [`firmware/crates/sim7080g/`](../firmware/crates/sim7080g/): `gnss.rs`, `cellular.rs`, `http.rs`, `json.rs`, `modem.rs`, `session.rs`;
  - [`firmware/crates/axp2101/`](../firmware/crates/axp2101/) and [`firmware/crates/storage/`](../firmware/crates/storage/): `codec.rs`, `queue.rs`, `config_store.rs`;
  - [`firmware/boards/lilygo-t-sim7080g-s3/`](../firmware/boards/lilygo-t-sim7080g-s3/): `src/main.rs`, `partitions.csv`;
  - [hardware-research.md](hardware-research.md), [firmware-architecture.md](firmware-architecture.md), [COMPARISONS.md](COMPARISONS.md), [ROADMAP.md](../ROADMAP.md).
- External datasheets and vendor references. The figures this document relies on were spot-checked against these sources on 2026-12-15. Where a model input differs from the datasheet, the text says so.
  - LILYGO T-SIM7080G repository (README "DeepSleep Current", `examples/MinimalDeepSleepExample`): <https://github.com/Xinyuan-LilyGO/LilyGo-T-SIM7080G>
  - Espressif ESP32-S3 Series Datasheet v2.2 (Tables 5-9 and 5-10): <https://www.espressif.com/sites/default/files/documentation/esp32-s3_datasheet_en.pdf>
  - X-Powers AXP2101 Datasheet V1.4 (Table 5-5), in the XPowersLib repository: <https://github.com/lewisxhe/XPowersLib/blob/master/datasheet/AXP2101_Datasheet_V1.4_en.pdf>
  - SIMCom SIM7080G product page: <https://www.simcom.com/product/SIM7080G.html>. The SIM7080G Hardware Design manual V1.04 (supply, current, and TX-power tables) is behind a SIMCom login; the copy consulted is the Chinese edition in the LILYGO repository's `datasheet/` folder.
  - Nordic Semiconductor product specifications on docs.nordicsemi.com: nRF9151 (current consumption and LTE TX tables), nPM1300 (system electrical specification), nRF52840 (sleep and radio current), nRF7002 (electrical specification, Table 2).
  - Nordic Semiconductor nPM1300 fuel-gauge application note nAN045: <https://www.nordicsemi.com/-/media/Images/Products/PMICs/nPM1300/nan_045.pdf>
  - Quectel EG915U Series QuecOpen Hardware Design V1.0: <https://python.quectel.com/en/wp-content/uploads/sites/2/2024/11/Quectel_EG915U_Series_QuecOpen_Hardware_Design_V1.0.pdf>
  - Quectel EG800Q Series LTE Standard Specification V1.6: <https://quectel.com/content/uploads/2024/03/Quectel_EG800Q_Series_LTE_Standard_Specification_V1.6.pdf>
  - SIMCom A7670 series Hardware Design V1.06. SIMCom's own copy requires a login; the copy consulted is a mirror in the LILYGO-T-A76XX repository.
  - u-blox MAX-M10S Data Sheet, UBX-20035208 R08 (Tables 2, 15, and 17): <https://content.u-blox.com/sites/default/files/MAX-M10S_DataSheet_UBX-20035208.pdf>
  - STMicroelectronics LIS2DW12 Datasheet DS11811 Rev 9 (Tables 4, 10, and 11): <https://www.st.com/resource/en/datasheet/lis2dw12.pdf>
  - Semtech SX1262 product page, which links datasheet Rev 2.2 (Tables 3-5 and 3-6): <https://www.semtech.com/products/wireless-rf/lora-connect/sx1262>
- The reference arithmetic model (`power_budget_model.py`) that every table here was checked against is kept outside the repository. M4 should commit an equivalent script next to `docs/BENCHMARKS.md`.
