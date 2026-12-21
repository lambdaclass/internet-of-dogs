# First physical board bring-up: LILYGO T-SIM7080G-S3 boot log

This file records the first boot of `internet-of-dogs` firmware on a
physical LILYGO T-SIM7080G-S3. It is the artifact for the M3 "Board bring-up"
acceptance criterion in [ROADMAP.md](../ROADMAP.md): "a captured boot log from
a physical LILYGO T-SIM7080G-S3, committed under `docs/`, shows every
on-target self-test passing".

The two captures below are verbatim serial output. Not a character inside
the `text` blocks has been edited. Everything outside those blocks is
commentary. The firmware was still named `pet-tracker` when they were
captured, so its boot banner and console greeting print that name; the
firmware now prints `internet-of-dogs`.

## Provenance

| Item | Value |
| --- | --- |
| Date | `2026-12-17` |
| Firmware source commit | `ec0a009ed973fa6f226f7fcd80a9a172a24109a3` (`main` at `ec0a009`) |
| Build | Default unprovisioned bench build (no cargo features, no build-time provisioning variables, `PET_TRACKER_*` at the time and now `INTERNET_OF_DOGS_*`) from `./firmware/scripts/build-esp32s3.sh` |
| Target hardware | Physical **LILYGO T-SIM7080G-S3**: `ESP32-S3` chip revision `v0.2`, 16 MB SPI flash in DIO mode at 40 MHz, a real `AXP2101` PMU (chip id `0x4a`) |
| Battery | **Samsung 18650** cell: not connected in Capture 1, connected in Capture 2 |
| Build image | `espressif/idf-rust:esp32s3_1.95.0.0@sha256:ee04f9c2bd68543b73ffcccb34c44c328fcadaa2ce3eaf99c17b06671372793a` |
| `rustc` | `1.95.0-nightly (95e5bda86 2026-04-15) (1.95.0.0)` |
| Linker | `xtensa-esp-elf-gcc (crosstool-NG esp-15.2.0_20250920) 15.2.0` |
| `espflash` in the build container | `4.4.0` (used for the `espflash save-image` fit check) |
| `espflash` on the host (macOS) | `4.7.0` (used to flash and monitor) |
| App image | `lilygo-t-sim7080g-s3.app.bin`: `706,144 / 3,145,728 bytes` (`22.45%` of `app0`), SHA-256 `96ba8137249e56453a06bf8c9ef07a148e0b74edfab813b33c604609e0f4fe9a` |
| Flashed ELF | `lilygo-t-sim7080g-s3.elf`: `9,636,800 bytes`, SHA-256 `8635cce07a3a8ec17fd34a45b8475623caaf23db22d7268effef6be3e52e1bd4` |

The toolchain lines, the fit figure, and both SHA-256 hashes come from
`firmware/target/esp32s3/build-report.txt`, which the build script writes
next to the artifacts (it is not committed). The image pin matches
`IDF_RUST_IMAGE` in [firmware/Dockerfile](../firmware/Dockerfile).

To reproduce, build, then flash and open the monitor from the board crate:

```sh
./firmware/scripts/build-esp32s3.sh
cd firmware/boards/lilygo-t-sim7080g-s3
espflash flash --monitor --chip esp32s3 ../../target/esp32s3/lilygo-t-sim7080g-s3.elf
```

`espflash flash` reads the 16 MB flash size and
[partitions.csv](../firmware/boards/lilygo-t-sim7080g-s3/partitions.csv) from
[espflash.toml](../firmware/boards/lilygo-t-sim7080g-s3/espflash.toml) in
that directory. It also writes its own bundled ESP-IDF 2nd-stage bootloader,
which is why the bootloader in the log is ESP-IDF `v6.1-829-g9a97f6c54ec`
from the host's `espflash 4.7.0`, not something built by this repository.

## What this run verified on physical silicon

- **Bootloader and partition table.** The ESP-IDF 2nd-stage bootloader
  (`v6.1-829-g9a97f6c54ec`) reads the custom 16 MB partition table (`otadata`,
  `app0`, `app1`, `config`, `telemetry`) and loads `app0`. The
  `E (76) boot: ota data partition invalid and no factory, will try all
  partitions` line is expected: `otadata` holds no OTA entry because no OTA
  update has ever run on this board, and the firmware reports the same state
  (`otadata: no bootable otadata entry (boots app0)`).
- **Watchdogs.** Both hardware watchdogs arm without error: the `TIMG0` MWDT
  phase watchdog (45 s) and the RWDT wake ceiling (300 s).
- **`RtcState` across a software reset.** Capture 1 starts with the console
  `reboot` command. The next boot reports reset reason `CoreSw`
  (`RTC_SW_SYS_RST` in the ROM line) and `RTC state: restored`, so the
  CRC-checked `RtcState` image in RTC slow memory survived that reset.
