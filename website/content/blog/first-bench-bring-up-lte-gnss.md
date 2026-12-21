+++
title = "First bench bring-up: LTE Cat-M1 attach and outdoor GNSS fix on the LILYGO T-SIM7080G-S3"
description = "The Rust collar firmware has started running on real hardware. Over two days of bench runs on one LILYGO T-SIM7080G-S3, it passed its on-target self-tests, attached to LTE Cat-M1, and got its first outdoor GNSS fix. The runs also caught two wrong assumptions."
date = 2026-12-20
[taxonomies]
tags = ["hardware", "firmware", "rust", "bring-up"]
+++

Until mid-December 2026, the Internet of Dogs collar firmware had run only on the host, against simulators, and through a cross-compiled Xtensa build in Docker. Then it started running on one physical **LILYGO T-SIM7080G-S3** dev kit. This post summarizes what those first bench runs verified, what they caught, and what has not run on silicon yet.

<!-- more -->

## The hardware and the firmware

The prototype collar is built on an off-the-shelf dev kit, the LILYGO T-SIM7080G-S3:

- an **ESP32-S3** microcontroller;
- a **SIMCom SIM7080G** modem for LTE-M, NB-IoT, and GNSS;
- an **AXP2101** power-management IC that charges the battery and switches the rails.

The firmware is Rust `#![no_std]` on `esp-hal` and `esp-rtos` with the Embassy executor. It has no heap and no `unsafe`, and the panic-family lints are denied. Every boot runs one wake cycle and returns to deep sleep, keeping a small CRC-protected state in RTC slow memory. Two hardware watchdogs bound each wake, and a panic handler feeds a boot-loop breaker.

The software for firmware milestones M0–M6 had already landed and been verified on the host. The question for bring-up was simple: does it behave the same way on silicon?

## How the runs were done

These are bench runs, done by hand on a single board, not in CI. Each one has a log in the repository that keeps the verbatim serial capture, its provenance, and, just as important, what the run did **not** verify:

- [First boot](https://github.com/lambdaclass/internet-of-dogs/blob/main/docs/hardware-bringup-boot-log.md) (2026-12-17)
- [Bench feature tests](https://github.com/lambdaclass/internet-of-dogs/blob/main/docs/hardware-bench-tests.md) (2026-12-17)
- [Modem diagnostic](https://github.com/lambdaclass/internet-of-dogs/blob/main/docs/hardware-modem-diagnostic.md) (2026-12-18)

## Day one: boot, power, storage, and recovery

On the **first boot**, every M1–M6 on-target self-test passed. The real AXP2101 (chip id `0x4a`) initialized and charged an 18650 cell from USB, the SPI flash partitions mounted, and `RtcState` survived a console `reboot`.

The **bench feature tests** then exercised the recovery paths, which matter most for a device that has to keep running unattended on a dog:

- **Hardware watchdog:** the `TIMG0` MWDT reset the chip out of an induced hang.
- **Boot-loop breaker:** three panics within 120 s put the board into the 900 s boot-loop sleep, instead of letting it crash and reboot in a tight loop.
- **Deep sleep:** six consecutive 5 s deep sleeps kept `RtcState`, with timer wakes and `GPIO0` button wakes reconciled against the RTC timer.
- **Stack headroom:** the stack high-water mark on a full bench wake was 42,192 B.

## Day two: the modem

The **modem diagnostic** brought up the cellular and GNSS side of the SIM7080G, together with an AXP2101 register readback.

| Check | Result |
| --- | --- |
| LTE Cat-M1 registration (Movistar Argentina SIM, band 28) | 36.6 s indoors, 1.7 s outdoors |
| PDP context activation | 369 ms indoors, 442 ms outdoors |
| First outdoor GNSS fix | TTFF 28.0 s, 6 satellites in view, horizontal accuracy (HPA) down to 15.9 m |

Two caveats keep these numbers honest. They come from one board, one SIM, and one location, so they are single observations, not benchmarks. And the 28.0 s time to first fix is one sample, not a characterized TTFF figure.

## Two wrong assumptions, caught by silicon

The most valuable output of the modem runs was not a number. The runs caught two assumptions in the code that host tests could not have caught, because the tests encoded the same assumptions. Both are fixed in code since:

1. **The BLDO1 rail sits at 1800 mV, not 3300 mV.** The firmware had assumed 3300 mV for this AXP2101 output. The register readback on the real board showed otherwise.
2. **The SIM7080G sends an 18-field `+CGNSINF` line, not a 21-field one.** The GNSS parser had expected the longer layout.

This is the point of bring-up logs that record what each run did and did not check: a simulator only knows what you told it, and the hardware is the final oracle.

## What has not run on silicon yet

Plenty. The bench runs stop short of the collar's actual job, which is uploading fixes over cellular. Not yet run on the physical board:

- the production `ModemSession` path, and any data over the PDP context, so **no HTTP/TLS upload over cellular yet**;
- an OTA update or rollback;
- power profiling (battery life is still a model estimate);
- physical power cuts during flash writes;
- the 1,000-wake and 72 h soaks.

In other words, the physical collar has a GNSS fix, but it has not uploaded one to the backend yet. That provisioned cellular upload wake loop on silicon is the main item still pending.

## About the enclosure

You may have seen our concept render of a black enclosure for this board. It is exactly that: a **concept render, not a photograph**. The [dev-kit prototype enclosure](https://github.com/lambdaclass/internet-of-dogs/blob/main/hardware/enclosure/prototype/README.md) is an OpenSCAD draft for the LILYGO T-SIM7080G-S3 and an 18650 cell, about 117 x 39 x 46 mm from its CAD parameters. It has not been printed or fit-checked, and it is meant for bench work and early trials. The real collar form factor comes with a custom PCB in a compact IP67 housing, milestone H2 in the [roadmap](https://github.com/lambdaclass/internet-of-dogs/blob/main/ROADMAP.md).

If you have experience with low-power GNSS, cellular IoT, or battery-powered wearables, we would love your input: [open an issue](https://github.com/lambdaclass/internet-of-dogs/issues).
