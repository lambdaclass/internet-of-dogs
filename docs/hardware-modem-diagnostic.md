# Live modem diagnostic on a physical LILYGO T-SIM7080G-S3: AXP2101 readback, LTE-M attach, PDP context, GNSS start

This file records the first run of the `bench-modem-test` firmware build
on the physical LILYGO T-SIM7080G-S3 used in
[hardware-bringup-boot-log.md](hardware-bringup-boot-log.md) and
[hardware-bench-tests.md](hardware-bench-tests.md). It is the first time
`pet-tracker` firmware read raw AXP2101 registers back, powered the real
SIM7080G, and exchanged AT commands with it on a live network.

The `bench-modem-test` cargo feature
([firmware/README.md](../firmware/README.md#bench-features-unprovisioned-builds),
`src/modem_diag.rs`) runs one live diagnostic per boot, then stays in bench
mode:

- the eight AXP2101 registers that `init_t_sim7080g_s3` configures, read
  back raw and decoded and checked against the expected bring-up state;
- SIM7080G power-on, SIM, LTE-M registration, and a PDP context with the
  provisioned APN;
- cellular RF switched off, then the GNSS engine;
- a graceful modem power-off and a second register readback.

The run backs parts of three M3 acceptance criteria in
[ROADMAP.md](../ROADMAP.md): the AXP2101 register readback, the SIM7080G
half of "first real GNSS fix + cellular `201` upload", and the AT timing
comparison with `SimModem`. It does not complete M3. See
[What this run did not verify](#what-this-run-did-not-verify).

The readback caught a wrong assumption in the firmware. The `axp2101` crate
expected BLDO1, the level-shifter rail, at 3300 mV. Real silicon holds it at
1800 mV (`0x96 = 0x0d`). This branch fixes that; see
[The BLDO1 finding](#the-bldo1-finding-1800-mv-not-3300-mv).

The captured log at the end is serial output from the `espflash` monitor.
It is verbatim except for the privacy redactions and the one uncaptured
stretch listed before it. Everything outside the `text` blocks is
commentary.

## Provenance

| Item | Value |
| --- | --- |
| Date | `2026-12-18` UTC (`2026-12-17` local time, UTC-3). The monitor's own timestamps start at `2026-12-18T03:47:10Z` |
| Firmware source | Working tree of branch `feat/bench-modem-diag` on top of `1ce51b9` (`main` at the time), with `bench-modem-test` (`src/modem_diag.rs`) and `axp2101::readback` uncommitted. This build **predates the `BLDO1 = 1800 mV` fix** made later on the same branch. That is why both readbacks in the capture end with `baseline FAIL: expected BLDO1 = 3300 mV` |
| Build | `cargo build --release --locked --features bench-modem-test` inside the build image below, run from `firmware/boards/lilygo-t-sim7080g-s3` with `firmware/` bind-mounted at `/work`, followed by `espflash save-image` for the fit check. `build-esp32s3.sh` was not used because it builds no cargo features |
| Provisioning | Read from flash (`[from flash]` in the log): device `00000000-0000-0000-0000-000000000001`; backend `http://192.0.2.1:8080`, an address from the `192.0.2.0/24` documentation range (the diagnostic makes no HTTP request); APN `internet.gprs.unifon.com.ar`. The firmware redacts the token itself (`<redacted, 68 chars>`) |
| Target hardware | The board from the earlier logs: `ESP32-S3` chip revision `v0.2`, 16 MB SPI flash in DIO mode at 40 MHz, a real `AXP2101` PMU (chip id `0x4a`), MAC `28:84:85:39:8f:bc`. The modem reported `SIMCOM_SIM7080` (`AT+CGMM`) at firmware revision `1951B17SIM7080` (`AT+CGMR`) |
| Radio setup | LTE and GNSS antennas connected; a consumer **Movistar Argentina** SIM; indoors |
| Power | USB-C only, no battery connected (`battery voltage ADC: no battery`) |
| Build image | `espressif/idf-rust:esp32s3_1.95.0.0@sha256:ee04f9c2bd68543b73ffcccb34c44c328fcadaa2ce3eaf99c17b06671372793a` |
| `rustc` | `1.95.0-nightly (95e5bda86 2026-04-15) (1.95.0.0)` |
| `espflash` in the build container | `4.4.0` (used for the `espflash save-image` fit check) |
| `espflash` on the host (macOS) | `4.7.0` (used to flash and monitor; as in the earlier logs, it also writes its bundled ESP-IDF `v6.1-829-g9a97f6c54ec` 2nd-stage bootloader) |
| Flashed ELF | `bench-modem-test.elf`: `10,125,304 bytes`, SHA-256 `87e26acc23b06a4da55c53fb8b41a0b50970040f95d08adb5542e4bdee91af7a` |
| App image | `bench-modem-test.app.bin`: `751,024 / 3,145,728 bytes` (`23.87%` of `app0`), SHA-256 `592ed80cfd87aff2afe203dcae8fa3952535392f5b3a84cea1132c70c175508d`. `espflash` printed the same size while flashing |

The sizes and hashes come from the build report written next to the
artifacts (`firmware/target/esp32s3-bench/build-report.txt`, not
committed).

To reproduce, provision the board with an APN first (the provisioning
console or build-time variables, see
[firmware/README.md](../firmware/README.md)). Without an APN, the PDP step
uses the network-assigned one. Then:

```sh
# inside the build image, from firmware/boards/lilygo-t-sim7080g-s3
cargo build --release --locked --features bench-modem-test
# on the host, from firmware/boards/lilygo-t-sim7080g-s3
espflash flash --monitor --chip esp32s3 <path to the ELF built above>
```

## The BLDO1 finding: 1800 mV, not 3300 mV

- **What the firmware assumed.** Before this run, the `axp2101` crate
  treated BLDO1, the rail for the ESP32-S3 <-> SIM7080G UART level shifter,
  as a 3.3 V rail.
  - `LdoVoltageMv::LEVEL_SHIFTER` was 3300 mV, documented as "the ESP32-S3
    I/O voltage".
  - `set_ldo_voltage` refused every other BLDO1 voltage.
  - `SimPmu` started with `0x96 = 0x1C` (3300 mV).
  - The new readback baseline expected `BLDO1 = 3300 mV`.
  - `firmware/README.md`, `research/firmware-architecture.md`, and
    `research/power-budget.md` said 3.3 V as well.
- **What the silicon holds.** Both readbacks show
  `Bldo1Voltage[0x96]=0x0d`. LDO code 13 decodes to
  `500 + 13 x 100 = 1800 mV`. The same value was read after bring-up and
  again after the modem session.
- **Where 1800 mV comes from.** No firmware in this project writes `0x96`.
  - `init_t_sim7080g_s3` only sets BLDO1's enable bit (bit 4 of `0x90`).
  - Nothing in the board crate calls `set_ldo_voltage`.
  - The LILYGO reference examples checked (`MinimalDeepSleepExample`,
    `MinimalModemGPSExample`, `AllFunction`) do not set BLDO1's voltage
    either. `MinimalDeepSleepExample` only calls `enableBLDO1()` and
    `disableBLDO1()`, and the vendor README gives no BLDO1 voltage.

  So 1800 mV is the value the PMU itself holds on this board.
- **Why 1.8 V fits.** The SIM7080G's UART is a 1.8 V interface, so a 1.8 V
  BLDO1 matches the modem side of the level shifter. The ESP32-S3 side runs
  at 3.3 V. This project has not checked the board schematic. The
  conclusion rests on three things: the readback, the modem's 1.8 V I/O,
  and the UART working at this setting (every AT command in the capture was
  answered).
- **Why it was safe until now, and why the old guard was wrong.** The
  bring-up never rewrites BLDO1's voltage, so the rail stayed at 1800 mV
  and the modem worked. The old guard was still backwards. It would have
  refused 1800 mV, the correct value. And if any code had ever applied
  `LdoVoltageMv::LEVEL_SHIFTER` to BLDO1, the guard would have let 3300 mV
  through to the modem side of the shifter.
- **The fix, on this branch.**
  - `LdoVoltageMv::LEVEL_SHIFTER` is 1800 mV.
    `ControllableRail::check_ldo_voltage` accepts only 1800 mV for BLDO1
    and refuses 3300 mV (or any other voltage) with
    `RailError::Protected(Bldo1)`, before any I2C traffic.
  - `BringupReadback::baseline_checks` expects `BLDO1 = 1800 mV`.
  - `SimPmu` starts with `0x96 = 0x0D`.
  - A unit test (`real_t_sim7080g_s3_readback_matches_the_baseline`) pins
    the eight values read from this board and requires them to pass every
    baseline check.
  - The documents above are corrected.

  The board has not been re-run with the fixed image, so
  `bring-up baseline PASS` has not been seen on silicon yet.

## AXP2101 register readback

Both readbacks are byte-for-byte identical: the one after
`init_t_sim7080g_s3` (before the modem was powered) and the one after the
modem was powered off at the end. The modem session (DC3 on and off, BLDO2
on and off) therefore left the PMU in its bring-up state.

| Register | Raw | Decoded | Expected after `init_t_sim7080g_s3` |
| --- | --- | --- | --- |
| `AdcChannelCtrl` `0x30` | `0x01` | VBAT ADC on (bit 0); TS ADC off (bit 1 clear) | TS measurement disabled, VBAT ADC on: matches |
| `TsPinCtrl` `0x50` | `0x10` | bits 4:0 = `0x10`: TS pin in external-input mode | matches |
| `DcdcEnable` `0x80` | `0x19` | DC1 on (bit 0); DC3 off (bit 2). Bits 3 and 4 are also set; the firmware never changes them | DC1 unchanged and on, DC3 off: matches |
| `Dc3Voltage` `0x84` | `0x66` | code 102: 3000 mV | DC3 preset to 3000 mV: matches |
| `LdoEnable0` `0x90` | `0x13` | BLDO1 on (bit 4); ALDO3 off (bit 2); BLDO2 off (bit 5). Bits 0 and 1 (ALDO1 and ALDO2 in this layout) are also on; the firmware does not control them | BLDO1 on, BLDO2 and ALDO3 off: matches |
| `Aldo3Voltage` `0x94` | `0x1c` | code 28: 3300 mV (rail off) | not written by the bring-up, not part of the baseline |
| `Bldo1Voltage` `0x96` | `0x0d` | code 13: **1800 mV** | the pre-fix build expected 3300 mV (the one failed check); the fixed baseline expects 1800 mV: matches |
| `Bldo2Voltage` `0x97` | `0x1c` | code 28: 3300 mV | GNSS antenna preset to 3300 mV: matches |

- **One failed check per readback.** The diagnostic logs one
  `baseline FAIL: expected <check>` line for every check that does not
  hold. Each readback in the capture has exactly one such line, so the
  other ten checks held: DC1 on, BLDO1 on, DC3 off, DC3 = 3000 mV, BLDO2
  off, BLDO2 = 3300 mV, ALDO3 off, TS ADC off, TS pin in external-input
  mode, VBAT ADC on. The failed check was the wrong 3300 mV expectation
  for BLDO1.
- **DC1.** Bit 0 of `0x80` is set in both readbacks. The readback is a
  plain read of each register, and the `axp2101` crate cannot address DC1's
  voltage register (`0x82`) or change DC1's enable bit.
- **Live rail switching.** Between the two readbacks, the diagnostic read
  back each rail it switched:
  - `DC3 readback: enabled` after DC3 was switched on;
  - `BLDO2 readback: enabled` after BLDO2 was switched on for GNSS;
  - `BLDO2 readback: disabled` after BLDO2 was switched off.

## What this run verified on physical silicon

- **AXP2101 readback.** The eight bring-up registers above were read from
  the real PMU before and after the modem session. Every expected value
  matched except the wrong BLDO1 expectation, and the readback exposed that
  mistake.
- **SIM7080G power-on.** The diagnostic switched DC3 on (preset 3000 mV,
  read back enabled). Two warm `AT` probes went unanswered, as expected with
  the modem off. It then pulsed PWRKEY with the production driver's timing
  (`ModemConfig::DEFAULT`: 100 ms released, then 1000 ms asserted). `AT`
  answered `OK` on the 4th probe after the pulse: 2,183 ms after the PWRKEY
  release, 4,631 ms after DC3 on.
- **AT exchange and identity.** The modem answered `ATE0`, `AT+CMEE=2`,
  `AT+CGMM` (`SIMCOM_SIM7080`) and `AT+CGMR` (`Revision:1951B17SIM7080`).
  `AT+GSN`, `AT+CCID` and `AT+CIMI` were never sent, so no IMEI, ICCID or
  IMSI appears.
- **SIM.** The consumer Movistar Argentina SIM answered `+CPIN: READY` on
  the first of five attempts.
- **Late boot messages.** After `AT` was already answering, the modem kept
  sending boot messages. A `+CFUN: 1` landed inside the response to
  `AT+CBANDCFG?`, and `+CPIN: READY` and `SMS Ready` arrived between
  registration polls 1 and 2.
- **LTE Cat-M1 registration.** The diagnostic selected LTE only
  (`AT+CNMP=38`) and Cat-M plus NB-IoT (`AT+CMNB=3`). `AT+CBANDCFG?` lists
  band 28 for Cat-M.
  - Polls 1 to 13 (t = 0 to 36 s) reported `+CEREG: 2,2` (searching).
  - `+CSQ` stayed `99,99` (unknown) through poll 12 and read `31,99` from
    poll 13.
  - A `+CEREG: 1,...` URC then arrived, and poll 14 read `+CEREG: 2,1`
    (Home). The diagnostic logged `REGISTERED (1 (Home)) after 36618 ms`.
  - Serving cell from `+CPSI`: `LTE CAT-M1`, network `722-07`,
    `EUTRAN-BAND28` (700 MHz), EARFCN `9260`. Signal: RSRQ `-15`, RSRP
    `-101`, RSSI `-72`, SNR `11`. `+CSQ: 31` is the top of the CSQ scale
    (-51 dBm or more), so RSRP is the more informative figure.
  - `+COPS: 0,0,"AR - Movistar",7`.
  - The network sent its time zone (`DST: 0`, `*PSUTTZ: ...,"-12",0`, that
    is UTC-3 in quarter hours).
- **PDP data context.** The SIM's network APN (`AT+CGNAPN`) is
  `WAP.GPRS.UNIFON.COM.AR`. The context was configured with the
  provisioned APN `internet.gprs.unifon.com.ar` instead.
  - Activation: `AT+CNCFG=0,1,"internet.gprs.unifon.com.ar"` (10 ms), then
    `AT+CNACT=0,1` (`OK` in 14 ms). `+APP PDP: 0,ACTIVE` arrived 369 ms
    after the command.
  - `AT+CNACT?` reported context 0 active with a carrier-assigned private
    address, redacted below.
  - Release: `AT+CNACT=0,0` (`OK` in 9 ms), then `+APP PDP: 0,DEACTIVE`
    after 128 ms.
  - The diagnostic's `DATA PATH UP` line means only that the context was
    active and held an address. No DNS, TCP, TLS, or HTTP traffic was
    sent.
- **RF handover before GNSS.** `AT+CNACT?` confirmed every context closed.
  `AT+CFUN=0` took 529 ms; its response included `+CPIN: NOT READY`, and a
  `+CEREG: 0` URC followed. `AT+CFUN?` then read `+CFUN: 0`. Only then did
  the diagnostic start GNSS: the SIM7080G has one RF front end.
- **GNSS engine.** BLDO2 (GNSS antenna, preset 3300 mV) was switched on
  and read back enabled. `AT+CGNSPWR=1` answered `OK` in 3 ms.
  `AT+CGNSINF` was polled every 2 s for 120 s.
  - At t = 0 s the engine was not yet running (`run=0`). From t = 2 s it
    ran (`run=1`) without a fix (`fix=0`) and with no satellites in view.
  - The diagnostic's summary line: `GNSS: no fix within 120 s (up to 0
    satellite(s) in view)`.
  - The position in those lines, `-38.419999,-63.580000`, is not the
    bench's location. It is the engine's coarse default without a fix, a
    point in central Argentina. Its horizontal accuracy field (HPA) reads
    `1004450.2` m (about 1,004 km) and grows with every poll. The HDOP
    field reads a placeholder `0.1`.
  - The firmware's fix gates would reject every one of these samples
    (`fix=0` is `FixRejection::NoFix`).
  - `AT+CGNSPWR=0` took 105 ms. BLDO2 was then switched off and read back
    disabled.
- **Graceful power-off.** `AT+CPOWD=1` produced `NORMAL POWER DOWN` after
  34 ms. The diagnostic waited the driver's 1500 ms grace period, then
  switched BLDO2 off, released PWRKEY, and switched DC3 off. The final
  readback matched the bring-up readback byte for byte.
- **USB power was enough.** The modem booted, registered, and activated the
  PDP context on USB-C power alone, with no battery.
- **Watchdogs.** Registration, the PDP round trip, and 120 s of GNSS
  polling ran well past the 45 s phase watchdog without a reset.

## Measured SIM7080G AT timings vs `SimModem` defaults

The columns of the table below:

- **Measured.** The elapsed time the diagnostic logged for each step, from
  the command write to its final result, or to the URC where stated.
- **Production driver.** The budget the `sim7080g` driver gives the same
  step, from `ModemConfig::DEFAULT` (`sim7080g/src/modem.rs`),
  `CellularConfig::new` (`cellular.rs`), and `GnssCriteria::DEFAULT`
  (`gnss.rs`).
- **`SimModem` default.** What the simulator does with `SimConfig::DEFAULT`
  (`sim.rs`). It answers every command as soon as it is written. On its
  virtual clock an answered command therefore takes 0 ms: virtual time
  passes only in the driver's own delays and timeouts. Commands it does not
  model get `ERROR`.

Commands marked "not sent" belong to the diagnostic only; the production
driver never sends them.

| Step | Measured | Production driver | `SimModem` default |
| --- | --- | --- | --- |
| Modem boot: `AT` answers after the PWRKEY release | 2,183 ms (4th probe after the pulse) | up to 20 probes (`boot_sync_attempts`), each with a 500 ms deadline (`probe_timeout_ms`) and 200 ms between them (`probe_retry_delay_ms`) | boots on the PWRKEY release (pulse held >= 1,000 ms); the first probe answers, 0 ms |
| Modem boot: `AT` answers after DC3 on | 4,631 ms | 100 ms supply settle, 2 warm probes, 100 ms PWRKEY release, 1,000 ms PWRKEY pulse, then the probes above | the same steps on the virtual clock, with no boot delay |
| `ATE0` | 5 ms | 5,000 ms (`command_timeout_ms`) | 0 ms |
| `AT+CMEE=2` | 3 ms | sends `AT+CMEE=1`, 5,000 ms | 0 ms (any `AT+CMEE=`) |
| `AT+CGMM` / `AT+CGMR` | 10 ms / 10 ms | not sent | not modelled |
| `AT+CFUN?` | 4 ms | not sent | not modelled |
| `AT+CPIN?` | 5 ms, `READY` on attempt 1 | 5 attempts 1 s apart (`sim_ready_attempts`) | `READY` at once, 0 ms |
| `AT+CNMP=38` | 8 ms | 5,000 ms | 0 ms |
| `AT+CMNB=3` | 7 ms | 5,000 ms | 0 ms |
| `AT+CEREG=2` | 3 ms | not sent | not modelled |
| `AT+CBANDCFG?` | 25 ms | not sent | not modelled |
| `AT+CEREG?` | 4 to 7 ms per poll | 5,000 ms per poll | 0 ms |
| `AT+CSQ` | 4 to 5 ms | 5,000 ms | 0 ms (`csq` 20) |
| `AT+CPSI?` | 6 to 16 ms | not sent | not modelled |
| LTE Cat-M1 cold registration (Movistar AR, band 28) | **36,618 ms** (14th poll, 3 s apart) | 180,000 ms budget (`attach_timeout_ms`), polled every 2,000 ms (`registration_poll_ms`) | `registration_polls` 1: one "searching" answer, then Home; 2,000 ms virtual (one poll interval) |
| `AT+COPS?` / `AT+CGNAPN` | 6 ms / 7 ms | not sent | not modelled |
| `AT+CNCFG=0,1,"<apn>"` | 10 ms | 5,000 ms | 0 ms |
| `AT+CNACT=0,1` (command) | 14 ms | 5,000 ms | 0 ms |
| `+APP PDP: 0,ACTIVE` after `AT+CNACT=0,1` | **369 ms** | 30,000 ms (`pdp_timeout_ms`) | right after `OK`, 0 ms |
| `AT+CNACT?` | 16 ms | 5,000 ms | 0 ms |
| `AT+CNACT=0,0` (command) | 9 ms | 5,000 ms; the driver takes `OK` and does not wait for the URC | 0 ms |
| `+APP PDP: 0,DEACTIVE` after `AT+CNACT=0,0` | 128 ms | not awaited | right after `OK`, 0 ms |
| `AT+CFUN=0` | **529 ms** | not sent (RF exclusivity is enforced by the typestate instead) | not modelled |
| `AT+CGNSPWR=1` | 3 ms | 5,000 ms | 0 ms |
| First `+CGNSINF` with the engine running | 2nd poll (t = 2 s; `run=0` at t = 0 s) | polled every 1,000 ms (`poll_interval_ms`) | running at once |
| GNSS fix | none in 120 s indoors, 0 satellites in view | gates: fix, HDOP <= 2.5, accuracy <= 25 m, >= 4 satellites, 2 consecutive fixes | `SAMPLE_CGNSINF`, a 3D fix, on the first poll |
| `AT+CGNSPWR=0` | 105 ms | 5,000 ms | 0 ms |
| `AT+CPOWD=1` to `NORMAL POWER DOWN` | 34 ms | 5,000 ms (`power_down_timeout_ms`), then a 1,500 ms grace period (`power_down_settle_ms`) | URC at once, 0 ms |

What the comparison shows:

- **The driver's budgets held with wide margins.**
  - The slowest command the production driver also sends was
    `AT+CGNSPWR=0`, at 105 ms (2.1% of the 5,000 ms command deadline). The
    slowest command in the run, `AT+CFUN=0` (diagnostic only), took 529 ms
    (10.6%).
  - Registration took 20.3% of the 180 s attach budget, and PDP activation
    1.2% of its 30 s budget.
  - The modem answered on the 4th boot probe of the driver's 20.
  - Power-down took 34 ms of 5,000 ms.
- **`SimModem` is much faster than the real modem.** It answers in zero
  virtual time and registers after one 2 s poll, where the real modem took
  36.6 s. It has no boot delay, and it sends only `RDY` at boot, never the
  late `+CFUN: 1`, `+CPIN: READY` and `SMS Ready` seen here. The driver's
  logic is still tested against those behaviours (slow registration and
  interleaved URCs are configurable faults). But the virtual durations it
  reports are not a forecast of a real wake: the on-target self-test's
  "7000 ms virtual" for a whole session is less than a fifth of this one
  cold attach.
- **Not changed yet.** This branch does not change `SimModem`'s defaults.
  Updating them (the registration polls, a boot latency, the late boot
  URCs) stays open until the HTTP and TLS timings (`AT+SHCONN`,
  `AT+SHREQ`, `AT+SHREAD`) have been measured too, so that the defaults
  are updated once against a complete set.
- **The diagnostic is not the production driver.** It reuses the driver's
  timings, the board's modem power control (`BoardModemControl`), and the
  driver's `+CSQ` and `+CGNSINF` parsers. Its AT loop, however, is its own.
  The `sim7080g::Modem` typestate and `ModemSession` have still not driven
  the real modem.
  - In the production wake order, GNSS runs first, on a freshly booted
    modem. Here cellular ran first and was switched off with `AT+CFUN=0`,
    a command the driver never sends.

## What this run did not verify

These stay open in M3 through M6 of [ROADMAP.md](../ROADMAP.md):

- **`bring-up baseline PASS` on silicon.** The capture predates the BLDO1
  fix. The register values it shows pass every fixed baseline check in a
  host unit test, but `bench-modem-test` has not been re-run on the board
  with the fixed image.
- **A real GNSS fix.** The run was indoors and saw 0 satellites in 120 s.
  An outdoor fix, its TTFF, and the fix gates on real samples remain to do.
- **Data over the PDP context, and the `201` upload.** No byte reached a
  server. Still to do:
  - DNS, TCP, and TLS over the context;
  - the first `POST /api/v1/telemetry/batch` accepted with `201`;
  - the HTTP AT timings;
  - updating the `SimModem` defaults against all of the measurements.
- **The production modem path.** `sim7080g::Modem`, `ModemSession`, and
  the provisioned wake loop on the real modem (see above).
- **Current draw.** Nothing was measured on a power profiler. The board ran
  on USB-C only, so neither battery drain nor modem peak current is known.
- **Everything else the earlier logs left open.** 20 physical power cuts
  during flash writes; a brown-out reset; the 1,000-wake deep-sleep soak;
  an OTA update and a rollback; power profiling; and the 72 h soak.

## Captured serial log

The log was captured in two parts from the `espflash` monitor. Exactly
these edits were made, for privacy and because of a gap in the capture:

1. **Serving-cell identity redacted.**
   - In the two `+CEREG` lines that carry location fields (the URC and the
     `AT+CEREG?` response after registration), the tracking area code, the
     routing area field, and the cell ID are replaced with
     `<redacted-tac>`, `<redacted-rac>`, and `<redacted-ci>`.
   - In the `+CPSI` line after registration, the tracking area code, the
     cell ID, and the physical cell ID are replaced with `<redacted-tac>`,
     `<redacted-cell-id>`, and `<redacted-pci>`.
   - Kept as captured: the network (`722-07`), the band (`EUTRAN-BAND28`),
     the EARFCN (`9260`), and the signal figures.
2. **Carrier-assigned IP address redacted.** The private address in
   `+CNACT: 0,1,...` is replaced with `<redacted-ip>`.
3. **GNSS polls `t=22s` through `t=118s` were not captured.** Part 1 ends
   at the `t=20s` poll, and Part 2 starts with the diagnostic's GNSS
   summary line. The separator line between the two blocks below is not
   serial output. Every captured line is reproduced verbatim, apart from
   edits 1 and 2.

The following are not edits:

- `<redacted, 68 chars>` is the firmware redacting its own bearer token.
- `http://192.0.2.1:8080` is the provisioned backend, an address in a
  documentation range.
- `-38.419999,-63.580000` in the `+CGNSINF` lines is the modem's coarse
  default position without a fix (`fix=0`, HPA `1004450.2` m), not the
  bench's location.
- The `espflash` progress bar and `Flashing has completed!` share one line
  because the monitor printed them that way.

### Part 1: flash, boot, AXP2101 readback, cellular, PDP, RF handover, GNSS through `t=20s`

```text
[2026-12-18T03:47:10Z INFO ] Serial port: '/dev/cu.usbmodem101'
[2026-12-18T03:47:10Z INFO ] Connecting...
[2026-12-18T03:47:10Z INFO ] Using flash stub
Chip type:         esp32s3 (revision v0.2)
Crystal frequency: 40 MHz
Flash size:        16MB
Features:          WiFi, BLE, Embedded Flash
MAC address:       28:84:85:39:8f:bc
App/part. size:    751,024/3,145,728 bytes, 23.87%
[00:00:02] [========================================]      27/27      0x10000  Verifying... OK!                                              [2026-12-18T03:47:14Z INFO ] Flashing has completed!
Commands:
    CTRL+R    Reset chip
    CTRL+C    Exit

ESP-ROM:esp32s3-20210327
Build:Mar 27 2021
rst:0x15 (USB_UART_CHIP_RESET),boot:0x8 (SPI_FAST_FLASH_BOOT)
Saved PC:0x40379b4d
SPIWP:0xee
mode:DIO, clock div:2
load:0x3fce2820,len:0x13b0
load:0x403c8700,len:0xd74
load:0x403cb700,len:0x2ef8
entry 0x403c88f4
I (26) boot: ESP-IDF v6.1-829-g9a97f6c54ec 2nd stage bootloader
I (27) boot: chip revision: v0.2
I (27) boot.esp32s3: Boot SPI Speed : 40MHz
I (28) boot.esp32s3: SPI Mode       : DIO
I (31) boot.esp32s3: SPI Flash Size : 16MB
I (35) boot: Partition Table:
I (38) boot: ## Label            Usage          Type ST Offset   Length
I (44) boot:  0 otadata          OTA data         01 00 00009000 00002000
I (51) boot:  1 app0             OTA app          00 10 00010000 00300000
I (57) boot:  2 app1             OTA app          00 11 00310000 00300000
I (64) boot:  3 config           Unknown data     01 06 00610000 00010000
I (70) boot:  4 telemetry        Unknown data     01 06 00620000 00100000
E (77) boot: ota data partition invalid and no factory, will try all partitions
I (84) esp_image: segment 0: paddr=00010020 vaddr=3c000020 size=13d5ch ( 81244) map
I (112) esp_image: segment 1: paddr=00023d84 vaddr=3fc8bd50 size=02d78h ( 11640) load
I (116) esp_image: segment 2: paddr=00026b04 vaddr=40378000 size=03d4ch ( 15692) load
I (121) esp_image: segment 3: paddr=0002a858 vaddr=00000000 size=057c0h ( 22464)
I (129) esp_image: segment 4: paddr=00030020 vaddr=42020020 size=97560h (619872) map
I (288) boot: Loaded app from partition at offset 0x10000
INFO - watchdogs armed: phase (TIMG0 MWDT) 45 s, wake ceiling (RWDT) 300 s
INFO - boot: reset Some(CoreUsbUart) (Other), wakeup WakeupReason(EnumSet()), RTC timer 18 s
INFO -   RTC state: restored (boot #0, clock 0 s, 0 panic(s) in window, last panic code 0x0000)
INFO -   sleep meta: planned 0 s from RTC 0 s, deep_sleep_entered=false panic_recorded=false
INFO - SPI flash: 16384 KiB
INFO - flash partition `config`: 0x610000..0x620000 (64 KiB)
INFO - flash partition `telemetry`: 0x620000..0x720000 (1024 KiB)
INFO - flash partition `otadata`: 0x009000..0x00b000 (8 KiB)
INFO - flash partition `app0`: 0x010000..0x310000 (3072 KiB)
INFO - flash partition `app1`: 0x310000..0x610000 (3072 KiB)
INFO - OTA: running app0; otadata: no bootable otadata entry (boots app0)
INFO - pet-tracker firmware v0.1.0 on LILYGO T-SIM7080G-S3 (ESP32-S3)
INFO - firmware: v0.1.0 on app0; otadata: no bootable otadata entry (boots app0)
INFO - pin map:
INFO -   modem UART RX  GPIO4
INFO -   modem UART TX  GPIO5
INFO -   modem PWRKEY   GPIO41
INFO -   modem DTR      GPIO42
INFO -   modem RI       GPIO3
INFO -   PMU I2C SDA    GPIO15
INFO -   PMU I2C SCL    GPIO7
INFO -   PMU IRQ        GPIO6
INFO -   SD CMD         GPIO39
INFO -   SD CLK         GPIO38
INFO -   SD DATA        GPIO40
INFO -   user button    GPIO0
INFO -   reserved: GPIO35..=37 (octal PSRAM), GPIO26..=34 (flash/PSRAM bus), GPIO19..=20 (USB)
INFO - power domains (AXP2101 @ 0x34):
INFO -   DC1    ESP32-S3 core (not controllable by firmware)
INFO -   DC3    modem: SIM7080G main supply
INFO -   BLDO1  level shifter: ESP32-S3 <-> SIM7080G UART level shifter [must stay on]
INFO -   BLDO2  GNSS antenna: active GNSS antenna
INFO -   ALDO3  microSD: microSD card
INFO -   modem 3000 mV, GNSS antenna 3300 mV
INFO - modem: UART 115200 baud, batch body budget 960/1024 B, /api/v1/telemetry/batch
INFO - storage: format v1, partitions `config` + `telemetry`
INFO - RTC slow memory: RtcState 59 B + SleepMeta 18 B; wake sources: timer, GPIO0 (button), GPIO6 (PMU IRQ), GPIO3 (modem RI)
INFO - provisioning: device 00000000-0000-0000-0000-000000000001, backend http://192.0.2.1:8080 (plain HTTP: development only), APN internet.gprs.unifon.com.ar, token <redacted, 68 chars> [from flash]
INFO - storage codec self-test: ok
INFO - RTC state self-test: ok
INFO - record codecs self-test: ok
INFO - +CGNSINF -> JSON self-test: ok (186 B body)
INFO - SIM7080G typestate self-test (simulated modem): ok (HTTP 201, 186 B, 34 AT commands, 7000 ms virtual)
INFO - AXP2101 bring-up self-test (simulated PMU): ok (9 writes, DC1 untouched)
INFO - config downlink self-test: ok (1368 B scanned, root v2 live)
INFO - ModemSession batch self-test (simulated modem): ok (HTTP 201, 1368 B answer in 3 AT+SHREAD, config v2 adopted, 7000 ms virtual)
INFO - deep-sleep clock reconciliation self-test: ok
INFO - panic location codes self-test: ok
INFO - boot-loop breaker self-test: ok
INFO - AXP2101 IRQ self-test (simulated PMU): ok (enable + write-1-to-clear, 2 writes, DC1 untouched)
INFO - provisioning store self-test (RAM flash): ok (provisioning + 624 B CA in 2 chunk(s) + sync + config, token redacted)
INFO - provisioning console self-test (RAM flash): ok (2347 B of replies, no token in them)
INFO - CA sync self-test (simulated modem): ok (624 B uploaded once, then already synced)
INFO - OTA lifecycle self-test (RAM flash): ok (write + verify, activate, rollback, re-activate, confirmed as seq 4, 14 otadata writes/erases)
INFO - OTA: downloading /api/v1/firmware/self-test.bin into app1 (up to 8192 B)
INFO - OTA: 5800 B verified (stream and read-back SHA-256) in app1, activated as seq 2
INFO - HTTPS GET into OTA slot self-test (simulated modem): ok (5800 B in 12 AT+SHREAD, stream + read-back SHA-256, app1 activated as seq 2, 6000 ms virtual)
INFO - self-tests: all passed
INFO - AXP2101 detected (chip id 0x4a)
INFO - AXP2101 bring-up: ok (battery ADC on, level shifter on, modem and GNSS antenna off and preset, microSD off)
INFO - battery voltage ADC: no battery
INFO - PMU IRQs at boot: none pending
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - bench-modem-test: live AXP2101 + SIM7080G diagnostic; PDP APN "internet.gprs.unifon.com.ar" (from flash provisioning); cellular first, then GNSS (RF exclusive)
INFO - bench-modem-test: ---- AXP2101 register readback ----
INFO - bench-modem-test: AXP2101 registers after bring-up: AdcChannelCtrl[0x30]=0x01 TsPinCtrl[0x50]=0x10 DcdcEnable[0x80]=0x19 Dc3Voltage[0x84]=0x66 LdoEnable0[0x90]=0x13 Aldo3Voltage[0x94]=0x1c Bldo1Voltage[0x96]=0x0d Bldo2Voltage[0x97]=0x1c
INFO - bench-modem-test: AXP2101 decoded after bring-up: DC1_en=1 DC3_en=0 DC3=3000mV BLDO1_en=1 BLDO1=1800mV BLDO2_en=0 BLDO2=3300mV ALDO3_en=0 ALDO3=3300mV TS_adc_en=0 VBAT_adc_en=1 TS_pin_ctrl=0x10
ERROR - bench-modem-test: AXP2101 after bring-up: baseline FAIL: expected BLDO1 = 3300 mV
INFO - bench-modem-test: ---- modem power-on ----
INFO - bench-modem-test: DC3 (modem supply) on, preset 3000 mV
INFO - bench-modem-test: DC3 readback: enabled
INFO - bench-modem-test: AT: no answer after 2 probe(s)
INFO - bench-modem-test: PWRKEY pulsed (100 ms released, 1000 ms asserted)
INFO - bench-modem-test: AT answered OK (probe 4)
INFO - bench-modem-test: modem boot: AT answered 2183 ms after the PWRKEY release (4631 ms after DC3 on)
INFO - bench-modem-test: ---- cellular / SIM ----
INFO - AT> ATE0
INFO - AT< OK
INFO - AT> ATE0 (5 ms): OK
INFO - AT> AT+CMEE=2
INFO - AT< OK
INFO - AT> AT+CMEE=2 (3 ms): OK
INFO - AT> AT+CGMM
INFO - AT< SIMCOM_SIM7080
INFO - AT< OK
INFO - AT> AT+CGMM (10 ms): OK
INFO - AT> AT+CGMR
INFO - AT< Revision:1951B17SIM7080
INFO - AT< OK
INFO - AT> AT+CGMR (10 ms): OK
INFO - AT> AT+CFUN?
INFO - AT< +CFUN: 1
INFO - AT< OK
INFO - AT> AT+CFUN? (4 ms): OK
INFO - AT> AT+CPIN?
INFO - AT< +CPIN: READY
INFO - AT< OK
INFO - AT> AT+CPIN? (5 ms): OK
INFO - bench-modem-test: SIM ready (attempt 1/5)
INFO - AT> AT+CNMP=38
INFO - AT< OK
INFO - AT> AT+CNMP=38 (8 ms): OK
INFO - AT> AT+CMNB=3
INFO - AT< OK
INFO - AT> AT+CMNB=3 (7 ms): OK
INFO - AT> AT+CEREG=2
INFO - AT< OK
INFO - AT> AT+CEREG=2 (3 ms): OK
INFO - AT> AT+CBANDCFG?
INFO - AT< +CFUN: 1
INFO - AT< +CBANDCFG: "CAT-M",1,2,3,4,5,8,12,13,14,18,19,20,25,26,27,28,66,85
INFO - AT< +CBANDCFG: "NB-IOT",1,2,3,4,5,8,12,13,18,19,20,25,26,28,66,71,85
INFO - AT< OK
INFO - AT> AT+CBANDCFG? (25 ms): OK
INFO - bench-modem-test: ---- registration ----
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (6 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 99,99
INFO - AT< OK
INFO - AT> AT+CSQ (5 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (8 ms): OK
INFO - bench-modem-test: registration poll #1 t=0s: CEREG stat=2 (Searching) rssi=unknown
INFO - URC< +CPIN: READY
INFO - URC< SMS Ready
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (4 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 99,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (6 ms): OK
INFO - bench-modem-test: registration poll #2 t=3s: CEREG stat=2 (Searching) rssi=unknown
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (4 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 99,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (6 ms): OK
INFO - bench-modem-test: registration poll #3 t=6s: CEREG stat=2 (Searching) rssi=unknown
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (4 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 99,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (6 ms): OK
INFO - bench-modem-test: registration poll #4 t=9s: CEREG stat=2 (Searching) rssi=unknown
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (4 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 99,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (6 ms): OK
INFO - bench-modem-test: registration poll #5 t=12s: CEREG stat=2 (Searching) rssi=unknown
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (4 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 99,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (6 ms): OK
INFO - bench-modem-test: registration poll #6 t=15s: CEREG stat=2 (Searching) rssi=unknown
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (4 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 99,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (6 ms): OK
INFO - bench-modem-test: registration poll #7 t=18s: CEREG stat=2 (Searching) rssi=unknown
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (4 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 99,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (6 ms): OK
INFO - bench-modem-test: registration poll #8 t=21s: CEREG stat=2 (Searching) rssi=unknown
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (4 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 99,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (6 ms): OK
INFO - bench-modem-test: registration poll #9 t=24s: CEREG stat=2 (Searching) rssi=unknown
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (4 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 99,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (6 ms): OK
INFO - bench-modem-test: registration poll #10 t=27s: CEREG stat=2 (Searching) rssi=unknown
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (4 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 99,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (6 ms): OK
INFO - bench-modem-test: registration poll #11 t=30s: CEREG stat=2 (Searching) rssi=unknown
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (4 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 99,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (6 ms): OK
INFO - bench-modem-test: registration poll #12 t=33s: CEREG stat=2 (Searching) rssi=unknown
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,2
INFO - AT< OK
INFO - AT> AT+CEREG? (4 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 31,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: NO SERVICE,Online
INFO - AT< OK
INFO - AT> AT+CPSI? (6 ms): OK
INFO - bench-modem-test: registration poll #13 t=36s: CEREG stat=2 (Searching) rssi=-51 dBm
INFO - URC< +CEREG: 1,"<redacted-tac>","<redacted-rac>","<redacted-ci>",7
INFO - AT> AT+CEREG?
INFO - AT< +CEREG: 2,1,"<redacted-tac>","<redacted-rac>","<redacted-ci>",7
INFO - AT< OK
INFO - AT> AT+CEREG? (7 ms): OK
INFO - AT> AT+CSQ
INFO - AT< +CSQ: 31,99
INFO - AT< OK
INFO - AT> AT+CSQ (4 ms): OK
INFO - URC< DST: 0
INFO - URC< *PSUTTZ: 26/12/18,03:47:56","-12",0
INFO - AT> AT+CPSI?
INFO - AT< +CPSI: LTE CAT-M1,Online,722-07,<redacted-tac>,<redacted-cell-id>,<redacted-pci>,EUTRAN-BAND28,9260,3,3,-15,-101,-72,11
INFO - AT< OK
INFO - AT> AT+CPSI? (16 ms): OK
INFO - bench-modem-test: registration poll #14 t=36s: CEREG stat=1 (Home) rssi=-51 dBm
INFO - bench-modem-test: REGISTERED (1 (Home)) after 36618 ms
INFO - AT> AT+COPS?
INFO - AT< +COPS: 0,0,"AR - Movistar",7
INFO - AT< OK
INFO - AT> AT+COPS? (6 ms): OK
INFO - AT> AT+CGNAPN
INFO - AT< +CGNAPN: 1,"WAP.GPRS.UNIFON.COM.AR"
INFO - AT< OK
INFO - AT> AT+CGNAPN (7 ms): OK
INFO - bench-modem-test: ---- PDP context ----
INFO - bench-modem-test: APN "internet.gprs.unifon.com.ar" (from flash provisioning)
INFO - AT> AT+CNCFG=0,1,"internet.gprs.unifon.com.ar"
INFO - AT< OK
INFO - AT> AT+CNCFG=0,1,"internet.gprs.unifon.com.ar" (10 ms): OK
INFO - AT> AT+CNACT=0,1
INFO - AT< OK
INFO - AT> AT+CNACT=0,1 (14 ms): OK
INFO - URC< +APP PDP: 0,ACTIVE
INFO - bench-modem-test: PDP context 0 ACTIVE after 369 ms
INFO - AT> AT+CNACT?
INFO - AT< +CNACT: 0,1,"<redacted-ip>"
INFO - AT< +CNACT: 1,0,"0.0.0.0"
INFO - AT< +CNACT: 2,0,"0.0.0.0"
INFO - AT< +CNACT: 3,0,"0.0.0.0"
INFO - AT< OK
INFO - AT> AT+CNACT? (16 ms): OK
INFO - bench-modem-test: AT+CNACT? reports context 0 active: DATA PATH UP
INFO - AT> AT+CNACT=0,0
INFO - AT< OK
INFO - AT> AT+CNACT=0,0 (9 ms): OK
INFO - URC< +APP PDP: 0,DEACTIVE
INFO - bench-modem-test: PDP context 0 closed after 128 ms
INFO - bench-modem-test: ---- RF handover: cellular off before GNSS ----
INFO - AT> AT+CNACT?
INFO - AT< +CNACT: 0,0,"0.0.0.0"
INFO - AT< +CNACT: 1,0,"0.0.0.0"
INFO - AT< +CNACT: 2,0,"0.0.0.0"
INFO - AT< +CNACT: 3,0,"0.0.0.0"
INFO - AT< OK
INFO - AT> AT+CNACT? (16 ms): OK
INFO - AT> AT+CFUN=0
INFO - AT< +CPIN: NOT READY
INFO - AT< OK
INFO - AT> AT+CFUN=0 (529 ms): OK
INFO - URC< +CEREG: 0
INFO - AT> AT+CFUN?
INFO - AT< +CFUN: 0
INFO - AT< OK
INFO - AT> AT+CFUN? (4 ms): OK
INFO - bench-modem-test: cellular RF off (CFUN=0): the RF front end is free for GNSS
INFO - bench-modem-test: ---- GNSS ----
INFO - bench-modem-test: BLDO2 (GNSS antenna) enabled, preset 3300 mV
INFO - bench-modem-test: BLDO2 readback: enabled
INFO - AT> AT+CGNSPWR=1
INFO - AT< OK
INFO - AT> AT+CGNSPWR=1 (3 ms): OK
INFO - bench-modem-test: polling AT+CGNSINF every 2 s for up to 120 s
INFO - gnss t=0s: +CGNSINF: 0,,,,,,,,,,,,,,,,, [run=0 fix=0 in_view=- used=- hdop=- cn0_max=- dB-Hz]
INFO - gnss t=2s: +CGNSINF: 1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004450.2,6000.0 [run=1 fix=0 in_view=- used=- hdop=0.1 cn0_max=- dB-Hz]
INFO - gnss t=4s: +CGNSINF: 1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004493.3,6000.0 [run=1 fix=0 in_view=- used=- hdop=0.1 cn0_max=- dB-Hz]
INFO - gnss t=6s: +CGNSINF: 1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004536.3,6000.0 [run=1 fix=0 in_view=- used=- hdop=0.1 cn0_max=- dB-Hz]
INFO - gnss t=8s: +CGNSINF: 1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004579.3,6000.0 [run=1 fix=0 in_view=- used=- hdop=0.1 cn0_max=- dB-Hz]
INFO - gnss t=10s: +CGNSINF: 1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004622.3,6000.0 [run=1 fix=0 in_view=- used=- hdop=0.1 cn0_max=- dB-Hz]
INFO - gnss t=12s: +CGNSINF: 1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004665.2,6000.0 [run=1 fix=0 in_view=- used=- hdop=0.1 cn0_max=- dB-Hz]
INFO - gnss t=14s: +CGNSINF: 1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004708.3,6000.0 [run=1 fix=0 in_view=- used=- hdop=0.1 cn0_max=- dB-Hz]
INFO - gnss t=16s: +CGNSINF: 1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004751.2,6000.0 [run=1 fix=0 in_view=- used=- hdop=0.1 cn0_max=- dB-Hz]
INFO - gnss t=18s: +CGNSINF: 1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004794.3,6000.0 [run=1 fix=0 in_view=- used=- hdop=0.1 cn0_max=- dB-Hz]
INFO - gnss t=20s: +CGNSINF: 1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004837.2,6000.0 [run=1 fix=0 in_view=- used=- hdop=0.1 cn0_max=- dB-Hz]
```

`[... GNSS polls t=22s..118s omitted from capture; summary line below ...]`

### Part 2: GNSS timeout, modem power-off, final AXP2101 readback

```text
WARN - bench-modem-test: GNSS: no fix within 120 s (up to 0 satellite(s) in view)
INFO - AT> AT+CGNSPWR=0
INFO - AT< OK
INFO - AT> AT+CGNSPWR=0 (105 ms): OK
INFO - bench-modem-test: BLDO2 (GNSS antenna) disabled
INFO - bench-modem-test: BLDO2 readback: disabled
INFO - bench-modem-test: ---- modem power-off ----
INFO - AT> AT+CPOWD=1
INFO - URC< NORMAL POWER DOWN
INFO - bench-modem-test: NORMAL POWER DOWN after 34 ms; 1500 ms grace before DC3 off
INFO - bench-modem-test: BLDO2 off, PWRKEY released, DC3 off
INFO - bench-modem-test: AXP2101 registers after power-off: AdcChannelCtrl[0x30]=0x01 TsPinCtrl[0x50]=0x10 DcdcEnable[0x80]=0x19 Dc3Voltage[0x84]=0x66 LdoEnable0[0x90]=0x13 Aldo3Voltage[0x94]=0x1c Bldo1Voltage[0x96]=0x0d Bldo2Voltage[0x97]=0x1c
INFO - bench-modem-test: AXP2101 decoded after power-off: DC1_en=1 DC3_en=0 DC3=3000mV BLDO1_en=1 BLDO1=1800mV BLDO2_en=0 BLDO2=3300mV ALDO3_en=0 ALDO3=3300mV TS_adc_en=0 VBAT_adc_en=1 TS_pin_ctrl=0x10
ERROR - bench-modem-test: AXP2101 after power-off: baseline FAIL: expected BLDO1 = 3300 mV
```
