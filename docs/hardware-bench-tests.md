# Bench feature tests on a physical LILYGO T-SIM7080G-S3: watchdog reset, panic breaker, deep sleep

This file records three bench-feature builds of `internet-of-dogs` firmware
run on the same physical LILYGO T-SIM7080G-S3 as
[hardware-bringup-boot-log.md](hardware-bringup-boot-log.md), later the
same day. Each build turns on one of the board crate's bench-only cargo
features
([firmware/README.md](../firmware/README.md#bench-features-unprovisioned-builds)):

- `bench-wdt-test` (M6): a press and release of the user button hangs the
  main task, to show the hardware watchdog resetting the chip;
- `bench-panic-test` (M4): a press and release of the user button panics,
  to show the panic handler and the boot-loop breaker;
- `bench-deep-sleep` (M4): every boot reads the battery once, then
  deep-sleeps for 5 s with every wake source armed.

These runs back some of the M4 and M6 acceptance criteria in
[ROADMAP.md](../ROADMAP.md). They complete neither milestone: "What these
runs did not verify" below lists what stays open.

The three captures below are verbatim serial output from the `espflash`
monitor. Not a character inside the `text` blocks has been edited,
including the line fragments and runs of spaces in Capture 3 (see the
notes before it). Everything outside those blocks is commentary. The
firmware was still named `pet-tracker` when these runs were captured, so
its boot banner and console greeting print that name; the firmware now
prints `internet-of-dogs`.

## Provenance

| Item | Value |
| --- | --- |
| Date | `2026-12-17` |
| Firmware source commit | `ec0a009ed973fa6f226f7fcd80a9a172a24109a3`, as in the bring-up log. No file under `firmware/` changed from `ec0a009` through `65ceba9` (`main` when this file was written): PRs #36 and #37 touched only `ROADMAP.md`, `docs/`, and `research/` |
| Builds | Three unprovisioned bench builds, one feature each: `cargo build --release --locked --features <feature>` inside the build image below. No build-time provisioning variables (`PET_TRACKER_*` at the time, now `INTERNET_OF_DOGS_*`); every boot logs `provisioning: none (nothing in flash, no build-time credentials)` |
| Target hardware | The board of the bring-up log: `ESP32-S3` chip revision `v0.2`, 16 MB SPI flash in DIO mode at 40 MHz, a real `AXP2101` PMU (chip id `0x4a`), MAC `28:84:85:39:8f:bc` (printed by `espflash` in Captures 2 and 3) |
| Power | **Samsung 18650** cell connected, and USB-C connected throughout: every heartbeat and wake line reports `Charging (USB)` |
| Build image | `espressif/idf-rust:esp32s3_1.95.0.0@sha256:ee04f9c2bd68543b73ffcccb34c44c328fcadaa2ce3eaf99c17b06671372793a` |
| `espflash` on the host (macOS) | `4.7.0` (used to flash and monitor; as in the bring-up log, it also writes its bundled ESP-IDF `v6.1-829-g9a97f6c54ec` 2nd-stage bootloader) |

The flashed images:

| Feature | ELF size | ELF SHA-256 | App image in `app0`, as printed by `espflash` |
| --- | --- | --- | --- |
| `bench-wdt-test` | `9,641,288 bytes` | `800156921acdc54a0a804225f401881d994c91c1f3e397838677172b511ddf22` | not captured (Capture 1 starts after flashing) |
| `bench-panic-test` | `9,641,184 bytes` | `9fcf9e81b3823bd6188761c5f1471effa70cf95904452baa03cafbe8a4b09b9a` | `706,752 / 3,145,728 bytes` (`22.47%`) |
| `bench-deep-sleep` | `9,636,424 bytes` | `22c7835b5c821447e658d89a5615da3b01244b1121587ef1c33a7fb1ed9d2520` | `706,016 / 3,145,728 bytes` (`22.44%`) |

These builds did not go through `./firmware/scripts/build-esp32s3.sh`, so
there is no `build-report.txt` for them: the app image sizes are the
`App/part. size` lines that `espflash` printed while flashing. The `.stack`
section is `257,968` B in each of the three ELFs (read from their section
headers), the same size as in the bring-up build's `build-report.txt`; the
stack percentages below are of that size.

To reproduce, build each feature inside the build image from the board
crate directory, then flash and monitor from the host as in the bring-up
log:

```sh
# inside the build image, from firmware/boards/lilygo-t-sim7080g-s3
cargo build --release --locked --features bench-wdt-test
# on the host, from firmware/boards/lilygo-t-sim7080g-s3
espflash flash --monitor --chip esp32s3 <path to the ELF built above>
```

and likewise with `bench-panic-test` and `bench-deep-sleep`.

## What these runs verified on physical silicon

### Test 1: `bench-wdt-test`, hardware watchdog reset (M6)

- **Induced hang and reset.** Pressing and releasing `BOOT`, the user
  button on `GPIO0`, made the firmware log `inducing hang to test hardware
  watchdog` and spin in a loop that feeds nothing. The chip was then reset
  by the `TIMG0` MWDT, the 45 s phase watchdog: the ROM reports
  `rst:0x7 (TG0WDT_SYS_RST)`, and the bootloader `PRO CPU has been reset by
  WDT.` and `APP CPU has been reset by WDT.`
- **The next boot.** It reports reset reason `CoreMwdt0`, classified as
  `Watchdog`, and restores `RtcState` from RTC slow memory
  (`RTC state: restored`). `SleepMeta` shows no reset announced by the
  panic handler (`panic_recorded=false`), so the firmware counts the reset
  as a fault: `unannounced Watchdog reset counted as a fault (code 0x0002)`,
  and `1 panic(s) in window, last panic code 0x0002`. `0x0002` is
  `panic_code::WDT_RESET` in `tracker-core`.
- **After the reset.** The board boots normally: every self-test passes
  (`self-tests: all passed`), the empty `config` and `telemetry` stores read
  back, and the bench heartbeat resumes (`#1` to `#4`, up to 30 s of
  uptime).

### Test 2: `bench-panic-test`, panics and the boot-loop breaker (M4), watchdog feeding (M6)

Capture 2 spans four boots of one image:

1. **Flash boot** (`CoreUsbUart`). The `RtcState` left by Test 1 survived
   the reflash and the reset after it:
   `RTC state: restored (boot #0, clock 0 s, 1 panic(s) in window, last panic code 0x0002)`.
   - **Watchdog feeding.** Bench mode then ran for 120 s without a reset
     (`heartbeat #1` at 0 s through `#13` at `uptime=120s`), well past the
     45 s phase watchdog, so the firmware kept feeding it. With Test 1, this
     shows both sides on silicon: fed, the MWDT does not fire; starved, it
     resets the chip. 120 s is below the 300 s RWDT wake ceiling, so the
     ceiling is not exercised by this.
   - **First panic.** A button press and release after `#13` panicked at
     `src/panic.rs:101:5` (`bench-panic-test: user button`), and the handler
     reported `panic code 0x371b recorded in RTC memory at 128 s of uptime
     (1 panic(s) in the boot-loop window)`. The Test 1 fault had been
     recorded at clock 0 s, more than 120 s earlier, so this panic opened a
     new window instead of counting as the second. `0x371b` is
     `panic_location_code("src/panic.rs", 101)`, recomputed for this file.
2. **Second boot** (`CoreSw`): `clock 128 s, 1 panic(s) in window, last
   panic code 0x371b`, and `panic_recorded=true` in `SleepMeta` (the
   handler recorded the panic before it reset the chip). A second press
   panicked at 11 s of uptime (`2 panic(s)`).
3. **Third boot** (`CoreSw`): `clock 139 s, 2 panic(s) in window`. A third
   press panicked at 18 s of uptime (`3 panic(s)`).
4. **Fourth boot: the breaker.** `clock 157 s, 3 panic(s) in window`. The
   three panics fell at clock 128 s, 139 s, and 157 s, within one 120 s
   window, so the breaker tripped:
   `ERROR -   boot loop: 3 panic(s) within 120 s (threshold 3)` and
   `timer-only deep sleep for 900 s, nothing else touched`. Nothing else
   was logged before the sleep: no flash partitions, banner, self-tests,
   or PMU lines. The firmware logged
   `stack high-water observed: 192 B`, and the USB-Serial-JTAG port
   disconnected as the chip entered deep sleep (`20:23:59Z`).

Each panic printed the message, the code, and a backtrace of program
counters; the function names and source lines under each address were
added by the `espflash` monitor from the ELF, not by the firmware. All
three backtraces are identical, from `panic_after_release`
(`src/panic.rs:101`) through `wait_for_next_heartbeat` (`src/main.rs:718`)
to the embassy main task. The ROM reports each panic reset as
`rst:0x3 (RTC_SW_SYS_RST)`. The first two boots also read and cleared a
pending AXP2101 interrupt (`PMU IRQs at boot: cleared bit 4`), a bit the
`axp2101` crate has no name for.

### Test 3: `bench-deep-sleep`, deep sleep, RTC memory, and wake sources (M4)

- **Seven wakes, six deep sleeps.** Wake `#1` (`reset=PowerOn`) and wakes
  `#2` to `#7` (`reset=DeepSleepWake`) each logged one battery reading,
  `panics in window=0`, and `deep sleep for 5 s` before sleeping.
- **`RtcState` across deep sleep.** The wake number is `RtcState`'s boot
  counter and `clock after sleep` its clock, both kept only in RTC slow
  memory. Both continue across all six deep sleeps (`#1` to `#7`, clock
  5 s to 35 s). A wake whose `RtcState` image failed its CRC check would
  fall back to the default state and log `#1` and `clock after sleep=5s`
  again; none did, so there was no CRC fallback on any of the six
  deep-sleep wakes. That conclusion rests on these counters: the per-boot
  `RTC state: restored` lines fall in the part of each wake that was not
  captured (see the notes before Capture 3). Wake `#1` follows a `PowerOn`
  reset and starts from a zero clock and panic count
  (`clock after sleep=5s`, `panics in window=0`).
- **Timer wakes and clock reconciliation.** Wakes `#2` to `#6` each ended a
  full timer sleep: the host saw the port reappear at 21:47:19, :25, :30,
  :36, and :42, 5 or 6 s (in whole seconds) after it dropped. The firmware
  adds the planned 5 s to the clock before sleeping and, on a deep-sleep
  wake, corrects it by the sleep the RTC timer measured, so
  `clock after sleep` advances by the measured sleep: 6, 5, 5, 6, and 6 s
  across these five sleeps (5, 11, 16, 21, 27, 33 s).
- **Early button wake.** `BOOT` (`GPIO0`) was pressed during the sixth
  sleep. Wake `#7` came 2 s into that 5 s sleep (port down at 21:47:42, back
  at 21:47:44), and the reconciled clock advanced 2 s (`33s` to `35s`)
  instead of the full sleep. The capture does not name the wake source:
  the `woken by:` line is logged early in the boot, in the part that was
  not captured. A timer wake cannot come 2 s into a 5 s sleep, and no PMU
  interrupt was pending at that boot (`PMU IRQs at boot: none pending`);
  that it was `GPIO0` rests on the button press. The button had been
  released by the time the firmware read it (`button=released`).
- **Wake pins armed.** Before every sleep, the PMU interrupt sources were
  `PKEY_SHORT | VBUS_REMOVE | VBUS_INSERT` with none pending, and all three
  wake pins were armed for a low level: `GPIO0` (button), `GPIO6` (PMU
  IRQ), and `GPIO3` (modem RI). The anti-wake-storm guard arms a pin only
  if it reads high, so all three read high before each sleep. No wake other
  than `#7` came before its timer, so no armed pin woke the board
  spuriously.
- **Stack high-water.** Every wake logged
  `stack high-water observed: 42192 B` before sleeping. A bench deep-sleep
  wake runs every M1-M6 self-test, so this is the deepest sample the
  monitor took across all of them, about 16.4% of the 257,968 B `.stack`.
  It is a lower bound (the monitor samples the stack at each phase-watchdog
  feed), and it covers no real modem session. The 192 B of Test 2 is the
  breaker path, which runs almost nothing.

### Battery readings across the session

| When | Run | `battery voltage ADC` | `battery=` |
| --- | --- | --- | --- |
| Before Test 1 | Bring-up log, Capture 2 | `3498 mV` | `4% Charging (USB)` |
| A few minutes before Test 2 | Test 1, boot after the watchdog reset | `3563 mV` | `8% Charging (USB)` |
| 20:21 UTC | Test 2, flash boot | `3573 mV` | `9% Charging (USB)`, `10%` from `heartbeat #6` (50 s) |
| About 20:23 UTC | Test 2, boots after the first and second panics | `3579 mV` | `10% Charging (USB)` |
| 21:47 UTC | Test 3, wakes `#1` to `#7` | `3555 mV` to `3557 mV` | `6% Charging (USB)` |

Test 1's time comes from the RTC timer, which counts from power-up: it
reads `1491 s` at Test 1's boot after the reset and `1755 s` at Test 2's
flash boot. Each figure is one reading at boot by the AXP2101, with no
independent meter. While USB charged the cell, the voltage rose from
3498 mV to 3579 mV over the bring-up boot, Test 1, and Test 2. In Test 3,
about 83 minutes after Test 2 ended, it read 3555 mV to 3557 mV and `6%`,
still `Charging (USB)`. What the board did between 20:23:59 and 21:46:08
UTC was not logged, so these runs do not explain the lower reading. These
are a handful of readings, not a measured charging curve.

## What these runs did not verify

These stay open in M4 and M6 of [ROADMAP.md](../ROADMAP.md), along with
everything that [hardware-bringup-boot-log.md](hardware-bringup-boot-log.md)
lists as not verified and these runs do not cover:

- **The queue across a watchdog reset.** After Test 1's reset the
  `telemetry` queue and the `config` store were empty
  (`0 fix(es) pending`, `config store: empty (defaults)`), so the M6 check
  that queued fixes and the config survive a watchdog reset was not
  exercised; only `RtcState` was.
- **Watchdog timing and the wake ceiling.** Capture 1 has no timestamps, so
  the time from the hang to the reset was not measured. The 300 s RWDT
  wake ceiling never fired: bench mode feeds it, and no test starved it.
- **The breaker's sleep and recovery.** The board was put into download
  mode by hand before the 900 s boot-loop sleep ended, so neither the
  length of that sleep nor the recovery after it was observed. A button
  wake from deep sleep with `bench-deep-sleep,bench-panic-test` was not
  run.
- **The 1,000-wake soak.** Six deep sleeps, not 1,000, and each
  deep-sleep wake's `RTC state` line was not captured (see Test 3).
- **The `GPIO6` and `GPIO3` wakes.** Both were armed before every sleep
  but never triggered: no PMU interrupt was pending at any captured boot or
  before any sleep, USB stayed connected throughout, and the modem stayed
  unpowered. The `GPIO0` wake is attributed to the button press, not named
  in the captured log (see Test 3).
- **Power.** No current was measured, in deep sleep or otherwise.
- **Brown-out, OTA update, and rollback.** No supply sag was applied,
  `bench-ota-rollback-test` was not run, and whether the bootloader that
  espflash bundles is built with `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE` is
  still unknown.
- **Modem, network, AXP2101 register readback, flash power cuts.** As in
  the bring-up log: the radio stayed off in every boot
  (`unprovisioned: bench mode, the radio stays off`), no PMU register value
  was read back, and no power was cut during a flash write.
- **The 72 h soak.** Both stack figures come from bench paths only.

## Capture 1: `bench-wdt-test`, induced hang and watchdog reset

The capture starts at the button press, in a bench boot of the
`bench-wdt-test` image whose earlier output was not kept, and ends at the
fourth heartbeat after the reset. It has no `espflash` header and no host
timestamps.

```text
WARN - bench-wdt-test: user button pressed; hanging once it is released
WARN - bench-wdt-test: inducing hang to test hardware watchdog
ESP-ROM:esp32s3-20210327
Build:Mar 27 2021
rst:0x7 (TG0WDT_SYS_RST),boot:0x8 (SPI_FAST_FLASH_BOOT)
Saved PC:0x42026e67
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
W (35) boot.esp32s3: PRO CPU has been reset by WDT.
W (39) boot.esp32s3: APP CPU has been reset by WDT.
I (44) boot: Partition Table:
I (47) boot: ## Label            Usage          Type ST Offset   Length
I (53) boot:  0 otadata          OTA data         01 00 00009000 00002000
I (59) boot:  1 app0             OTA app          00 10 00010000 00300000
I (66) boot:  2 app1             OTA app          00 11 00310000 00300000
I (72) boot:  3 config           Unknown data     01 06 00610000 00010000
I (79) boot:  4 telemetry        Unknown data     01 06 00620000 00100000
E (86) boot: ota data partition invalid and no factory, will try all partitions
I (93) esp_image: segment 0: paddr=00010020 vaddr=3c000020 size=1130ch ( 70412) map
I (118) esp_image: segment 1: paddr=00021334 vaddr=3fc8bd50 size=02d08h ( 11528) load
I (121) esp_image: segment 2: paddr=00024044 vaddr=40378000 size=03d4ch ( 15692) load
I (127) esp_image: segment 3: paddr=00027d98 vaddr=00000000 size=08280h ( 33408)
I (137) esp_image: segment 4: paddr=00030020 vaddr=42020020 size=8c874h (575604) map
I (285) boot: Loaded app from partition at offset 0x10000
INFO - watchdogs armed: phase (TIMG0 MWDT) 45 s, wake ceiling (RWDT) 300 s
INFO - boot: reset Some(CoreMwdt0) (Watchdog), wakeup WakeupReason(EnumSet()), RTC timer 1491 s
INFO -   RTC state: restored (boot #0, clock 0 s, 1 panic(s) in window, last panic code 0x0002)
INFO -   sleep meta: planned 0 s from RTC 0 s, deep_sleep_entered=false panic_recorded=false
WARN -   unannounced Watchdog reset counted as a fault (code 0x0002)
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
INFO - battery voltage ADC: 3563 mV
INFO - PMU IRQs at boot: none pending
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - unprovisioned: bench mode, the radio stays off
INFO - provisioning console: on the USB serial port (`espflash monitor`), type `help`
OK: pet-tracker provisioning console; type `help` (input is not echoed)
INFO - heartbeat #1: uptime=0s button=released battery=8% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #2: uptime=10s button=released battery=8% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #3: uptime=20s button=released battery=8% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #4: uptime=30s button=released battery=8% Charging (USB) tier=Normal mode=Normal
```

## Capture 2: `bench-panic-test`, 120 s of watchdog feeding, three button panics, and the 900 s boot-loop breaker

From `espflash flash --monitor` through the breaker's entry into deep
sleep: the flash boot, 120 s of heartbeats, three button panics, and the
breaker boot. The last line before the sleep runs into the monitor's
`disconnected` message.

```text
[2026-12-17T20:21:16Z INFO ] Serial port: '/dev/cu.usbmodem101'
[2026-12-17T20:21:16Z INFO ] Connecting...
[2026-12-17T20:21:16Z INFO ] Using flash stub
Chip type:         esp32s3 (revision v0.2)
Crystal frequency: 40 MHz
Flash size:        16MB
Features:          WiFi, BLE, Embedded Flash
MAC address:       28:84:85:39:8f:bc
App/part. size:    706,752/3,145,728 bytes, 22.47%
[00:00:02] [========================================]      24/24      0x10000  Verifying... OK!                                              [2026-12-17T20:21:19Z INFO ] Flashing has completed!
Commands:
    CTRL+R    Reset chip
    CTRL+C    Exit

ESP-ROM:esp32s3-20210327
Build:Mar 27 2021
rst:0x15 (USB_UART_CHIP_RESET),boot:0x8 (SPI_FAST_FLASH_BOOT)
Saved PC:0x403781fa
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
I (84) esp_image: segment 0: paddr=00010020 vaddr=3c000020 size=11338h ( 70456) map
I (109) esp_image: segment 1: paddr=00021360 vaddr=3fc8bd50 size=02d08h ( 11528) load
I (113) esp_image: segment 2: paddr=00024070 vaddr=40378000 size=03d4ch ( 15692) load
I (118) esp_image: segment 3: paddr=00027dc4 vaddr=00000000 size=08254h ( 33364)
I (129) esp_image: segment 4: paddr=00030020 vaddr=42020020 size=8c87ch (575612) map
I (276) boot: Loaded app from partition at offset 0x10000
INFO - watchdogs armed: phase (TIMG0 MWDT) 45 s, wake ceiling (RWDT) 300 s
INFO - boot: reset Some(CoreUsbUart) (Other), wakeup WakeupReason(EnumSet()), RTC timer 1755 s
INFO -   RTC state: restored (boot #0, clock 0 s, 1 panic(s) in window, last panic code 0x0002)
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
INFO - battery voltage ADC: 3573 mV
INFO - PMU IRQs at boot: cleared bit 4
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - unprovisioned: bench mode, the radio stays off
INFO - provisioning console: on the USB serial port (`espflash monitor`), type `help`
OK: pet-tracker provisioning console; type `help` (input is not echoed)
INFO - heartbeat #1: uptime=0s button=released battery=9% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #2: uptime=10s button=released battery=9% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #3: uptime=20s button=released battery=9% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #4: uptime=30s button=released battery=9% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #5: uptime=40s button=released battery=9% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #6: uptime=50s button=released battery=10% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #7: uptime=60s button=released battery=10% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #8: uptime=70s button=released battery=10% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #9: uptime=80s button=released battery=10% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #10: uptime=90s button=released battery=10% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #11: uptime=100s button=released battery=10% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #12: uptime=110s button=released battery=10% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #13: uptime=120s button=released battery=10% Charging (USB) tier=Normal mode=Normal
WARN - bench-panic-test: user button pressed; panicking once it is released

====================== PANIC ======================
panicked at src/panic.rs:101:5:
bench-panic-test: user button
panic code 0x371b recorded in RTC memory at 128 s of uptime (1 panic(s) in the boot-loop window)
backtrace:
0x42097add
core::panicking::panic_fmt
    at /home/esp/.rustup/toolchains/esp/lib/rustlib/src/rust/library/core/src/panicking.rs:80
0x42084bbb
lilygo_t_sim7080g_s3::panic::panic_after_release::{closure#0}
    at /work/boards/lilygo-t-sim7080g-s3/src/panic.rs:101
0x4202691b
lilygo_t_sim7080g_s3::wait_for_next_heartbeat::<lilygo_t_sim7080g_s3::flash::PartitionFlash>::{closure#0}
    at /work/boards/lilygo-t-sim7080g-s3/src/main.rs:718
0x4208cc19
lilygo_t_sim7080g_s3::__main::____embassy_main_task::____embassy_main_task_inner_function::{closure#0}
    at /work/boards/lilygo-t-sim7080g-s3/src/main.rs:386
0x420944b2
<embassy_executor::raw::TaskStorage<lilygo_t_sim7080g_s3::__main::____embassy_main_task::____embassy_main_task_inner_function::{closure#0}>>::poll
    at /home/esp/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/embassy-executor-0.10.0/src/raw/mod.rs:253
0x42023d23
<embassy_executor::raw::SyncExecutor>::poll::{closure#0}
    at /home/esp/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/embassy-executor-0.10.0/src/raw/mod.rs:479
0x42023b3d
<esp_rtos::embassy::Executor>::run::<lilygo_t_sim7080g_s3::__main::__xtensa_lx_rt_main::{closure#0}>
    at /home/esp/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/esp-rtos-0.4.0/src/embassy/mod.rs:234
0x42096b4d
lilygo_t_sim7080g_s3::__main::__xtensa_lx_rt_main
    at /work/boards/lilygo-t-sim7080g-s3/src/main.rs:163
0x40378a3a
resetting
ESP-ROM:esp32s3-20210327
Build:Mar 27 2021
rst:0x3 (RTC_SW_SYS_RST),boot:0x8 (SPI_FAST_FLASH_BOOT)
Saved PC:0x40378a55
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
I (83) esp_image: segment 0: paddr=00010020 vaddr=3c000020 size=11338h ( 70456) map
I (109) esp_image: segment 1: paddr=00021360 vaddr=3fc8bd50 size=02d08h ( 11528) load
I (112) esp_image: segment 2: paddr=00024070 vaddr=40378000 size=03d4ch ( 15692) load
I (117) esp_image: segment 3: paddr=00027dc4 vaddr=00000000 size=08254h ( 33364)
I (128) esp_image: segment 4: paddr=00030020 vaddr=42020020 size=8c87ch (575612) map
I (275) boot: Loaded app from partition at offset 0x10000
INFO - watchdogs armed: phase (TIMG0 MWDT) 45 s, wake ceiling (RWDT) 300 s
INFO - boot: reset Some(CoreSw) (Software), wakeup WakeupReason(EnumSet()), RTC timer 1882 s
INFO -   RTC state: restored (boot #0, clock 128 s, 1 panic(s) in window, last panic code 0x371b)
INFO -   sleep meta: planned 0 s from RTC 0 s, deep_sleep_entered=false panic_recorded=true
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
INFO - battery voltage ADC: 3579 mV
INFO - PMU IRQs at boot: cleared bit 4
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - unprovisioned: bench mode, the radio stays off
INFO - provisioning console: on the USB serial port (`espflash monitor`), type `help`
OK: pet-tracker provisioning console; type `help` (input is not echoed)
INFO - heartbeat #1: uptime=0s button=released battery=10% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #2: uptime=10s button=released battery=10% Charging (USB) tier=Normal mode=Normal
WARN - bench-panic-test: user button pressed; panicking once it is released

====================== PANIC ======================
panicked at src/panic.rs:101:5:
bench-panic-test: user button
panic code 0x371b recorded in RTC memory at 11 s of uptime (2 panic(s) in the boot-loop window)
backtrace:
0x42097add
core::panicking::panic_fmt
    at /home/esp/.rustup/toolchains/esp/lib/rustlib/src/rust/library/core/src/panicking.rs:80
0x42084bbb
lilygo_t_sim7080g_s3::panic::panic_after_release::{closure#0}
    at /work/boards/lilygo-t-sim7080g-s3/src/panic.rs:101
0x4202691b
lilygo_t_sim7080g_s3::wait_for_next_heartbeat::<lilygo_t_sim7080g_s3::flash::PartitionFlash>::{closure#0}
    at /work/boards/lilygo-t-sim7080g-s3/src/main.rs:718
0x4208cc19
lilygo_t_sim7080g_s3::__main::____embassy_main_task::____embassy_main_task_inner_function::{closure#0}
    at /work/boards/lilygo-t-sim7080g-s3/src/main.rs:386
0x420944b2
<embassy_executor::raw::TaskStorage<lilygo_t_sim7080g_s3::__main::____embassy_main_task::____embassy_main_task_inner_function::{closure#0}>>::poll
    at /home/esp/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/embassy-executor-0.10.0/src/raw/mod.rs:253
0x42023d23
<embassy_executor::raw::SyncExecutor>::poll::{closure#0}
    at /home/esp/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/embassy-executor-0.10.0/src/raw/mod.rs:479
0x42023b3d
<esp_rtos::embassy::Executor>::run::<lilygo_t_sim7080g_s3::__main::__xtensa_lx_rt_main::{closure#0}>
    at /home/esp/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/esp-rtos-0.4.0/src/embassy/mod.rs:234
0x42096b4d
lilygo_t_sim7080g_s3::__main::__xtensa_lx_rt_main
    at /work/boards/lilygo-t-sim7080g-s3/src/main.rs:163
0x40378a3a
resetting
ESP-ROM:esp32s3-20210327
Build:Mar 27 2021
rst:0x3 (RTC_SW_SYS_RST),boot:0x8 (SPI_FAST_FLASH_BOOT)
Saved PC:0x40378a55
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
I (83) esp_image: segment 0: paddr=00010020 vaddr=3c000020 size=11338h ( 70456) map
I (109) esp_image: segment 1: paddr=00021360 vaddr=3fc8bd50 size=02d08h ( 11528) load
I (112) esp_image: segment 2: paddr=00024070 vaddr=40378000 size=03d4ch ( 15692) load
I (117) esp_image: segment 3: paddr=00027dc4 vaddr=00000000 size=08254h ( 33364)
I (128) esp_image: segment 4: paddr=00030020 vaddr=42020020 size=8c87ch (575612) map
I (275) boot: Loaded app from partition at offset 0x10000
INFO - watchdogs armed: phase (TIMG0 MWDT) 45 s, wake ceiling (RWDT) 300 s
INFO - boot: reset Some(CoreSw) (Software), wakeup WakeupReason(EnumSet()), RTC timer 1895 s
INFO -   RTC state: restored (boot #0, clock 139 s, 2 panic(s) in window, last panic code 0x371b)
INFO -   sleep meta: planned 0 s from RTC 0 s, deep_sleep_entered=false panic_recorded=true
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
INFO - battery voltage ADC: 3579 mV
INFO - PMU IRQs at boot: none pending
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - unprovisioned: bench mode, the radio stays off
INFO - provisioning console: on the USB serial port (`espflash monitor`), type `help`
OK: pet-tracker provisioning console; type `help` (input is not echoed)
INFO - heartbeat #1: uptime=0s button=released battery=10% Charging (USB) tier=Normal mode=Normal
INFO - heartbeat #2: uptime=10s button=released battery=10% Charging (USB) tier=Normal mode=Normal
WARN - bench-panic-test: user button pressed; panicking once it is released

====================== PANIC ======================
panicked at src/panic.rs:101:5:
bench-panic-test: user button
panic code 0x371b recorded in RTC memory at 18 s of uptime (3 panic(s) in the boot-loop window)
backtrace:
0x42097add
core::panicking::panic_fmt
    at /home/esp/.rustup/toolchains/esp/lib/rustlib/src/rust/library/core/src/panicking.rs:80
0x42084bbb
lilygo_t_sim7080g_s3::panic::panic_after_release::{closure#0}
    at /work/boards/lilygo-t-sim7080g-s3/src/panic.rs:101
0x4202691b
lilygo_t_sim7080g_s3::wait_for_next_heartbeat::<lilygo_t_sim7080g_s3::flash::PartitionFlash>::{closure#0}
    at /work/boards/lilygo-t-sim7080g-s3/src/main.rs:718
0x4208cc19
lilygo_t_sim7080g_s3::__main::____embassy_main_task::____embassy_main_task_inner_function::{closure#0}
    at /work/boards/lilygo-t-sim7080g-s3/src/main.rs:386
0x420944b2
<embassy_executor::raw::TaskStorage<lilygo_t_sim7080g_s3::__main::____embassy_main_task::____embassy_main_task_inner_function::{closure#0}>>::poll
    at /home/esp/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/embassy-executor-0.10.0/src/raw/mod.rs:253
0x42023d23
<embassy_executor::raw::SyncExecutor>::poll::{closure#0}
    at /home/esp/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/embassy-executor-0.10.0/src/raw/mod.rs:479
0x42023b3d
<esp_rtos::embassy::Executor>::run::<lilygo_t_sim7080g_s3::__main::__xtensa_lx_rt_main::{closure#0}>
    at /home/esp/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/esp-rtos-0.4.0/src/embassy/mod.rs:234
0x42096b4d
lilygo_t_sim7080g_s3::__main::__xtensa_lx_rt_main
    at /work/boards/lilygo-t-sim7080g-s3/src/main.rs:163
0x40378a3a
resetting
ESP-ROM:esp32s3-20210327
Build:Mar 27 2021
rst:0x3 (RTC_SW_SYS_RST),boot:0x8 (SPI_FAST_FLASH_BOOT)
Saved PC:0x40378a5b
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
I (83) esp_image: segment 0: paddr=00010020 vaddr=3c000020 size=11338h ( 70456) map
I (109) esp_image: segment 1: paddr=00021360 vaddr=3fc8bd50 size=02d08h ( 11528) load
I (112) esp_image: segment 2: paddr=00024070 vaddr=40378000 size=03d4ch ( 15692) load
I (117) esp_image: segment 3: paddr=00027dc4 vaddr=00000000 size=08254h ( 33364)
I (128) esp_image: segment 4: paddr=00030020 vaddr=42020020 size=8c87ch (575612) map
I (275) boot: Loaded app from partition at offset 0x10000
INFO - watchdogs armed: phase (TIMG0 MWDT) 45 s, wake ceiling (RWDT) 300 s
INFO - boot: reset Some(CoreSw) (Software), wakeup WakeupReason(EnumSet()), RTC timer 1914 s
INFO -   RTC state: restored (boot #0, clock 157 s, 3 panic(s) in window, last panic code 0x371b)
INFO -   sleep meta: planned 0 s from RTC 0 s, deep_sleep_entered=false panic_recorded=true
ERROR -   boot loop: 3 panic(s) within 120 s (threshold 3)
ERROR - boot loop (last panic code 0x371b): timer-only deep sleep for 900 s, nothing else touched
INFO - stack high-water observed: 192 B[2026-12-17T20:23:59Z WARN ] Serial port /dev/cu.usbmodem101 disconnected, waiting for it to reappear
```

## Capture 3: `bench-deep-sleep`, seven wakes, 5 s timer sleeps, an early `GPIO0` wake, and RTC clock reconciliation

From flashing to the start of an eighth wake. Notes for reading it:

- After flashing, the chip came up in ROM download mode
  (`boot:0x23 (DOWNLOAD(USB/UART0))`, `waiting for download`), so the new
  image did not start then. At 21:47:13 the port dropped and reappeared,
  and the firmware's first boot (wake `#1`) reports `reset=PowerOn`; the
  capture does not record what caused that reset.
- The USB-Serial-JTAG port disconnects in deep sleep and re-enumerates on
  wake, and macOS re-attaches `/dev/cu.usbmodem101` only after the wake has
  started. Each wake's output therefore begins partway through: the ROM and
  bootloader lines, the `boot:`, `woken by:`, and `RTC state:` lines, and
  part of the banner are missing, and the first line of a wake can be a
  fragment (such as `GPIO38` or `3300 mV`).
- The runs of leading spaces on some lines are terminal artifacts of the
  copy, kept as captured. The last line of each wake runs into the
  monitor's `disconnected` message.
- The capture ends mid-line at 21:47:50, at the start of the reconnect
  message for an eighth wake, 6 s into the seventh sleep. Nothing of that
  wake was kept, and it is not counted above.

```text
[2026-12-17T21:46:08Z INFO ] Serial port: '/dev/cu.usbmodem101'
[2026-12-17T21:46:08Z INFO ] Connecting...
[2026-12-17T21:46:08Z INFO ] Using flash stub
Chip type:         esp32s3 (revision v0.2)
Crystal frequency: 40 MHz
Flash size:        16MB
Features:          WiFi, BLE, Embedded Flash
MAC address:       28:84:85:39:8f:bc
App/part. size:    706,016/3,145,728 bytes, 22.44%
[2026-12-17T21:46:09Z INFO ] Flashing has completed!
Commands:
    CTRL+R    Reset chip
    CTRL+C    Exit

ESP-ROM:esp32s3-20210327
Build:Mar 27 2021
rst:0x15 (USB_UART_CHIP_RESET),boot:0x23 (DOWNLOAD(USB/UART0))
Saved PC:0x40378210
waiting for download
[2026-12-17T21:47:13Z WARN ] Serial port /dev/cu.usbmodem101 disconnected, waiting for it to reappear
                                                                                                     [2026-12-17T21:47:13Z WARN ] Serial port /dev/cu.usbmodem101 reconnected
                                   GPIO38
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
INFO - battery voltage ADC: 3556 mV
INFO - PMU IRQs at boot: none pending
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - unprovisioned: bench mode, the radio stays off
INFO - bench deep-sleep wake #1: reset=PowerOn button=released battery=6% Charging (USB) clock after sleep=5s panics in window=0
INFO - PMU IRQ wake sources: PKEY_SHORT | VBUS_REMOVE | VBUS_INSERT
INFO - PMU IRQs before sleep: none pending
INFO - wake pin user button (GPIO0): armed (low level)
INFO - wake pin PMU IRQ (GPIO6): armed (low level)
INFO - wake pin modem RI (GPIO3): armed (low level)
INFO - deep sleep for 5 s (boot #1, clock 5 s at wake)
INFO - stack high-water observed: 42192 B[2026-12-17T21:47:14Z WARN ] Serial port /dev/cu.usbmodem101 disconnected, waiting for it to reappear
 [2026-12-17T21:47:19Z WARN ] Serial port /dev/cu.usbmodem101 reconnected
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
INFO - battery voltage ADC: 3555 mV
INFO - PMU IRQs at boot: none pending
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - unprovisioned: bench mode, the radio stays off
INFO - bench deep-sleep wake #2: reset=DeepSleepWake button=released battery=6% Charging (USB) clock after sleep=11s panics in window=0
INFO - PMU IRQ wake sources: PKEY_SHORT | VBUS_REMOVE | VBUS_INSERT
INFO - PMU IRQs before sleep: none pending
INFO - wake pin user button (GPIO0): armed (low level)
INFO - wake pin PMU IRQ (GPIO6): armed (low level)
INFO - wake pin modem RI (GPIO3): armed (low level)
INFO - deep sleep for 5 s (boot #2, clock 11 s at wake)
INFO - stack high-water observed: 42192 B[2026-12-17T21:47:19Z WARN ] Serial port /dev/cu.usbmodem101 disconnected, waiting for it to reappear
 [2026-12-17T21:47:25Z WARN ] Serial port /dev/cu.usbmodem101 reconnected
                                                                         level shifter: ESP32-S3 <-> SIM7080G UART level shifter [must stay on]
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
INFO - battery voltage ADC: 3556 mV
INFO - PMU IRQs at boot: none pending
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - unprovisioned: bench mode, the radio stays off
INFO - bench deep-sleep wake #3: reset=DeepSleepWake button=released battery=6% Charging (USB) clock after sleep=16s panics in window=0
INFO - PMU IRQ wake sources: PKEY_SHORT | VBUS_REMOVE | VBUS_INSERT
INFO - PMU IRQs before sleep: none pending
INFO - wake pin user button (GPIO0): armed (low level)
INFO - wake pin PMU IRQ (GPIO6): armed (low level)
INFO - wake pin modem RI (GPIO3): armed (low level)
INFO - deep sleep for 5 s (boot #3, clock 16 s at wake)
INFO - stack high-water observed: 42192 B[2026-12-17T21:47:25Z WARN ] Serial port /dev/cu.usbmodem101 disconnected, waiting for it to reappear
 [2026-12-17T21:47:30Z WARN ] Serial port /dev/cu.usbmodem101 reconnected
                                                                         3300 mV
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
INFO - battery voltage ADC: 3556 mV
INFO - PMU IRQs at boot: none pending
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - unprovisioned: bench mode, the radio stays off
INFO - bench deep-sleep wake #4: reset=DeepSleepWake button=released battery=6% Charging (USB) clock after sleep=21s panics in window=0
INFO - PMU IRQ wake sources: PKEY_SHORT | VBUS_REMOVE | VBUS_INSERT
INFO - PMU IRQs before sleep: none pending
INFO - wake pin user button (GPIO0): armed (low level)
INFO - wake pin PMU IRQ (GPIO6): armed (low level)
INFO - wake pin modem RI (GPIO3): armed (low level)
INFO - deep sleep for 5 s (boot #4, clock 21 s at wake)
INFO - stack high-water observed: 42192 B[2026-12-17T21:47:31Z WARN ] Serial port /dev/cu.usbmodem101 disconnected, waiting for it to reappear
 [2026-12-17T21:47:36Z WARN ] Serial port /dev/cu.usbmodem101 reconnected
                                                                         3300 mV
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
INFO - battery voltage ADC: 3556 mV
INFO - PMU IRQs at boot: none pending
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - unprovisioned: bench mode, the radio stays off
INFO - bench deep-sleep wake #5: reset=DeepSleepWake button=released battery=6% Charging (USB) clock after sleep=27s panics in window=0
INFO - PMU IRQ wake sources: PKEY_SHORT | VBUS_REMOVE | VBUS_INSERT
INFO - PMU IRQs before sleep: none pending
INFO - wake pin user button (GPIO0): armed (low level)
INFO - wake pin PMU IRQ (GPIO6): armed (low level)
INFO - wake pin modem RI (GPIO3): armed (low level)
INFO - deep sleep for 5 s (boot #5, clock 27 s at wake)
INFO - stack high-water observed: 42192 B[2026-12-17T21:47:37Z WARN ] Serial port /dev/cu.usbmodem101 disconnected, waiting for it to reappear
 [2026-12-17T21:47:42Z WARN ] Serial port /dev/cu.usbmodem101 reconnected
                                                                         pin map:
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
INFO - battery voltage ADC: 3557 mV
INFO - PMU IRQs at boot: none pending
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - unprovisioned: bench mode, the radio stays off
INFO - bench deep-sleep wake #6: reset=DeepSleepWake button=released battery=6% Charging (USB) clock after sleep=33s panics in window=0
INFO - PMU IRQ wake sources: PKEY_SHORT | VBUS_REMOVE | VBUS_INSERT
INFO - PMU IRQs before sleep: none pending
INFO - wake pin user button (GPIO0): armed (low level)
INFO - wake pin PMU IRQ (GPIO6): armed (low level)
INFO - wake pin modem RI (GPIO3): armed (low level)
INFO - deep sleep for 5 s (boot #6, clock 33 s at wake)
INFO - stack high-water observed: 42192 B[2026-12-17T21:47:42Z WARN ] Serial port /dev/cu.usbmodem101 disconnected, waiting for it to reappear
 [2026-12-17T21:47:44Z WARN ] Serial port /dev/cu.usbmodem101 reconnected
                                                                         power domains (AXP2101 @ 0x34):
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
INFO - battery voltage ADC: 3557 mV
INFO - PMU IRQs at boot: none pending
INFO - config store: empty (defaults)
INFO - config store: no CA certificate
INFO - telemetry queue: 0 fix(es) pending
INFO - wake-cycle dry run: tier=Normal mode=Normal gnss=Fixed { timeout_s: 90 } queue=Stored(Stored) flush=Drained accepted=1 queued_after=0 next_sleep=300s config v0 device 00000000-0000-0000-0000-000000000000
INFO - wake-cycle dry run self-test: ok
INFO - unprovisioned: bench mode, the radio stays off
INFO - bench deep-sleep wake #7: reset=DeepSleepWake button=released battery=6% Charging (USB) clock after sleep=35s panics in window=0
INFO - PMU IRQ wake sources: PKEY_SHORT | VBUS_REMOVE | VBUS_INSERT
INFO - PMU IRQs before sleep: none pending
INFO - wake pin user button (GPIO0): armed (low level)
INFO - wake pin PMU IRQ (GPIO6): armed (low level)
INFO - wake pin modem RI (GPIO3): armed (low level)
INFO - deep sleep for 5 s (boot #7, clock 35 s at wake)
INFO - stack high-water observed: 42192 B[2026-12-17T21:47:44Z WARN ] Serial port /dev/cu.usbmodem101 disconnected, waiting for it to reappear
 [2026-12-17T21:47:50Z WARN ] S
```
