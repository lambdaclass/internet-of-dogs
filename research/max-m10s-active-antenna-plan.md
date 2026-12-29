# MAX-M10S and Active Antenna Bench Plan

A five-day bench plan that compares a dedicated u-blox MAX-M10S receiver and an external active antenna with the GNSS built into the LILYGO T-SIM7080G-S3. It covers which breakout to buy, how to configure the RF path, how to wire it to a PC and to the dev kit, what to measure each day, and which H2 decision each result feeds.

> **Status:** `[Proposed]`. No step of this plan has been run, and no MAX-M10S has been connected to this project's hardware. A separate SIM7080G pilot on 2026-12-29 compared the stock patch with the active antenna ([§6](#6-recording-results)). Every expected value is a datasheet figure or an estimate, never a result. Repository statements were read at `781db2f`; external sources were checked on 2026-12-28 (see [Sources](#sources)).
>
> **Provenance tags:**
>
> - **`[Bench]`**: observed on the physical LILYGO T-SIM7080G-S3 and logged in this repository.
> - **`[Code]`**: read from the current tree.
> - **`[Datasheet]`**: a component datasheet, integration manual, interface description or board schematic.
> - **`[Vendor claim]`**: a board maker's own statement, not reproduced here.
> - **`[Estimate]`**: an unmeasured engineering assumption, or arithmetic on top of one.
> - **`[Proposed]`**: a step, threshold or design element that does not exist yet.
>
> **Related documents:**
>
> - [hybrid-positioning.md](hybrid-positioning.md#43-dedicated-receiver-or-integrated-gnss): the datasheet comparison of both receivers, and [Experiment C](hybrid-positioning.md#experiment-c-gnss-antenna-ab-test-at-0-90-and-180), which this plan extends.
> - [hardware-research.md](hardware-research.md#bench-hardware-and-antenna-observations-lilygo-t-sim7080g-s3): the bench GNSS runs and the XTRA failure.
> - [power-budget.md](power-budget.md#23-gnss-acquisition): the GNSS energy model that these measurements would correct.
> - [ROADMAP.md](../ROADMAP.md): milestones H1 (bench validation) and H2 (PCB rev 1).

## Summary

- **Buy:** one SparkFun `GPS-18037` breakout, a U.FL-to-SMA pigtail for the LILYGO, and a 3.3 V USB-UART adapter. The `1575.42 MHz`, 3–5 V SMA active antenna is already on hand.
- **Three comparisons, one variable each:** the same receiver with two antennas, two receivers with the same antenna, and one receiver with two LNA settings.
- **Most likely gain:** hot starts and assistance, not cold-start sensitivity. Both receivers have about the same cold-start sensitivity `[Datasheet]`.
- **Four traps that would spoil the data:**
  - A hardware-type `UBX-CFG-RST` erases the LNA setting under test ([§3.1](#31-internal-lna-mode)).
  - The SIM7080G does not report C/N0, so C/N0 cannot compare the two receivers ([§5.1](#51-metrics-and-how-to-compare-them)).
  - The default MAX-M10S configuration does not track GLONASS, and the LILYGO does ([§3.3](#33-antenna-bandwidth-and-signal-selection)).
  - A UART line left connected can feed the receiver while its supply is "off" ([Day 4](#day-4-v_bckp-hot-starts-and-assistnow)).
- **Limit:** five days give a screening result. A figure counts towards H1 only at 30 or more starts per condition.

## 1. Scope and motivation

### 1.1 Why test a second receiver

The dev kit's GNSS works outdoors, but it has limits that no firmware change has removed:

| Limit of the integrated GNSS (`1951B17SIM7080`) | Basis |
| --- | --- |
| GPS plus one more constellation at most; the driver uses GPS + GLONASS | `[Bench]`, `[Code]` |
| XTRA assistance unusable: `+CGNSXTRA: -2`, and `AT+CGNSXTRA=1` refused | `[Bench]` |
| `DC3` is cut for every deep sleep, so each such wake starts cold: an estimated 33–48 s to an accepted fix on the [field walk](../docs/hardware-field-walk.md#finding-1-the-45-s-warm-gnss-timeout-is-too-short-after-a-deep-sleep) | `[Bench]`, inferred |
| Shares one RF front end with LTE, so a fix and an upload cannot overlap | `[Bench]`, `[Code]` |
| Tracking sensitivity of -159 dBm, against -167 dBm for the MAX-M10S (u-blox's figure, with a good external LNA) | `[Datasheet]` |

The MAX-M10S addresses each of these on paper: up to four constellations, AssistNow assistance, a backup supply pin, its own RF path, and better tracking sensitivity. It is also the receiver assumed in rev 1 Path B ([power-budget.md §2](power-budget.md#2-phase-by-phase-energy-model-aligned-with-tracker_corerun_wake_cycle)). This plan checks whether the paper advantage survives a real antenna, a tilt, and a body.

### 1.2 Questions

1. **Antenna:** how much does an external active antenna improve the *existing* LILYGO receiver?
2. **Receiver:** with the *same* antenna, how much better is the MAX-M10S?
3. **Restart:** how fast does the MAX-M10S recover after its main supply is cut, with and without assistance data?
4. **Bandwidth (optional):** does a full-band L1 antenna (1559–1606 MHz) beat the narrow `1575.42 MHz` one?

### 1.3 What this plan cannot show

- **It does not test the rev 1 antenna.** Rev 1 assumes a *passive* antenna on the MAX-M10S's integrated LNA ([power-budget.md §2.3](power-budget.md#23-gnss-acquisition)). An active puck with a cable is a reference for what good reception looks like, not a collar part.
- **It does not test the nRF9151,** which is the other rev 1 GNSS candidate (Path A).
- **It does not choose the radio.** ROADMAP H1 bases LTE-M versus Cat-1 bis on attach measurements that are not part of this plan.

## 2. Candidate hardware

### 2.1 Recommended: SparkFun `GPS-18037`

SparkFun GNSS Receiver Breakout, MAX-M10S (Qwiic). USD 45.95 on 2026-12-28.

| Feature | Detail | Basis |
| --- | --- | --- |
| Antenna connector | Onboard SMA jack, so an SMA-male active antenna needs no pigtail | `[Datasheet]` (schematic v1.0) |
| Antenna bias | `VCC_RF` (pin 14) feeds `RF_IN` through resistor `R14` and ferrite bead `FB2`, with shunt capacitor `C1` and ESD diode `D10`. `VCC_RF` is `VCC - 0.1 V`, so about 3.2 V from a 3.3 V supply | `[Datasheet]` |
| DC block | None on the board, and none needed: `RF_IN` has one built in | `[Datasheet]` |
| Backup supply | Rechargeable MS621FE cell on `V_BCKP`, charged from 3.3 V through a diode and 3.3 kΩ | `[Datasheet]` (schematic), `[Vendor claim]` (cell type) |
| Interfaces | 3.3 V UART and I2C (address `0x42`, two Qwiic connectors). No SPI | `[Vendor claim]` |
| Current measurement | `MEAS` jumper, in series with the supply pin of the 6-pin serial header **only**. It measures nothing when the board is powered from Qwiic or the other headers | `[Datasheet]` (schematic) |

**How long the backup lasts is not settled.** SparkFun's product page says orbit data stays alive for up to five hours. Its hookup guide says both "up to two weeks" and that hot starts last four hours `[Vendor claim]`. The figures may describe different things: the cell can keep the clock running for longer than the orbit data stays usable. u-blox gives ephemeris a validity of up to 4 hours for hot starts `[Datasheet]`, so plan on **4 hours**, whatever the cell can do.

### 2.2 Alternatives

| Board | Antenna connector | Notes |
| --- | --- | --- |
| **Mikroe GNSS MAX Click** (`MAX-M10S`) | **SMA**, with a bias network of 10 Ω and 27 nH from `VCC_RF` `[Datasheet]` (schematic v100) | Electrically a close equivalent of `GPS-18037`. mikroBUS form factor. Its backup cell has no charging circuit in the schematic. SparkFun no longer sells it |
| **Mikroe GNSS MAX 4 Click** (`MAX-M10M`) | **SMA**, with the same bias network `[Datasheet]` (schematic v100) | A different module. Its LNA defaults were not checked, so the settings of §3 may not apply |
| **Generic MAX-M10S breakouts** | U.FL or SMA, depending on the seller | Do not assume active-antenna support. With the board powered and **no antenna attached**, measure the center pin to ground: about 3.2–3.3 V means the bias is populated, and 0 V means it is not |
| **NEO-M8N / NEO-M8Q** (previous generation) | Depends on the board | Bench fallback only, if no M10 board can be bought. See below |

> **Pigtail.** The SMA boards above need no adapter. The **LILYGO** does: its GNSS connector is U.FL, so testing the SMA antenna on it takes a U.FL (IPEX MHF1) to SMA-female pigtail. A generic breakout with U.FL needs the same one.

**On the M8 fallback.** Its disadvantage is power, not sensitivity. The NEO-M8N draws 32 mA acquiring and 30 mA tracking with GPS + GLONASS, or 25 mA and 23 mA with GPS only, at 3 V. The MAX-M10S draws 13.8 mA and 11.8 mA in its default configuration (`VCC` plus `V_IO`, also at 3 V). The NEO-M8N/Q datasheet lists the same -167 dBm tracking and -148 dBm cold-start sensitivity as the MAX-M10S `[Datasheet]`. An M8 can therefore answer the antenna questions, but its current figures say nothing about rev 1. The MAX-M8Q's own datasheet was not checked.

### 2.3 Not a candidate: SIM808

A SIM808 board (2G GSM/GPRS plus GPS) is **not** a path for the collar:

- **Network.** It is 2G only, and 2G networks are being retired in many countries. No official switch-off date for Argentina was found for this document.
- **Supply current.** SIMCom asks for a supply of up to 2 A in transmit bursts, and warns that the module may shut down below 3.0 V `[Datasheet]`. In the [power-budget.md §5.2](power-budget.md#5-peak-current-voltage-sag-and-brownout-budget) model, a 2 A GSM burst takes a cold 500 mAh cell down to 2.85 V.
- **Security.** The backend link needs TLS 1.2 with certificate verification. SIM808 support for that was not verified, and should be treated as missing until shown.
- **Firmware.** `sim7080g` drives the SIM7080G's own data and HTTPS commands `[Code]`. A SIM808 would need another driver, for a radio with no future.

At most, a SIM808 board already in a drawer is a spare GPS or a source of an SMA antenna.

### 2.4 Shopping and preparation list

- [ ] SparkFun `GPS-18037`, with header pins to solder.
- [ ] `1575.42 MHz`, 3–5 V SMA-male active antenna (on hand). **Find its gain, bandwidth, noise figure and current draw.** §3 depends on them.
- [ ] U.FL (IPEX MHF1) to SMA-female pigtail for the LILYGO.
- [ ] USB-UART adapter with **3.3 V logic**, and a 3.3 V supply that can deliver at least 200 mA. The module alone can draw 100 mA at start-up `[Datasheet]`, and some adapters' 3.3 V pins cannot supply that.
- [ ] Multimeter; water-filled neck phantom; a jig that holds 0° and 90°.
- [ ] u-center 2 or another UBX logger on the PC.
- [ ] AssistNow credentials for Day 4 (account terms and price not checked).
- [ ] *(Optional)* full-band L1 active antenna, 1559–1606 MHz.
- [ ] *(Optional)* power profiler (Nordic PPK2 or similar).

## 3. RF path and active antenna

### 3.1 Internal LNA mode

The MAX-M10S has **two** amplifiers in series: an LNA and SAW filter integrated in the module, and a second LNA inside the M10 receiver chip. `CFG-HW-RF_LNA_MODE` controls only the second one. `BYPASS` does not remove the first `[Datasheet]`.

| Mode (`CFG-HW-RF_LNA_MODE`, key `0x20a30057`) | Value | External gain allowed at `RF_IN` | u-blox guidance `[Datasheet]` |
| --- | --- | --- | --- |
| `NORMAL` | 0 | Not specified | Not recommended for the MAX-M10S |
| `LOWGAIN` (module default) | 1 | Up to 30 dB | Default, for sensitivity and interference immunity |
| `BYPASS` | 2 | 10–40 dB, 25 dB typical | Recommended from 10–15 dB of total external gain, to improve immunity. Also saves a little power |

"External gain" is the antenna's LNA gain minus the cable loss. The two ranges overlap between 10 and 30 dB, which is where many active antennas fall `[Estimate]`. There, both modes are in specification, and Day 2 decides between them. Above 30 dB, `LOWGAIN` is out of specification, with a risk of overdriving the receiver, and only `BYPASS` is valid.

**How to change it without losing it:**

1. Send `UBX-CFG-VALSET` for `CFG-HW-RF_LNA_MODE`, to the RAM **and** BBR layers.
2. Send `UBX-CFG-RST` with `resetMode = 0x01` (controlled software reset). The mode is applied at start-up, not when it is written.
3. Read it back from the RAM layer with `UBX-CFG-VALGET`, and log the answer.

> **Trap: the wrong reset type undoes the test.** Reset modes `0x00` and `0x04` (hardware resets) and the `RESET_N` pin clear the BBR, and the LNA setting with it `[Datasheet]`. A "cold start" sent that way silently returns the receiver to `LOWGAIN`, and the A/B test compares `LOWGAIN` with itself. Use `navBbrMask = 0xFFFF` (cold start) with `resetMode = 0x01`, and verify the mode after **every** start.

> **Never write the OTP memory.** The integration manual also gives a string that sets `BYPASS` permanently. It cannot be reverted `[Datasheet]`. This plan uses RAM and BBR only.

### 3.2 Bias voltage and the DC-short hazard

Both boards put DC on the antenna connector:

| | LILYGO GNSS U.FL | `GPS-18037` SMA |
| --- | --- | --- |
| Source | `BLDO2`, 3.3 V, through 10 Ω and 47 nH | `VCC_RF`, about 3.2 V, through `R14` and `FB2` |
| When it is on | Only while GNSS runs; the firmware switches it `[Code]` | **Whenever the board has power** `[Datasheet]` |
| Limit | About 330 mA into a short ([hybrid-positioning.md §4.2](hybrid-positioning.md#42-hazard-the-gnss-connector-carries-33-v)) | `VCC_RF`: 50 mA operating, 250 mA absolute maximum `[Datasheet]` |

- **Measure every antenna before connecting it:** resistance from center pin to shield, unpowered, in both polarities. An active antenna does not read as a short. If it reads below about 100 Ω `[Proposed]`, do not connect it without an inline DC block.
- **A short can damage the MAX-M10S.** The schematic does not give the value of `R14`. With the 10 Ω that u-blox recommends and Mikroe uses, a short would draw about 320 mA, above the 250 mA absolute maximum.
- **Connect and disconnect antennas with the board unpowered.**
- **Bias margin is thin.** The antenna on hand is rated from 3 V. After the series resistor, a 10–20 mA antenna sees about 3.0–3.2 V on either board `[Estimate]`. Day 1 measures it under load.

### 3.3 Antenna bandwidth and signal selection

| Signal | Center frequency | Through a narrow `1575.42 MHz` antenna `[Estimate]` |
| --- | --- | --- |
| GPS L1 C/A, Galileo E1, BeiDou B1C | 1575.42 MHz | In band |
| BeiDou B1I | 1561.098 MHz | 14 MHz low: may be attenuated |
| GLONASS L1OF | 1598.1–1605.4 MHz | 23–30 MHz high: probably attenuated |

The label alone does not show how narrow the antenna is, because some "1575.42 MHz" parts pass the whole L1 band. Day 2 measures it through the C/N0 of each constellation.

**This matters because the receivers track different signals by default:**

- **LILYGO:** GPS + GLONASS. If the antenna blocks GLONASS, this receiver is left with GPS only, and looks worse because of the antenna.
- **MAX-M10S:** GPS + Galileo + BeiDou **B1I**, with **no GLONASS** `[Datasheet]`. B1I cannot run together with GLONASS or B1C.

**Signal set for this plan** `[Proposed]`: GPS + Galileo + GLONASS + BeiDou **B1C**, the only four-constellation set the module supports. It includes everything the LILYGO tracks, and only GLONASS lies off `1575.42 MHz`. Set it with the `CFG-SIGNAL-*` keys (RAM and BBR), and wait for the acknowledgement plus 0.5 s, because the change restarts the GNSS subsystem `[Datasheet]`. It is not the lowest-power set, and cyclic power-save tracking does not support B1C, so rev 1 may choose differently.

## 4. Wiring

### 4.1 To a PC (Days 1–4)

| `GPS-18037` | USB-UART adapter |
| --- | --- |
| `3.3V` | 3.3 V supply. **Never 5 V:** the absolute maximum on `VCC` is 3.6 V `[Datasheet]` |
| `GND` | `GND` |
| `TXO` | `RX` |
| `RXI` | `TX`, at 3.3 V logic. A 5 V TTL adapter exceeds the pin limit |

- **Baud rate.** u-blox sets the MAX-M10S to **9600** `[Datasheet]`. SparkFun's guide says 38400, which is the firmware's generic default. Try 9600 first.
- **Raise it to 115200** (`CFG-UART1-BAUDRATE`, RAM and BBR) before logging. At 9600 baud, about 960 bytes per second, the messages below do not fit at 1 Hz with many satellites in view, and the receiver drops output.
- **Identify the unit:** poll `UBX-MON-VER` and record the firmware version. The current documents describe ROM SPG 5.10; older boards may carry 5.00.

| Message | Used for |
| --- | --- |
| `UBX-NAV-PVT` | Fix type, position, `hAcc`, satellites used, UTC |
| `UBX-NAV-STATUS` | `ttff`, the receiver's own time to first fix, in milliseconds since start-up |
| `UBX-NAV-DOP` | HDOP (`NAV-PVT` has only PDOP) |
| `UBX-NAV-SAT`, `UBX-NAV-SIG` | C/N0 per satellite and per signal |
| `UBX-MON-RF` | RF and antenna status |
| `UBX-CFG-VALSET`, `UBX-CFG-VALGET`, `UBX-CFG-RST` | Configuration, read-back, and commanded starts |
| `UBX-MGA-*` | Assistance data (Day 4) |

### 4.2 To the LILYGO T-SIM7080G-S3 (Day 5)

**Pins that are taken:**

| GPIO | Use | Basis |
| --- | --- | --- |
| 0 | User (BOOT) button, strapping pin | `[Code]` [`board.rs`](../firmware/boards/lilygo-t-sim7080g-s3/src/board.rs) |
| 3, 4, 5, 41, 42 | SIM7080G: RI, UART RX and TX, PWRKEY, DTR | `[Code]` `board.rs` |
| 6, 7, 15 | AXP2101: IRQ, SCL, SDA | `[Code]` `board.rs` |
| 19, 20 | Native USB: flashing and log console | `[Code]` `board.rs` |
| 26–37 | Flash and octal PSRAM | `[Code]` `board.rs` |
| 38, 39, 40 | microSD | `[Code]` `board.rs` |
| 43, 44 | UART0 (`TXD`, `RXD`). Not listed in `board.rs` | `[Datasheet]` (LILYGO schematic) |

**Pins to use.** They belong to the camera connector, and are free when no camera is fitted. None is a strapping pin. The header positions are from LILYGO's schematic V1.0 (sheet 2); **check them against the silkscreen and with a multimeter**, because board revisions can differ.

| Function | LILYGO GPIO | Header position | `GPS-18037` |
| --- | --- | --- | --- |
| UART RX | **14** (`CAM_D2`) | P2 pin 3 | `TXO` |
| UART TX | **18** (`CAM_RESET`) | P2 pin 12 | `RXI` |
| I2C SDA *(alternative)* | **13** (`CAM_D6`) | P2 pin 4 | `SDA` |
| I2C SCL *(alternative)* | **21** (`CAM_D5`) | P1 pin 14 | `SCL` |
| 3.3 V (`DC1`) | n/a | P1 pins 1–2, or P2 pin 16 | `3.3V` |
| Ground | n/a | P1 pin 15, or P2 pins 2 and 15 | `GND` |

> **Two header pins can destroy the receiver.** P2 pin 1 is `DC5`, an adjustable rail, and P1 pin 16 is `VSYS`, which follows the USB or battery voltage. Neither is a regulated 3.3 V supply. They sit at the ends of the headers, where a 3.3 V pin is expected.

- **Prefer UART.** `UART1` drives the modem, and nothing in the firmware uses `UART2` `[Code]`. The I2C option needs pull-ups: close the breakout's I2C jumper (2.2 kΩ).
- **GPIO 13 and 21 have another candidate.** [firmware-architecture.md §3.1](firmware-architecture.md#31-critical-pins-and-rails) earmarks them for an external accelerometer. Using 14 and 18 here leaves them free.
- **The firmware cannot switch this receiver off.** Header 3.3 V is `DC1`, the ESP32-S3's own supply, which `ControllableRail` deliberately cannot name `[Code]`. The MAX-M10S stays powered through deep sleep. `UBX-RXM-PMREQ` puts the module in software standby at about 46 µA `[Datasheet]`, but on this breakout the antenna bias has no switch, so **the active antenna keeps drawing current** `[Datasheet]` (schematic).

## 5. Five-day plan

All steps and thresholds in this section are `[Proposed]`. Decision rules are fixed here, before any data exists.

### 5.1 Metrics and how to compare them

| Metric | MAX-M10S | LILYGO (SIM7080G) | Comparable? |
| --- | --- | --- | --- |
| Fix rate within 75 s | From the log | From the log | **Yes** |
| TTFF, raw | `NAV-STATUS.ttff` | Time from `AT+CGNSPWR=1` to the first fix | Yes, within the LILYGO's 2 s poll |
| TTFF, accepted | Second of 2 consecutive reports passing the gates below | The same gates | **Yes. This is the main figure** |
| Position error | Distance to the reference point | The same reference point | **Yes** |
| Reported accuracy | `hAcc` | HPA | **No.** Each is the vendor's own estimate, on its own definition. Report both, but do not rank by them |
| HDOP | `NAV-DOP.hDOP` | `+CGNSINF` | Yes, with different constellations |
| Satellites | Used (`numSV`) and in view | **In view only:** the "used" field is always empty `[Bench]` | In view only |
| C/N0 | Per satellite and signal | **Not reported.** This modem's 18-field `+CGNSINF` has no C/N0 field `[Bench]` | **No.** Use it only between MAX-M10S runs |

- **Gates.** Apply the firmware's `GnssCriteria::DEFAULT` limits to both logs: HDOP of 3.5 or less, accuracy of 50 m or less, and at least 4 satellites `[Code]`. Count satellites **in view** for both, because the LILYGO reports nothing else. Sample the MAX-M10S log every 2 s, to match the `bench-modem-test` poll.
- **Reference point.** Average at least one hour of MAX-M10S positions under open sky at a marked spot. State that the reference comes from one of the receivers under test.
- **Timeout.** Stop at 90 s, as in Experiment C. A start without a fix counts as a failure in the fix rate. It is never dropped from the TTFF statistics without saying so.

### Day 1: hardware and electrical checks

1. **Antennas, unpowered:** measure the resistance from center pin to shield on each antenna and on the pigtail (§3.2).
2. **`GPS-18037`, no antenna:** power it at 3.3 V and measure the SMA center pin. Expect about 3.2 V. 0 V means the bias path is open.
3. **LILYGO, no antenna:** measure the U.FL center pin while GNSS is on (the 120 s window of `bench-modem-test`). Expect about 3.3 V. Probe a pigtail's SMA end, not the U.FL itself.
4. **Under load:** connect the active antenna to each board, and measure the bias voltage and the antenna current. Below 3.0 V, the antenna is out of its rating: record it.
5. **Strain relief:** tape or glue the pigtail to the LILYGO. U.FL connectors are typically rated for only about 30 matings `[Estimate]`, so change antennas at the SMA end wherever possible.
6. **First contact:** read `UBX-MON-VER`, set 115200 baud and the signal set of §3.3, and confirm one outdoor fix.
7. **Leave the board powered overnight** to charge the backup cell for Day 4. It charges through 3.3 kΩ, so it is slow.

**Go / no-go:** no short, bias present on both boards, and one fix from the MAX-M10S.

### Day 2: PC baseline and LNA mode

1. **Bandwidth check.** With a clear sky, log `NAV-SIG` (C/N0) and `NAV-SAT` (elevation) for 15 minutes. Compare the median C/N0 of GLONASS with that of GPS, for satellites above 30° elevation. Record whether the antenna passes GLONASS.
2. **LNA A/B.** Run 10 cold starts in `LOWGAIN` and 10 in `BYPASS`, **alternating** (A, B, A, B, ...), so both modes see the same sky. Use the reset sequence of §3.1, and verify the mode after each start.
3. After each fix, keep logging for 60 s, to compare the C/N0 of the same satellites in consecutive runs.
4. If a profiler is available, record the current at `MEAS` in both modes. The figure includes the power LED, the antenna, and the backup cell's charging.

**Decision:**

- **Antenna gain above 30 dB:** use `BYPASS`, whatever the result. `LOWGAIN` is out of specification.
- **Median C/N0 in `BYPASS` within 1 dB of `LOWGAIN`, or better:** use `BYPASS` from here on, as u-blox recommends.
- **`BYPASS` worse by more than 1 dB:** keep `LOWGAIN`, and suspect low antenna gain or cable loss.
- **TTFF does not decide.** Ten starts per mode cannot separate a difference of a few seconds from noise.

### Day 3: side by side with the LILYGO

| Configuration | Receiver | Antenna | Compare with | Isolates |
| --- | --- | --- | --- | --- |
| **1** | LILYGO | Stock 18×18 mm patch | n/a | Today's baseline |
| **2** | LILYGO | `1575.42 MHz` active, through the pigtail | 1 | The **antenna** |
| **3** | MAX-M10S | `1575.42 MHz` active | 2 | The **receiver** |
| **4** *(optional)* | MAX-M10S | Full-band L1 active | 3 | The antenna **bandwidth** |

**Placements:** (a) open sky, 0°, facing up; (b) open sky, 90°, against the water-filled phantom; (c) indoors on a window sill, facing up. The 180° case stays in Experiment C.

**Procedure:**

1. Use one marked spot per placement, and the same ground plane under the antenna in every configuration.
2. **Rotate the configurations in blocks of 5 starts** (1, 2, 3, then 3, 2, 1). Satellite geometry changes by the hour, so one configuration per half-day would measure the sky.
3. Take at least **10 cold starts per cell:** 90 starts for configurations 1–3. Extend to 30 on later days for any cell that will be quoted.
4. **MAX-M10S:** cold starts through `UBX-CFG-RST`, as on Day 2.
5. **LILYGO:** build with `bench-modem-test`. It makes **one** GNSS attempt per boot, after the LTE test, so each start needs a reset and takes a few minutes. It sends `AT+CGNSCOLD` only when the modem reports `+CGNSXTRA: -2` `[Code]`; check the log, and discard any start that was not cold. A bench feature that repeats cold starts would save hours, but does not exist yet.
6. Do not run the two receivers at the same time within a metre of each other while the LILYGO's LTE is on.

**Reading the result:**

- **2 beats 1:** the antenna is the main limit, and the dev kit can improve without a new receiver.
- **3 beats 2:** the receiver adds something of its own.
- **3 equals 2 on cold starts:** expected, since the cold-start sensitivities are about equal. The case for the MAX-M10S then rests on Day 4.
- **Threshold:** Experiment C's rule, a difference of at least 25 percentage points in fix rate at 90°, **at 30 starts per cell**. With 10 starts, treat such a gap as a reason to extend the cell, not as a result.

### Day 4: V_BCKP hot starts and AssistNow

**Part A: supply cuts with `V_BCKP` alive.**

1. Track under open sky for at least 5 minutes after the fix, so the receiver collects ephemeris.
2. Cut the supply for 5 minutes, 30 minutes, and 2 hours. Suggested counts: 6, 4, and 2 cuts, about 6.5 hours in all.
3. **Disconnect the UART lines too.** With `V_IO` off, the host must not drive the receiver's pins `[Datasheet]`. A connected `TX` line can feed current into the module, and the "cut" is then not a cut. Unplugging a USB adapter that also powers the board does both at once.
4. Restore power, and record `NAV-STATUS.ttff` and the accepted TTFF. Check with `VALGET` that the BBR settings survived. If they did not, the backup supply failed, and the run was a cold start.

**Expectation:** 1 s for a commanded hot start at -130 dBm `[Datasheet]`. 1–3 s is a reasonable bench target `[Estimate]`. For comparison, the LILYGO's one measured *warm* cycle took 25.4 s to its first qualifying fix ([field walk, finding 2](../docs/hardware-field-walk.md#finding-2-live-mode-reported-every-71-to-86-s-not-every-30-s)) `[Bench]`.

**Part B: AssistNow.**

1. Download **AssistNow Live Orbits** data on the PC. It replaces the legacy AssistNow Online service `[Datasheet]`.
2. Command a cold start, then send the `UBX-MGA-*` messages **immediately**, in the order received: time first, then ephemeris, almanac, and auxiliary data. Enable `CFG-NAVSPG-ACKAIDING`, and log each `UBX-MGA-ACK`.
3. Alternate 10 assisted and 10 unassisted cold starts.
4. Record the size of the download, which a collar would pay for over LTE, and the time to send it over the UART.

**Expectation:** 1 s with AssistNow Online data `[Datasheet]`, plus transfer time. This is the speed-up that XTRA never delivered on `1951B17SIM7080`.

**Decision:** the MAX-M10S's restart advantage counts as confirmed if the accepted TTFF is 5 s or less in every 5- and 30-minute cut, and the assisted median is 10 s or less.

### Day 5: ESP32-S3 integration and the H2 record

**Prerequisite: firmware that does not exist yet.** The repository has no UBX parser and no u-blox driver `[Code]`. Day 5 needs a bench feature that opens `UART2` on GPIO 14 and 18, reads `UBX-NAV-PVT`, and stores the fixes for later reading. If it is not ready, carry the MAX-M10S on a laptop for the same walk. That keeps the comparison, but proves nothing about integration.

1. Wire the receiver as in §4.2, and check 3.3 V at the breakout before connecting the data lines.
2. On the bench, confirm that the LILYGO still boots, registers and uploads with the receiver attached. Look for a drop in C/N0 during LTE transmission.
3. Walk the route of the [field walk](../docs/hardware-field-walk.md) on battery, with both receivers logging. Fix the position of both antennas on the rig, and record it.
4. Compare the number of fixes, the longest gap, the time to the first fix after going indoors, and the distance between simultaneous fixes. There is no reference track, so that distance shows disagreement, not error.
5. **Do not quote the battery drop as a rev 1 figure.** The breakout's LED, the always-on antenna, and the lack of a supply switch all inflate it.

**H2 record.** Write down what the data supports:

| Decision | What this plan contributes | What it still needs |
| --- | --- | --- |
| **Cat-1 bis + MAX-M10S (Path B) or nRF9151 (Path A)** | Measured TTFF, hot start and assistance figures for the MAX-M10S side | The H1 attach comparison, and nRF9151 GNSS measurements. **This plan alone cannot decide it** |
| **Narrow `1575.42 MHz` or full-band L1 antenna** | Day 2 GLONASS C/N0, and configuration 4 if it was run | A collar-sized part of the chosen type |
| **Patch or orientation-tolerant antenna** | The 90° loss of the stock patch and of the active antenna | Experiment C, including 180°, and a **passive** antenna on the MAX-M10S |

## 6. Recording results

- Results go to [docs/BENCHMARKS.md](../docs/BENCHMARKS.md).
- **The SIM7080G baseline there is a pilot.** On 2026-12-29 the LILYGO ran the stock patch (0° and 90°) and the external active patch (0°, 90° in free space, and 90° against a torso): the antennas of configurations 1 and 2 of [Day 3](#day-3-side-by-side-with-the-lilygo). See the [results](../docs/BENCHMARKS.md#gnss-antenna-pilot-2026-12-29-experiment-c).
- **It does not replace Day 1 or Day 3.** It has 3 cold starts per configuration, and 1 for the stock patch at 90°, run in blocks instead of a rotation. It measured no DC resistance or bias voltage, used no phantom, and logged the raw TTFF only. Run configurations 1 and 2 again next to configuration 3.
- **Every row records** what [ROADMAP.md](../ROADMAP.md) H1 asks for: firmware commit, instrument, sample rate, SIM and operator, location class, and date. Add the MAX-M10S firmware version, LNA mode, signal set, antenna model, placement, and number of starts.
- **Publish every run,** including failures and any case where the LILYGO wins.
- **Redact** as in the [field walk](../docs/hardware-field-walk.md#privacy-redactions): no coordinates, route, or place names. Raw `.ubx` and NMEA logs contain exact positions, so they stay out of the repository. So does the AssistNow token.
- **Feed the energy model:** measured `TTFF_warm`, `TTFF_cold` and `TTFF_agnss` belong in the bridge table of [power-budget.md §7](power-budget.md#7-bench-measurement-bridge-for-m4-and-h1-docsbenchmarksmd). Path B currently assumes 4 s hot or aided, and 30 s cold.

## 7. Open questions

1. **The antenna on hand:** gain, bandwidth, noise figure, and current are unknown. Without the gain, the choice of LNA mode rests on Day 2 alone.
2. **The value of `R14`** on `GPS-18037`, which sets the short-circuit current.
3. **AssistNow terms:** price, limits, and whether data may be fetched once by our backend and passed on to many collars.
4. **Bench firmware:** who writes the cold-start loop for the LILYGO (Day 3) and the `UART2` logger (Day 5)?
5. **The rev 1 case:** a MAX-M10S with a small *passive* antenna on a collar-sized ground plane is the configuration that matters most, and needs its own test.

## Sources

- **In this repository:** [hardware-research.md](hardware-research.md), [hybrid-positioning.md](hybrid-positioning.md), [power-budget.md](power-budget.md), [firmware-architecture.md](firmware-architecture.md), [hardware-field-walk.md](../docs/hardware-field-walk.md), [hardware-modem-quirks.md](../docs/hardware-modem-quirks.md), [`board.rs`](../firmware/boards/lilygo-t-sim7080g-s3/src/board.rs), [`modem_diag.rs`](../firmware/boards/lilygo-t-sim7080g-s3/src/modem_diag.rs), and [`gnss.rs`](../firmware/crates/sim7080g/src/gnss.rs).
- **u-blox:**
  - MAX-M10S Integration Manual, UBX-20053088 R05 (§2.1.2 and §4.3.1 LNA modes, §2.1.3 signals, §3.4 resets, §3.6.3 backup modes, §3.12 AssistNow, §4.1 supplies, §4.3.4 antenna supply): <https://content.u-blox.com/sites/default/files/MAX-M10S_IntegrationManual_UBX-20053088.pdf>
  - MAX-M10S Data Sheet, UBX-20035208 R08 (Tables 2, 4, 5, 12, 13, 15, 17 and 20): <https://content.u-blox.com/sites/default/files/MAX-M10S_DataSheet_UBX-20035208.pdf>
  - M10 SPG 5.10 Interface Description, UBX-21035062 R03 (`UBX-CFG-RST`, `UBX-NAV-*`, `UBX-MGA-*`, configuration keys): <https://content.u-blox.com/sites/default/files/u-blox-M10-SPG-5.10_InterfaceDescription_UBX-21035062.pdf>
  - NEO-M8 Data Sheet, UBX-15031086 R14: <https://content.u-blox.com/sites/default/files/NEO-M8-FW3_DataSheet_UBX-15031086.pdf>
- **Breakouts:**
  - SparkFun `GPS-18037` product page: <https://www.sparkfun.com/sparkfun-gnss-receiver-breakout-max-m10s-qwiic.html>; hookup guide: <https://docs.sparkfun.com/SparkFun_u-blox_MAX-M10S/>; schematic v1.0: <https://cdn.sparkfun.com/assets/f/3/f/b/4/SparkFun_u-blox_GNSS_MAX-M10S_Schematic_v10.pdf>
  - Mikroe GNSS MAX Click schematic v100: <https://cdn.sparkfun.com/assets/6/a/e/9/d/Schematic-20611-MIKROE_GNSS_MAX_Click.PDF>; GNSS MAX 4 Click schematic v100: <https://download.mikroe.com/documents/add-on-boards/click/gnss-max-4-click/gnss-max-4-click-schematic.pdf>
- **Dev kit:** LILYGO T-SIM7080G schematic V1.0 (sheets 1, 2 and 4) and README pin tables: <https://github.com/Xinyuan-LilyGO/LilyGo-T-SIM7080G>
- **SIM808:** SIMCom SIM808 Hardware Design V1.00 (power supply section): <https://elecrow.com/wiki/image/8/8a/SIM808_Hardware_Design_V1.00.pdf>