- **Real SPI flash.** The firmware finds the 16384 KiB flash and the
  `config` (64 KiB), `telemetry` (1024 KiB), `otadata` (8 KiB), `app0`, and
  `app1` partitions at the offsets in `partitions.csv`. The empty
  `ConfigStore` and `TelemetryQueue` on the real `config` and `telemetry`
  partitions read back cleanly (`config store: empty (defaults)`,
  `config store: no CA certificate`, `telemetry queue: 0 fix(es) pending`).
- **On-target self-tests.** Every M1-M6 self-test built into the image runs
  on the ESP32-S3 and passes (`self-tests: all passed`), followed by
  `wake-cycle dry run self-test: ok`. These self-tests execute on the Xtensa
  core, but the drivers inside them talk to simulators, not to the board's
  peripherals: the modem tests run over `SimModem`, the PMU tests over
  `SimPmu`, and the storage, provisioning, and OTA tests over RAM flash. The
  wake-cycle dry run also uses RAM flash, a canned GNSS fix, and a loopback
  uplink; only its battery reading comes from the real PMU.
- **Real AXP2101.** The PMU answers on I2C (`SDA=GPIO15`, `SCL=GPIO7`) with
  chip id `0x4a`. `init_t_sim7080g_s3` returns `ok` (it never writes `DC1`,
  the ESP32-S3 core rail). With the Samsung 18650 connected (Capture 2), the
  battery voltage ADC reads `3498 mV`, the PMU reports the cell charging from
  USB (`battery=4% Charging (USB)`), and the firmware keeps `tier=Normal`
  while charging. `init_t_sim7080g_s3` disables the TS-pin (NTC)
  measurement so that the charger works without a battery thermistor, and
  charging was active after it ran, which is consistent with that write
  taking effect. The register values themselves were not read back (see
  below). The pending PMU interrupts at boot (`VBUS_INSERT | bit 19`;
  `bit 19` is an `INTEN3` source that the `axp2101` crate has no name for)
  are read and cleared.
- **Bench mode and console.** With no provisioning in flash and none built
  in, the firmware enters bench mode with the radio kept off, opens the
  USB-Serial-JTAG provisioning console (its `reboot` command is what starts
  Capture 1), and logs the 10 s bench heartbeat (`#1` at 0 s and `#2` at
  10 s in Capture 2).

## What this run did not verify

These stay open in M3 through M6 and H1 through H3 of
[ROADMAP.md](../ROADMAP.md):

- **AXP2101 register readback.** `init_t_sim7080g_s3` returned `ok` and
  charging started, but no raw register values were logged. The expected
  values (DC3 at 3000 mV, BLDO2 at 3300 mV, BLDO1 on, TS-pin measurement
  disabled, DC1 unchanged) have not been read back from the real PMU.
- **Flash under power loss.** No physical power cut was made. The 20 power
  cuts during flash writes on `telemetry` and `config` are still to do.
- **Modem and network.** The SIM7080G was never powered on (bench mode keeps
  the radio off), so there is no AT transcript, no cellular attach, no real
  GNSS fix, no `201` upload over cellular, and no comparison of AT timings
  with `SimModem`.
- **Deep sleep and power.** Bench mode does not deep-sleep. Deep-sleep entry,
  `RtcState` across deep sleep (the `bench-deep-sleep` soak, M4), the wake
  sources, and every current measurement on a power profiler remain to do.
- **Watchdog behavior beyond arming.** Neither capture runs longer than the
  45 s phase watchdog, and no reset was induced, so feeding, a watchdog
  reset, a brown-out reset, an OTA update, and a rollback are not shown on
  silicon. Whether espflash's bundled bootloader is built with
  `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE` is also still unknown.

## Capture 1: full boot log (USB-C power, no battery connected)

The console `reboot` command, then the full boot through the first bench
heartbeat. Powered from USB-C only; no battery was connected
(`battery voltage ADC: no battery`, `battery=absent`).

```text
OK: rebooting
INFO - console: rebooting
ESP-ROM:esp32s3-20210327
Build:Mar 27 2021
rst:0x3 (RTC_SW_SYS_RST),boot:0x8 (SPI_FAST_FLASH_BOOT)
Saved PC:0x42094877
SPIWP:0xee
mode:DIO, clock div:2
load:0x3fce2820,len:0x13b0
load:0x403c8700,len:0xd74
load:0x403cb700,len:0x2ef8
entry 0x403c88f4
I (26) boot: ESP-IDF v6.1-829-g9a97f6c54ec 2nd stage bootloader
I (26) boot: chip revision: v0.2
I (26) boot.esp32s3: Boot SPI Speed : 40MHz
I (27) boot.esp32s3: SPI Mode       : DIO
I (31) boot.esp32s3: SPI Flash Size : 16MB
I (35) boot: Partition Table:
I (37) boot: ## Label            Usage          Type ST Offset   Length
I (44) boot:  0 otadata          OTA data         01 00 00009000 00002000
I (50) boot:  1 app0             OTA app          00 10 00010000 00300000
I (57) boot:  2 app1             OTA app          00 11 00310000 00300000
I (63) boot:  3 config           Unknown data     01 06 00610000 00010000
I (70) boot:  4 telemetry        Unknown data     01 06 00620000 00100000
E (76) boot: ota data partition invalid and no factory, will try all partitions
I (83) esp_image: segment 0: paddr=00010020 vaddr=3c000020 size=11224h ( 70180) map
I (108) esp_image: segment 1: paddr=0002124c vaddr=3fc8bd50 size=02d08h ( 11528) load
I (112) esp_image: segment 2: paddr=00023f5c vaddr=40378000 size=03d4ch ( 15692) load
I (117) esp_image: segment 3: paddr=00027cb0 vaddr=00000000 size=08368h ( 33640)
I (128) esp_image: segment 4: paddr=00030020 vaddr=42020020 size=8c610h (574992) map
I (275) boot: Loaded app from partition at offset 0x10000
INFO - watchdogs armed: phase (TIMG0 MWDT) 45 s, wake ceiling (RWDT) 300 s
INFO - boot: reset Some(CoreSw) (Software), wakeup WakeupReason(EnumSet()), RTC timer 343 s
INFO -   RTC state: restored (boot #0, clock 0 s, 0 panic(s) in window, last panic code 0x0000)
INFO -   sleep meta: planned 0 s from RTC 0 s, deep_sleep_entered=false panic_recorded=false
INFO - SPI flash: 16384 KiB
INFO - flash partition `config`: 0x610000..0x620000 (64 KiB)
INFO - flash partition `telemetry`: 0x620000..0x720000 (1024 KiB)
INFO - flash partition `otadata`: 0x009000..0x00b000 (8 KiB)
INFO - flash partition `app0`: 0x010000..0x310000 (3072 KiB)
INFO - flash partition `app1`: 0x310000..0x610000 (3072 KiB)
INFO - OTA: running app0; otadata: no bootable otadata entry (boots app0)
INFO - provisioning: no record in flash; trying build time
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
INFO - provisioning: none (nothing in flash, no build-time credentials)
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
INFO - unprovisioned: bench mode, the radio stays off
INFO - provisioning console: on the USB serial port (`espflash monitor`), type `help`
OK: pet-tracker provisioning console; type `help` (input is not echoed)
INFO - heartbeat #1: uptime=0s button=released battery=absent tier=Normal mode=Normal
```

The `OTA: downloading ...` and `OTA: ... activated as seq 2` lines belong to
the `HTTPS GET into OTA slot` self-test: they run over `SimModem` into RAM
flash, not over the network or into the real `app1`, which is why the real
`otadata` still has no entry afterwards.

## Capture 2: tail excerpt with the Samsung 18650 connected (USB-C charging)

After Capture 1, the Samsung 18650 cell was inserted and the board's battery
switch turned on, with USB-C still connected. The block below is the **tail**
of the boot that followed, starting partway through the self-tests. The head
of that boot (ROM and bootloader output, reset reason, `RtcState`, flash
partitions, banner, and the earlier self-tests) was not kept and is not
reproduced here, so this excerpt says nothing about them.

```text
INFO - OTA: downloading /api/v1/firmware/self-test.bin into app1 (up to 8192 B)
INFO - OTA: 5800 B verified (stream and read-back SHA-256) in app1, activated as seq 2
INFO - HTTPS GET into OTA slot self-test (simulated modem): ok (5800 B in 12 AT+SHREAD, stream + read-back SHA-256, app1 activated as seq 2, 6000 ms virtual)
INFO - self-tests: all passed
INFO - AXP2101 detected (chip id 0x4a)
INFO - AXP2101 bring-up: ok (battery ADC on, level shifter on, modem and GNSS antenna off and preset, microSD off)
INFO - battery voltage ADC: 3498 mV
INFO - PMU IRQs at boot: cleared VBUS_INSERT | bit 19
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - unprovisioned: bench mode, the radio stays off
INFO - provisioning console: on the USB serial port (`espflash monitor`), type `help`
OK: pet-tracker provisioning console; type `help` (input is not echoed)
INFO - heartbeat #1: uptime=0s button=released battery=4% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #2: uptime=10s button=released battery=4% Charging (USB) tier=Normal mode=Normal
```

`self-tests: all passed` is the summary for every self-test of that boot,
including the ones above the excerpt.
