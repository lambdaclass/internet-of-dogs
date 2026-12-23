//! internet-of-dogs collar firmware for the LILYGO T-SIM7080G-S3.
//!
//! Milestone 6: field robustness. One wake per boot (in Live mode, a chain
//! of wake cycles with the modem kept warm, see [`run_wake`]), deep sleep in
//! between, the controller's [`RtcState`] kept across both in RTC slow
//! memory, the collar's identity read from flash, two hardware watchdogs
//! and dual-slot OTA updates with automatic rollback.
//!
//! 1. Initialise the stack monitor ([`stack`]), esp-hal, start the esp-rtos
//!    scheduler and Embassy executor.
//! 2. Take the RTC timer and arm the watchdogs ([`watchdog`]: the 45 s
//!    phase watchdog fed at every progress boundary, and the 300 s wake
//!    ceiling no provisioned wake can feed), then the low-power controller
//!    and the wake pins ([`sleep::WakePins`]: user button GPIO0, PMU `IRQ`
//!    GPIO6, modem `RI` GPIO3).
//! 3. Inspect the boot ([`sleep::inspect_boot`]): reset reason and wake
//!    source; the [`RtcState`] and `SleepMeta` images in RTC slow memory
//!    ([`rtc_mem`]); the clock reconciled with the RTC timer after a deep
//!    sleep (an early wake cannot shorten an upload backoff); an unannounced
//!    watchdog or brown-out reset (`SysBrownOut`) counted like a panic.
//! 4. Boot-loop breaker: after three panics within 120 s
//!    ([`panic`] records each one in RTC memory), sleep 900 s on the timer
//!    alone, before any other peripheral is touched.
//! 5. Mount the real SPI flash ([`flash`]): the `config` and `telemetry`
//!    partitions, the `ConfigStore` and the `TelemetryQueue` (read-only),
//!    and the OTA layout; read `otadata` ([`ota::OtaBootGate`]): the
//!    running slot, its sequence and state.
//! 6. Resolve the [`provisioning`]: the `ProvisioningData` record in flash
//!    first, the `INTERNET_OF_DOGS_*` build environment as a fallback. This
//!    decides whether the wake is lean, so a flash-provisioned collar skips
//!    the self-tests on its deep-sleep wakes exactly like a build-time one,
//!    unless the running image is a new OTA image awaiting verification,
//!    which always boots in full.
//! 7. Log the banner (compact on a provisioned deep-sleep wake) and the
//!    provisioning with its source (the bearer token is always redacted).
//! 8. Self-tests on target ([`self_test`]: codecs, the drivers over their
//!    simulators, the M4 clock, panic-code and breaker logic, the AXP2101
//!    interrupt registers, the M5 provisioning store, console and CA sync,
//!    the M6 OTA lifecycle and modem download) and a wake-cycle dry run on
//!    RAM flash. Skipped on a provisioned collar's deep-sleep wakes, which
//!    keep the radio-off time short.
//! 9. Bring up the real AXP2101 (`Axp2101::init_t_sim7080g_s3`: battery ADC
//!    on, level shifter on, modem `DC3` and GNSS antenna `BLDO2` off and
//!    preset, microSD off; `DC1` is never touched), then log and clear its
//!    pending interrupts (they tell why GPIO6 woke the collar).
//! 10. OTA boot gate ([`ota::OtaBootGate::confirm`]): an image awaiting
//!     verification is marked `Valid` if every self-test passed, the PMU
//!     came up and the stores mounted; otherwise it is marked `Invalid` and
//!     the chip resets into the previous image.
//! 11. Then, depending on the provisioning:
//!     - **Provisioned** (flash or build time, PMU initialised, flash
//!       mounted): after a wake by the user button with USB power present,
//!       a maintenance window serves the provisioning console
//!       ([`console_io`]) until 60 s pass without input. Then the stored CA
//!       certificate is synced to the modem if it changed ([`ca_sync`]),
//!       one `tracker_core::run_wake_cycle` runs with the real PMU battery
//!       reader, the real SIM7080G ([`modem_hw`]) through
//!       `sim7080g::ModemSession`, and the flash-backed queue and config
//!       store; a configuration update is persisted (and already sized
//!       this very sleep). In Live mode, while the cycle got a fix and
//!       `tracker_core::live_warm_decision` allows it, the modem is parked
//!       idle with `DC3` on instead (GNSS antenna off, data session
//!       detached), the chip waits out the rest of the interval and runs the
//!       next cycle in the same boot with a hot GNSS start. Then the modem
//!       is powered off (rails cut directly if it does not confirm); the
//!       modem pins are isolated; then
//!       [`sleep::enter_deep_sleep`] for the controller's `next_sleep_s`
//!       (the stack high-water mark logged and both watchdogs disabled
//!       right before the sleep).
//!     - **Unprovisioned** or anything missing: bench mode. A 10 s heartbeat
//!       reports uptime, the user button, the battery tier (with hysteresis)
//!       and the effective tracking mode, and the provisioning console
//!       answers on USB-Serial-JTAG in between. No modem pin is driven and
//!       the radio is never powered. Feature `bench-deep-sleep`
//!       (unprovisioned only, no console) replaces the heartbeat with a 5 s
//!       deep-sleep loop; feature `bench-panic-test` panics on a button
//!       press, to exercise the panic handler and the breaker;
//!       `bench-wdt-test` hangs on a button press, to exercise the phase
//!       watchdog. `bench-ota-rollback-test` fails the OTA gate on purpose.
//!     - Feature `bench-modem-test` (any provisioning, PMU present): the live
//!       AXP2101 + SIM7080G diagnostic ([`modem_diag`]) instead of either,
//!       then bench mode (never a wake, never a deep sleep).
//!     - Feature `bench-at-trace` (any provisioning) changes none of this: it
//!       logs the modem's AT traffic, with the bearer token redacted.

#![no_std]
#![no_main]

mod board;
mod ca_sync;
mod console_io;
mod flash;
#[cfg(feature = "bench-modem-test")]
mod modem_diag;
mod modem_hw;
mod ota;
mod panic;
mod provisioning;
mod rtc_mem;
mod self_test;
mod sleep;
mod stack;
mod watchdog;

use core::cell::RefCell;

use axp2101::{Axp2101, BatteryStatus, ControllableRail};
use embassy_executor::Spawner;
use embassy_sync::mutex::Mutex;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embedded_storage_async::nor_flash::MultiwriteNorFlash;
use esp_hal::clock::CpuClock;
use esp_hal::gpio::{Input, Pin};
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::peripherals::{GPIO7, GPIO15, I2C0};
use esp_hal::rtc_cntl::sleep::LowPower;
use esp_hal::rtc_cntl::{Rtc, Rwdt};
use esp_hal::timer::timg::TimerGroup;
use esp_hal::uart::ConfigError;
use esp_storage::FlashStorage;
use log::{error, info, warn};
use sim7080g::state::StateKind;
use sim7080g::{
    CellularConfig, Modem, ModemControl, ModemSession, ModemSlot, SessionSettings, Transport,
};
use storage::console::{ConsoleAction, ProvisioningConsole};
use storage::{
    CaSyncStatus, ConfigStore, MAX_STORED_CA_PEM_BYTES, QueueStats, RecordKind, StorageError,
    StoredRecordHeader, TelemetryQueue,
};
use tracker_core::cycle::FlushStatus;
use tracker_core::ports::{BatteryReader, WakeClock};
use tracker_core::{
    BatteryPercent, BatterySnapshot, BatteryTier, DeviceConfig, LiveWarmDecision, ResetCause,
    RtcState, TrackingMode, WakePorts, WakeSummary, classify_battery_tier_with_hysteresis,
    effective_mode, live_warm_decision, run_wake_cycle,
};

use crate::ca_sync::CaSync;
use crate::console_io::{ConsoleIo, POLL_PERIOD, WindowOutcome};
use crate::flash::{OtaPartitions, PartitionFlash, SharedFlash};
use crate::modem_hw::{BoardModemControl, ModemPins, ModemUart, PMU_TIMEOUT, Pmu, SharedPmu};
use crate::ota::{FirmwareInfo, OtaBootGate};
use crate::provisioning::{Provisioning, RuntimeCredentials};
use crate::sleep::{BootReport, SleepControl, WakePins};
use crate::stack::StackMonitor;
use crate::watchdog::{AttendedWatchdogs, Watchdogs};

// Application descriptor required by the ESP-IDF second-stage bootloader.
esp_bootloader_esp_idf::esp_app_desc!();

/// Interval between bench-mode heartbeat log lines.
const HEARTBEAT_PERIOD: Duration = Duration::from_secs(10);

/// `bench-deep-sleep`: the sleep between two bench wakes, seconds.
const BENCH_SLEEP_S: u32 = 5;

/// Upper bound for the whole AXP2101 bring-up (about twenty transactions).
const PMU_INIT_TIMEOUT: Duration = Duration::from_millis(500);

// The SIM7080G driver is generic over `embedded-io-async` 0.7; esp-hal 1.2.3
// implements those traits for its async UART (feature `unstable`). This
// fails to compile if the versions ever diverge.
const _: () = {
    const fn assert_transport<T: sim7080g::Transport>() {}
    assert_transport::<ModemUart<'static>>();
};

/// The flash-backed durable stores.
struct Stores<'f, 'd> {
    config: ConfigStore<PartitionFlash<'f, 'd>>,
    queue: TelemetryQueue<PartitionFlash<'f, 'd>>,
}

/// The modem in whichever state it is, shared by the wake's port adapters.
type BoardModemSlot<'p> = RefCell<ModemSlot<ModemUart<'p>, BoardModemControl<'p>>>;

#[esp_rtos::main]
async fn main(_spawner: Spawner) -> ! {
    StackMonitor::init();
    esp_println::logger::init_logger_from_env();

    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    // `esp_hal::init` disabled every watchdog; both layers are armed again
    // before anything that could hang.
    let mut rtc_timer = Rtc::new(peripherals.RTC_TIMER);
    let watchdogs = Watchdogs::arm(timg0.wdt, &mut rtc_timer.rwdt);
    let lpwr = LowPower::new(peripherals.LPWR);
    let wake_pins = WakePins::new(peripherals.GPIO0, peripherals.GPIO6, peripherals.GPIO3);

    let (mut rtc, boot) = sleep::inspect_boot(&rtc_timer, &wake_pins);
    boot.log(&rtc);
    if boot.boot_looping {
        sleep::enter_boot_loop_sleep(
            SleepControl {
                lpwr,
                rtc: &mut rtc_timer,
                watchdogs: &watchdogs,
            },
            rtc,
        );
    }
    watchdogs.feed();

    // The provisioning lives in the `config` partition and decides how lean
    // this wake is, so the stores are mounted (read-only) first.
    let flash: SharedFlash<'static> = RefCell::new(FlashStorage::new(peripherals.FLASH));
    let (mut stores, ota_partitions) = mount_stores(&flash, &watchdogs);
    let ota_gate = match ota_partitions {
        Some(partitions) => OtaBootGate::inspect(&flash, partitions, &watchdogs).await,
        None => None,
    };
    let firmware = ota_gate
        .as_ref()
        .map_or_else(FirmwareInfo::without_ota, OtaBootGate::firmware_info);
    let verifying = ota_gate
        .as_ref()
        .is_some_and(OtaBootGate::awaiting_verification);
    let provisioning =
        provisioning::resolve(stores.as_mut().map(|stores| &mut stores.config)).await;
    let lean_wake = provisioning.credentials().is_some()
        && boot.cause == ResetCause::DeepSleepWake
        && !verifying;
    log_banner(&provisioning, lean_wake, &firmware);
    watchdogs.feed();
    let mut all_self_tests_ok = true;
    if lean_wake {
        info!("provisioned deep-sleep wake: self-tests and dry run skipped");
    } else {
        if verifying {
            info!("OTA: new image awaiting verification: full boot, the self-tests are its gate");
        }
        all_self_tests_ok = run_self_tests(&watchdogs).await;
    }
    watchdogs.feed();

    let (pmu, pmu_ready) =
        bring_up_pmu(peripherals.I2C0, peripherals.GPIO15, peripherals.GPIO7).await;
    let pmu: Option<SharedPmu> = pmu.map(Mutex::new);
    if let Some(pmu) = pmu.as_ref() {
        sleep::clear_pmu_irqs(pmu, "at boot").await;
    }
    watchdogs.feed();

    let stored_config = match stores.as_mut() {
        Some(stores) => verify_stores(stores).await,
        None => None,
    };

    let tier = if lean_wake {
        rtc.last_battery_tier
    } else {
        let (tier, drained) = dry_run_wake(&mut PmuBattery(pmu.as_ref())).await;
        all_self_tests_ok &= drained;
        tier
    };
    watchdogs.feed();

    // The OTA health gate: a new image is confirmed only after everything
    // above succeeded; a failed one resets into the previous image here.
    if let Some(gate) = ota_gate.as_ref() {
        let healthy = all_self_tests_ok && pmu_ready && stores.is_some();
        if gate.awaiting_verification() && !healthy {
            error!(
                "OTA: health gates failed (self-tests ok={all_self_tests_ok}, PMU ready={pmu_ready}, \
                 stores mounted={})",
                stores.is_some()
            );
        }
        gate.confirm(&flash, &watchdogs, healthy, &mut rtc_timer.rwdt)
            .await;
    }

    let mut modem_pins = ModemPins::new(
        peripherals.UART1,
        peripherals.GPIO4,
        peripherals.GPIO5,
        peripherals.GPIO41,
        peripherals.GPIO42,
    );
    let mut console = ConsoleIo::new(peripherals.USB_DEVICE);

    let firmware = firmware.as_str();

    // `bench-modem-test`: the live modem diagnostic on every boot, whatever
    // the provisioning, then bench mode: never a wake, never a deep sleep.
    // Without a PMU nothing can power the modem: the boot carries on below,
    // where no wake runs without the PMU either.
    #[cfg(feature = "bench-modem-test")]
    if let Some(pmu) = pmu.as_ref() {
        let mut attended = AttendedWatchdogs::new(&watchdogs, &mut rtc_timer.rwdt);
        modem_diag::run(modem_diag::Diag {
            pmu,
            pmu_ready,
            modem_pins: &mut modem_pins,
            watchdogs: &watchdogs,
            attended: &mut attended,
            apn: modem_diag::DiagApn::from_provisioning(&provisioning),
        })
        .await;
        // The UART and control lines were dropped with the modem off; the
        // pins are left high-impedance, as before a deep sleep.
        let _modem_pins = modem_pins.isolate();
        info!("bench-modem-test: complete; entering idle bench console");
        let store = stores.as_mut().map(|stores| &mut stores.config);
        let bench = Bench {
            wake_pins: &wake_pins,
            pmu: Some(pmu),
            io: &mut console,
            watchdogs: attended,
            firmware,
        };
        bench_mode(bench, tier, store).await
    } else {
        error!("bench-modem-test: no AXP2101: the diagnostic cannot power the modem");
    }

    match (provisioning, pmu.as_ref(), stores) {
        (Provisioning::Provisioned(credentials), Some(pmu), Some(mut stores)) if pmu_ready => {
            if boot.woke_by_button {
                let mut attended = AttendedWatchdogs::new(&watchdogs, &mut rtc_timer.rwdt);
                maintenance_window_on_usb(
                    pmu,
                    &mut console,
                    &mut stores.config,
                    &mut attended,
                    firmware,
                )
                .await;
            }
            let config = boot_config(stored_config, &credentials);
            let wake = run_wake(
                Wake {
                    credentials: &credentials,
                    stores: &mut stores,
                    pmu,
                    modem_pins: &mut modem_pins,
                    rtc: &mut rtc,
                    watchdogs: &watchdogs,
                    wake_pins: &wake_pins,
                    ceiling: &mut rtc_timer.rwdt,
                },
                config,
            )
            .await;
            match wake {
                Ok(next_sleep_s) => {
                    sleep::enter_deep_sleep(
                        SleepControl {
                            lpwr,
                            rtc: &mut rtc_timer,
                            watchdogs: &watchdogs,
                        },
                        wake_pins,
                        modem_pins,
                        Some(pmu),
                        rtc,
                        next_sleep_s,
                    )
                    .await
                }
                Err(error) => {
                    error!("modem UART configuration failed: {error:?}; bench mode");
                    let store = Some(&mut stores.config);
                    let attended = AttendedWatchdogs::new(&watchdogs, &mut rtc_timer.rwdt);
                    let bench = Bench {
                        wake_pins: &wake_pins,
                        pmu: Some(pmu),
                        io: &mut console,
                        watchdogs: attended,
                        firmware,
                    };
                    bench_mode(bench, tier, store).await
                }
            }
        }
        (Provisioning::Provisioned(_), pmu, mut stores) => {
            error!(
                "provisioned, but {}: bench mode, the radio stays off",
                if pmu.is_none() || !pmu_ready {
                    "the PMU is not initialised"
                } else if stores.is_none() {
                    "the flash stores are not mounted"
                } else {
                    "a precondition failed"
                }
            );
            let store = stores.as_mut().map(|stores| &mut stores.config);
            let bench = Bench {
                wake_pins: &wake_pins,
                pmu,
                io: &mut console,
                watchdogs: AttendedWatchdogs::new(&watchdogs, &mut rtc_timer.rwdt),
                firmware,
            };
            bench_mode(bench, tier, store).await
        }
        (Provisioning::Invalid(problem), pmu, mut stores) => {
            error!("provisioning rejected ({problem}): bench mode, the radio stays off");
            let store = stores.as_mut().map(|stores| &mut stores.config);
            let bench = Bench {
                wake_pins: &wake_pins,
                pmu,
                io: &mut console,
                watchdogs: AttendedWatchdogs::new(&watchdogs, &mut rtc_timer.rwdt),
                firmware,
            };
            bench_mode(bench, tier, store).await
        }
        (Provisioning::Unprovisioned, pmu, mut stores) => {
            info!("unprovisioned: bench mode, the radio stays off");
            if cfg!(feature = "bench-deep-sleep") {
                let sleep_s = bench_deep_sleep_wake(&boot, &wake_pins, pmu, &mut rtc).await;
                sleep::enter_deep_sleep(
                    SleepControl {
                        lpwr,
                        rtc: &mut rtc_timer,
                        watchdogs: &watchdogs,
                    },
                    wake_pins,
                    modem_pins,
                    pmu,
                    rtc,
                    sleep_s,
                )
                .await
            } else {
                let store = stores.as_mut().map(|stores| &mut stores.config);
                let bench = Bench {
                    wake_pins: &wake_pins,
                    pmu,
                    io: &mut console,
                    watchdogs: AttendedWatchdogs::new(&watchdogs, &mut rtc_timer.rwdt),
                    firmware,
                };
                bench_mode(bench, tier, store).await
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Collar wake (provisioned builds)
// ---------------------------------------------------------------------------

/// What a provisioned wake runs on.
struct Wake<'a, 'f, 'd> {
    credentials: &'a RuntimeCredentials,
    stores: &'a mut Stores<'f, 'd>,
    pmu: &'a SharedPmu,
    modem_pins: &'a mut ModemPins,
    rtc: &'a mut RtcState,
    watchdogs: &'a Watchdogs,
    /// The user button ends a warm Live wait early.
    wake_pins: &'a WakePins,
    /// The wake ceiling (`Rtc::rwdt`). Only the warm loop of [`run_wake`]
    /// feeds it, between two cycles
    /// ([`Watchdogs::feed_between_live_cycles`]); it is never passed to
    /// [`run_wake_cycle`], [`ModemPins::attach`] or [`sync_ca_cert`].
    ceiling: &'a mut Rwdt,
}

/// One provisioned wake: the CA certificate synced if it changed, then
/// [`run_wake_cycle`] over the real radio, with every configuration update
/// persisted as it arrives; finally the modem powered off. Returns the
/// sleep the controller chose (already sized by a downlinked mode change).
/// The modem drivers are dropped on return, so the pins are back in
/// `modem_pins`.
///
/// # Live mode: warm cycles
///
/// After each cycle, [`live_warm_decision`] picks between deep sleep and a
/// warm stay. A warm stay ([`LiveWarmDecision::StayWarm`]: Live mode, a fix,
/// nothing wrong, fewer than `MAX_LIVE_WARM_CYCLES` so far) parks the
/// modem idle with `DC3` still on (`ModemSession::park_idle`: GNSS antenna
/// `BLDO2` off, data session detached), waits out the rest of the interval
/// in 1 s ticks, and runs the next cycle in the same boot, where the
/// SIM7080G can hot-start GNSS: the modem stays powered, and the driver
/// cold-starts a stalled engine only once per power-on (see
/// `sim7080g::gnss`). The first field walk measured 71 to 86 s between Live
/// fixes with a deep sleep (and a `DC3` cut) after every cycle, for a 30 s
/// interval.
///
/// Between two cycles the RTC clock is set to the time really elapsed and
/// the state saved to RTC memory ([`save_warm_rtc_state`]), so a reset in
/// the next cycle keeps the boot count, the anchor, the backoff and the
/// counters. A park that fails or needs a hard reset, a modem not idle
/// after the park, or the user button pressed during the wait ends the
/// chain with a deep sleep.
///
/// The wake ceiling is not fed inside a cycle: each cycle (with the park
/// after it) must end within it. The warm loop feeds it only at the
/// boundary between cycles (see [`crate::watchdog`]).
///
/// # Errors
///
/// The modem UART rejected its configuration (nothing was powered).
async fn run_wake(wake: Wake<'_, '_, '_>, config: DeviceConfig) -> Result<u32, ConfigError> {
    let Wake {
        credentials,
        stores,
        pmu,
        modem_pins,
        rtc,
        watchdogs,
        wake_pins,
        ceiling,
    } = wake;
    info!(
        "collar wake: config v{} {:?} for device {}",
        config.config_version,
        config.tracking_mode,
        config.device_uuid()
    );
    let (uart, control) = modem_pins.attach(pmu, watchdogs)?;
    let slot: BoardModemSlot<'_> = RefCell::new(ModemSlot::Off(Modem::new(uart, control)));
    let session = ModemSession::new(
        &slot,
        SessionSettings::new(
            credentials.device_id(),
            credentials.endpoint(),
            CellularConfig::new(credentials.apn()),
        ),
    );
    if let Some(name) = credentials.ca_cert_name() {
        sync_ca_cert(
            &session,
            &mut stores.config,
            name,
            pmu,
            rtc.last_battery_tier,
        )
        .await;
    }

    let mut active_config = config;
    let mut warm_cycles: u16 = 0;
    // The session's hard resets already added to `rtc.modem_hard_resets`
    // (its counter runs over every cycle of this boot).
    let mut accounted_hard_resets: u16 = 0;
    let next_sleep_s = loop {
        let cycle_start = Instant::now();
        let wake_start_mono = rtc.monotonic_secs;
        let prev_hard_resets = session.stats().hard_resets;
        let summary = run_wake_cycle(
            rtc,
            &active_config,
            WakePorts {
                gnss: &mut session.position_source(),
                uplink: &mut session.uplink(),
                queue: &mut stores.queue,
                battery: &mut PmuBattery(Some(pmu)),
                clock: &mut UptimeClock(cycle_start),
            },
        )
        .await;
        watchdogs.feed();

        if let Some(update) = summary.config_update {
            save_config_update(&mut stores.config, &update).await;
            active_config = update;
        }
        let stats = session.stats();
        log_wake(&summary, &stats, stores.queue.stats());
        account_hard_resets(rtc, stats.hard_resets, &mut accounted_hard_resets);

        let cycle_elapsed_s = elapsed_s(cycle_start);
        let had_hard_reset = stats.hard_resets > prev_hard_resets;
        let wait_s = match live_warm_decision(
            &summary,
            &active_config,
            cycle_elapsed_s,
            warm_cycles,
            had_hard_reset,
        ) {
            LiveWarmDecision::DeepSleep => break summary.next_sleep_s,
            LiveWarmDecision::StayWarm { wait_s } => wait_s,
        };

        let parked = session.park_idle().await;
        watchdogs.feed();
        let park_hard_resets = session.stats().hard_resets;
        account_hard_resets(rtc, park_hard_resets, &mut accounted_hard_resets);
        let parked_state = slot.try_borrow().ok().and_then(|slot| slot.state());
        if let Err(error) = parked {
            warn!("live warm-stay: parking the modem failed ({error}); deep sleep instead");
            break project_next_wake(rtc, wake_start_mono, cycle_start, summary.next_sleep_s);
        }
        if park_hard_resets > stats.hard_resets || parked_state != Some(StateKind::Idle) {
            warn!(
                "live warm-stay: modem {:?} after the park ({} hard reset(s)); deep sleep instead",
                parked_state,
                park_hard_resets.saturating_sub(stats.hard_resets)
            );
            break project_next_wake(rtc, wake_start_mono, cycle_start, summary.next_sleep_s);
        }
        info!(
            "live warm-stay: cycle #{} finished in {}s; parking modem Idle for {}s (DC3 on, \
             BLDO2 off)",
            warm_cycles.saturating_add(1),
            cycle_elapsed_s,
            wait_s
        );
        watchdogs.feed_between_live_cycles(ceiling);
        if !wait_between_live_cycles(wait_s, watchdogs, ceiling, &wake_pins.button).await {
            info!("live warm-stay interrupted by user button; powering off modem");
            break project_next_wake(rtc, wake_start_mono, cycle_start, summary.next_sleep_s);
        }

        // The cycle projected the clock to `end + next_sleep_s`; the next
        // cycle starts now instead.
        rtc.monotonic_secs = wake_start_mono.saturating_add(elapsed_s(cycle_start));
        save_warm_rtc_state(rtc);
        watchdogs.feed_between_live_cycles(ceiling);
        warm_cycles = warm_cycles.saturating_add(1);
    };
    if warm_cycles > 0 {
        info!("live warm-stay: {warm_cycles} warm cycle(s) this boot; powering the modem off");
    }

    // Whatever happened, the radio is off before the collar sleeps.
    let shutdown = session.power_off().await;
    account_hard_resets(rtc, session.stats().hard_resets, &mut accounted_hard_resets);
    match shutdown {
        Ok(report) if report.rails_off => {
            if !report.graceful {
                warn!("modem did not confirm NORMAL POWER DOWN; rails cut");
            }
        }
        Ok(_) => {
            error!("modem rails not confirmed off; cutting them directly");
            cut_modem_rails(pmu).await;
        }
        Err(error) => {
            error!("modem power-off failed ({error}); cutting the rails directly");
            cut_modem_rails(pmu).await;
        }
    }
    Ok(next_sleep_s)
}

/// Persists a configuration update the wake adopted.
async fn save_config_update<F: MultiwriteNorFlash>(
    store: &mut ConfigStore<F>,
    update: &DeviceConfig,
) {
    match store.save(update).await {
        Ok(()) => info!(
            "config v{} ({:?}) adopted and saved",
            update.config_version, update.tracking_mode
        ),
        Err(error) => error!(
            "config v{} adopted but not saved ({error}); the backend resends it",
            update.config_version
        ),
    }
}

/// Adds the session's hard resets not counted yet to
/// [`RtcState::modem_hard_resets`]; `accounted` is what was added so far.
fn account_hard_resets(rtc: &mut RtcState, session_total: u16, accounted: &mut u16) {
    let new = session_total.saturating_sub(*accounted);
    rtc.modem_hard_resets = rtc.modem_hard_resets.saturating_add(u32::from(new));
    *accounted = session_total;
}

/// Whole seconds since `start`, saturating.
fn elapsed_s(start: Instant) -> u32 {
    u32::try_from(start.elapsed().as_secs()).unwrap_or(u32::MAX)
}

/// Ends a warm Live stay before its wait is over: projects the clock to the
/// next wake from now (the cycle projected it from its own end) and returns
/// `sleep_s`.
fn project_next_wake(
    rtc: &mut RtcState,
    wake_start_mono: u32,
    cycle_start: Instant,
    sleep_s: u32,
) -> u32 {
    rtc.monotonic_secs = wake_start_mono
        .saturating_add(elapsed_s(cycle_start))
        .saturating_add(sleep_s);
    sleep_s
}

/// The idle wait between two warm Live cycles: `wait_s` ticks of 1 s, each
/// feeding both watchdogs ([`Watchdogs::feed_between_live_cycles`]).
/// Returns `false` as soon as the user button is pressed.
async fn wait_between_live_cycles(
    wait_s: u32,
    watchdogs: &Watchdogs,
    ceiling: &mut Rwdt,
    button: &Input<'_>,
) -> bool {
    for _ in 0..wait_s {
        if button.is_low() {
            return false;
        }
        Timer::after(Duration::from_secs(1)).await;
        watchdogs.feed_between_live_cycles(ceiling);
    }
    !button.is_low()
}

/// Saves `rtc` to RTC slow memory between two warm Live cycles, so a reset
/// during the next cycle keeps the boot count, the stationary anchor and
/// streak, the last fix time, the backoff and the counters.
///
/// The clock is saved as of the start of this boot (`monotonic_secs` minus
/// the uptime), which is what the panic handler expects: it adds its
/// uptime to the saved clock (`rtc_mem::record_panic_in_rtc`), so a panic
/// lands at its real time. A watchdog or brown-out reset is recorded at
/// that boot-start clock instead, behind real time by up to the length of
/// the warm chain; that can only make an upload backoff or a boot-loop
/// window last longer, never expire early (as with any reset mid-wake).
fn save_warm_rtc_state(rtc: &RtcState) {
    let uptime_s = u32::try_from(
        esp_hal::time::Instant::now()
            .duration_since_epoch()
            .as_secs(),
    )
    .unwrap_or(u32::MAX);
    rtc_mem::save_rtc_state(&RtcState {
        monotonic_secs: rtc.monotonic_secs.saturating_sub(uptime_s),
        ..*rtc
    });
}

/// Before the wake cycle: uploads the CA certificate stored in flash to the
/// modem if the modem does not hold this version yet (see [`ca_sync`]).
/// Skipped on a critical battery, where the wake cycle keeps the radio off.
async fn sync_ca_cert<T: Transport, C: ModemControl, F: MultiwriteNorFlash>(
    session: &ModemSession<'_, T, C>,
    store: &mut ConfigStore<F>,
    name: &str,
    pmu: &SharedPmu,
    last_tier: BatteryTier,
) {
    let tier = match PmuBattery(Some(pmu)).read_battery().await {
        Ok(Some(snapshot)) => {
            classify_battery_tier_with_hysteresis(snapshot.level, snapshot.charging, last_tier)
        }
        Ok(None) | Err(_) => last_tier,
    };
    if tier == BatteryTier::Critical {
        warn!("CA certificate sync: deferred (critical battery, the radio stays off)");
        return;
    }
    match ca_sync::sync_ca_cert_to_modem(session, store, name).await {
        outcome @ (CaSync::Synced(_) | CaSync::AlreadySynced(_) | CaSync::MissingInFlash) => {
            info!("CA certificate sync: {outcome}");
        }
        outcome => warn!("CA certificate sync: {outcome}"),
    }
}

/// A provisioned collar woken by its button: with USB power present, serves
/// the provisioning console before the radio is used (see
/// [`console_io::maintenance_window`]). Reboots after `reboot` or a change.
#[inline(never)]
async fn maintenance_window_on_usb<F: MultiwriteNorFlash>(
    pmu: &SharedPmu,
    io: &mut ConsoleIo<'_>,
    store: &mut ConfigStore<F>,
    watchdogs: &mut AttendedWatchdogs<'_>,
    firmware: &str,
) {
    let on_usb = read_pmu_battery(pmu)
        .await
        .is_some_and(|status| status.vbus_good);
    if !on_usb {
        info!("button wake on battery: no maintenance window (it needs USB power)");
        return;
    }
    let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
    let outcome = console_io::maintenance_window(io, store, &mut pem, watchdogs, firmware).await;
    if outcome == WindowOutcome::Reboot {
        console_io::reboot(watchdogs).await
    }
}

/// The configuration to boot with: the stored one if it belongs to the
/// provisioned device, otherwise the defaults for that device.
fn boot_config(stored: Option<DeviceConfig>, credentials: &RuntimeCredentials) -> DeviceConfig {
    let device_id = credentials.device_id();
    let fresh = DeviceConfig {
        device_id,
        ..DeviceConfig::DEFAULT
    };
    match stored {
        Some(config) if config.device_id == device_id => config,
        Some(config) => {
            warn!(
                "stored config belongs to device {}, not the provisioned one: using defaults",
                config.device_uuid()
            );
            fresh
        }
        None => fresh,
    }
}

/// Last-resort safety net: switches the modem supply and the GNSS antenna
/// off directly on the PMU.
async fn cut_modem_rails(pmu: &SharedPmu) {
    let mut pmu = pmu.lock().await;
    for rail in [board::power::GNSS_ANTENNA_RAIL, board::power::MODEM_RAIL] {
        match with_timeout(PMU_TIMEOUT, pmu.set_rail_enabled(rail, false)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => error!("{} off failed: {error}", RailName(rail)),
            Err(_) => error!("{} off timed out", RailName(rail)),
        }
    }
}

/// Logs one wake cycle. `stats` and `queue` are the session's and the
/// telemetry queue's counters, which add up over every cycle of this boot
/// (several in a warm Live chain).
fn log_wake(summary: &WakeSummary, stats: &sim7080g::session::SessionStats, queue: QueueStats) {
    info!(
        "wake #{}: tier={:?} mode={:?} battery={} gnss={:?} queue={:?} flush={:?} \
         requests={} accepted={} duplicates={} dropped={} next_sleep={}s",
        summary.boot_count,
        summary.tier,
        summary.mode,
        SnapshotDisplay(summary.battery.as_ref(), summary.battery_read_failed),
        summary.gnss,
        summary.queue_write,
        summary.flush.status,
        summary.flush.requests,
        summary.flush.accepted,
        summary.flush.duplicates,
        summary.flush.dropped_malformed,
        summary.next_sleep_s,
    );
    info!(
        "  modem: power_ons={} gnss={} attaches={} http={} last_status={:?} shread={} \
         hard_resets={} rssi={:?} cell={}",
        stats.power_ons,
        stats.gnss_sessions,
        stats.attaches,
        stats.requests,
        stats.last_status,
        stats.last_reads,
        stats.hard_resets,
        stats.last_attach.and_then(|attach| attach.rssi_dbm),
        CellDisplay(stats.last_cell),
    );
    if let Some(error) = stats.last_error {
        warn!("  modem: last error: {error}");
    }
    if let Some(error) = stats.last_config_error {
        warn!("  config downlink ignored: {error:?}");
    }
    if queue != QueueStats::default() {
        warn!(
            "  queue lost data: evicted={} skipped_invalid={} formats={}",
            queue.evicted, queue.skipped_invalid, queue.formats
        );
    }
    if summary.config_updates_rejected > 0 {
        warn!(
            "  {} config update(s) rejected (invalid, another device or stale)",
            summary.config_updates_rejected
        );
    }
}

// ---------------------------------------------------------------------------
// Bench mode (no usable provisioning)
// ---------------------------------------------------------------------------

/// What bench mode runs on.
struct Bench<'a, 'd> {
    wake_pins: &'a WakePins,
    pmu: Option<&'a SharedPmu>,
    io: &'a mut ConsoleIo<'d>,
    /// Both layers: bench mode runs for as long as someone is at the bench.
    watchdogs: AttendedWatchdogs<'a>,
    /// The console's `status` firmware line.
    firmware: &'a str,
}

/// Heartbeat forever, radio off, with the provisioning console on
/// USB-Serial-JTAG in between (if the `config` partition is mounted).
async fn bench_mode<F: MultiwriteNorFlash>(
    bench: Bench<'_, '_>,
    mut tier: BatteryTier,
    mut store: Option<&mut ConfigStore<F>>,
) -> ! {
    let Bench {
        wake_pins,
        pmu,
        io,
        mut watchdogs,
        firmware,
    } = bench;
    let button = &wake_pins.button;
    let requested_mode = TrackingMode::default();
    // The console's certificate buffer lives here, in the bench-mode future,
    // not inside the console.
    let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
    let mut console = ProvisioningConsole::new(&mut pem).with_firmware_info(firmware);
    if store.is_some() {
        info!("provisioning console: on the USB serial port (`espflash monitor`), type `help`");
        io.greet(&console);
    } else {
        error!("provisioning console: unavailable (the config partition is not mounted)");
    }

    let mut beat: u32 = 0;
    loop {
        beat = beat.wrapping_add(1);
        let battery = match pmu {
            Some(pmu) => read_pmu_battery(pmu).await,
            None => None,
        };
        // Unknown battery state: keep the last tier rather than guess.
        if let Some(snapshot) = battery.as_ref().and_then(battery_snapshot) {
            tier = classify_battery_tier_with_hysteresis(snapshot.level, snapshot.charging, tier);
        }
        let mode = effective_mode(requested_mode, tier);

        info!(
            "heartbeat #{beat}: uptime={}s button={} battery={} tier={:?} mode={:?}",
            Instant::now().as_secs(),
            ButtonDisplay(button),
            BatteryDisplay(battery.as_ref()),
            tier,
            mode,
        );
        wait_for_next_heartbeat(
            button,
            io,
            &mut console,
            store.as_deref_mut(),
            &mut watchdogs,
        )
        .await;
    }
}

/// Waits [`HEARTBEAT_PERIOD`], serving the console every [`POLL_PERIOD`]
/// meanwhile (`reboot` resets the chip) and feeding both watchdogs. With
/// `bench-panic-test`, also polls the button and panics on a press (once it
/// is released); with `bench-wdt-test`, hangs instead.
async fn wait_for_next_heartbeat<F: MultiwriteNorFlash>(
    button: &Input<'_>,
    io: &mut ConsoleIo<'_>,
    console: &mut ProvisioningConsole<'_>,
    mut store: Option<&mut ConfigStore<F>>,
    watchdogs: &mut AttendedWatchdogs<'_>,
) {
    let deadline = Instant::now() + HEARTBEAT_PERIOD;
    while Instant::now() < deadline {
        watchdogs.feed();
        #[cfg(feature = "bench-wdt-test")]
        if button.is_low() {
            watchdog::hang_after_release(button).await;
        }
        #[cfg(feature = "bench-panic-test")]
        if button.is_low() {
            panic::panic_after_release(button).await;
        }
        #[cfg(not(any(feature = "bench-panic-test", feature = "bench-wdt-test")))]
        let _ = button;
        if let Some(store) = store.as_deref_mut()
            && io.poll(console, store).await == Some(ConsoleAction::Reboot)
        {
            console_io::reboot(watchdogs).await
        }
        Timer::after(POLL_PERIOD).await;
    }
}

/// `bench-deep-sleep`: the whole bench wake. Reads the battery once, counts
/// the wake and projects the clock over the coming sleep, as
/// [`run_wake_cycle`] would. Returns the sleep ([`BENCH_SLEEP_S`]).
///
/// With `bench-panic-test`, a wake by the user button panics once the button
/// is released: three such wakes within two minutes trip the boot-loop
/// breaker.
async fn bench_deep_sleep_wake(
    boot: &BootReport,
    wake_pins: &WakePins,
    pmu: Option<&SharedPmu>,
    rtc: &mut RtcState,
) -> u32 {
    #[cfg(feature = "bench-panic-test")]
    if boot.woke_by_button {
        panic::panic_after_release(&wake_pins.button).await;
    }
    let battery = match pmu {
        Some(pmu) => read_pmu_battery(pmu).await,
        None => None,
    };
    rtc.boot_count = rtc.boot_count.wrapping_add(1);
    rtc.monotonic_secs = rtc.monotonic_secs.saturating_add(BENCH_SLEEP_S);
    info!(
        "bench deep-sleep wake #{}: reset={:?} button={} battery={} clock after sleep={}s \
         panics in window={}",
        rtc.boot_count,
        boot.cause,
        ButtonDisplay(&wake_pins.button),
        BatteryDisplay(battery.as_ref()),
        rtc.monotonic_secs,
        rtc.panic_count_window,
    );
    BENCH_SLEEP_S
}

// ---------------------------------------------------------------------------
// Boot: banner, self-tests, PMU, flash
// ---------------------------------------------------------------------------

/// Logs the firmware (with its OTA slot and `otadata` state), board and
/// provisioning summary; `compact` (a provisioned deep-sleep wake) skips
/// the static board description.
fn log_banner(provisioning: &Provisioning, compact: bool, firmware: &FirmwareInfo) {
    info!(
        "internet-of-dogs firmware v{} on LILYGO T-SIM7080G-S3 (ESP32-S3)",
        env!("CARGO_PKG_VERSION")
    );
    info!("firmware: {}", firmware.as_str());
    if cfg!(feature = "bench-at-trace") {
        warn!(
            "bench-at-trace: logging UART AT traffic on the real ModemSession path \
             (tokens redacted)"
        );
    }
    if !compact {
        log_board();
    }
    match provisioning {
        Provisioning::Unprovisioned => {
            info!("provisioning: none (nothing in flash, no build-time credentials)");
        }
        Provisioning::Invalid(problem) => {
            error!("provisioning: nothing usable in flash, build-time fallback invalid: {problem}");
        }
        Provisioning::Provisioned(credentials) => info!("provisioning: {credentials}"),
    }
}

/// The pin map, power domains, modem and storage parameters.
fn log_board() {
    info!("pin map:");
    for (signal, gpio) in board::SIGNALS {
        info!("  {signal:<14} GPIO{gpio}");
    }
    info!(
        "  reserved: GPIO{:?} (octal PSRAM), GPIO{:?} (flash/PSRAM bus), GPIO{:?} (USB)",
        board::reserved::OCTAL_PSRAM,
        board::reserved::MEMORY_BUS,
        board::reserved::USB
    );
    info!("power domains (AXP2101 @ {:#04x}):", board::pmu::I2C_ADDR);
    info!("  DC1    ESP32-S3 core (not controllable by firmware)");
    for (role, rail) in board::power::RAILS {
        info!(
            "  {:<6} {role}: {}{}",
            RailName(rail),
            rail.load(),
            if rail.may_disable() {
                ""
            } else {
                " [must stay on]"
            }
        );
    }
    info!(
        "  modem {} mV, GNSS antenna {} mV",
        board::power::MODEM_VOLTAGE.millivolts(),
        board::power::GNSS_ANTENNA_VOLTAGE.millivolts()
    );
    info!(
        "modem: UART {} baud, batch body budget {}/{} B, {}",
        board::modem::UART_BAUD,
        sim7080g::SAFE_BATCH_BODY_BYTES,
        sim7080g::MAX_HTTP_BODY_BYTES,
        sim7080g::TELEMETRY_BATCH_PATH,
    );
    info!(
        "storage: format v{}, partitions `{}` + `{}`",
        storage::FORMAT_VERSION,
        storage::CONFIG_PARTITION_LABEL,
        storage::TELEMETRY_PARTITION_LABEL
    );
    info!(
        "RTC slow memory: RtcState {} B + SleepMeta {} B; wake sources: timer, GPIO{} \
         (button), GPIO{} (PMU IRQ), GPIO{} (modem RI)",
        RtcState::ENCODED_LEN,
        tracker_core::SleepMeta::ENCODED_LEN,
        board::USER_BUTTON,
        board::pmu::IRQ,
        board::modem::RI,
    );
}

/// Runs every on-target self-test and logs the results, feeding the phase
/// watchdog between them. Returns whether every one passed (an OTA image
/// awaiting verification is confirmed only then).
async fn run_self_tests(watchdogs: &Watchdogs) -> bool {
    // Three groups, each its own future: a single body awaiting every
    // self-test would exceed `large_stack_frames`.
    let mut ok = driver_self_tests(watchdogs).await;
    watchdogs.feed();
    ok &= provisioning_self_tests(watchdogs).await;
    watchdogs.feed();
    ok &= ota_self_tests(watchdogs).await;
    watchdogs.feed();
    if ok {
        info!("self-tests: all passed");
    } else {
        error!("self-tests: at least one FAILED");
    }
    ok
}

/// The M1–M4 self-tests: codecs, modem, PMU, session, deep sleep, panics.
async fn driver_self_tests(watchdogs: &Watchdogs) -> bool {
    let mut ok = storage_self_test();
    ok &= report_self_test("RTC state", self_test::rtc_state());
    ok &= report_self_test("record codecs", self_test::record_codecs());

    ok &= report(self_test::gnss_json(), "+CGNSINF -> JSON", |len| {
        info!("+CGNSINF -> JSON self-test: ok ({len} B body)");
    });
    watchdogs.feed();
    ok &= report(
        self_test::modem_round_trip().await,
        "SIM7080G typestate (simulated modem)",
        |run| {
            info!(
                "SIM7080G typestate self-test (simulated modem): ok (HTTP {}, {} B, {} AT \
                 commands, {} ms virtual)",
                run.http_status, run.body_len, run.at_commands, run.virtual_ms
            );
        },
    );
    watchdogs.feed();
    ok &= report(
        self_test::pmu_bring_up().await,
        "AXP2101 bring-up (simulated PMU)",
        |writes| {
            info!(
                "AXP2101 bring-up self-test (simulated PMU): ok ({writes} writes, DC1 untouched)"
            );
        },
    );

    ok &= report(self_test::config_downlink(), "config downlink", |scanned| {
        info!("config downlink self-test: ok ({scanned} B scanned, root v2 live)");
    });
    watchdogs.feed();
    ok &= report(
        self_test::session_round_trip().await,
        "ModemSession batch (simulated modem)",
        |run| {
            info!(
                "ModemSession batch self-test (simulated modem): ok (HTTP {}, {} B answer in {} \
                 AT+SHREAD, config v{} adopted, {} ms virtual)",
                run.http_status, run.response_len, run.reads, run.config_version, run.virtual_ms
            );
        },
    );
    watchdogs.feed();

    ok &= report_self_test("deep-sleep clock reconciliation", self_test::reconcile());
    ok &= report_self_test("panic location codes", self_test::panic_codes());
    ok &= report_self_test("boot-loop breaker", self_test::boot_loop_breaker());
    ok &= report(
        self_test::pmu_irq().await,
        "AXP2101 IRQ (simulated PMU)",
        |writes| {
            info!(
                "AXP2101 IRQ self-test (simulated PMU): ok (enable + write-1-to-clear, {writes} \
                 writes, DC1 untouched)"
            );
        },
    );
    ok
}

/// The M5 self-tests: provisioning store, console, CA sync.
async fn provisioning_self_tests(watchdogs: &Watchdogs) -> bool {
    let mut ok = report(
        self_test::provisioning_store().await,
        "provisioning store (RAM flash)",
        |run| {
            info!(
                "provisioning store self-test (RAM flash): ok (provisioning + {} B CA in {} \
                 chunk(s) + sync + config, token redacted)",
                run.ca_bytes, run.ca_chunks
            );
        },
    );
    watchdogs.feed();
    ok &= report(
        self_test::console_flow().await,
        "provisioning console (RAM flash)",
        |output_len| {
            info!(
                "provisioning console self-test (RAM flash): ok ({output_len} B of replies, no \
                 token in them)"
            );
        },
    );
    watchdogs.feed();
    ok &= report(
        self_test::ca_sync().await,
        "CA sync (simulated modem)",
        |cert_bytes| {
            info!(
                "CA sync self-test (simulated modem): ok ({cert_bytes} B uploaded once, then \
                 already synced)"
            );
        },
    );
    ok
}

/// The M6 self-tests: the OTA lifecycle and the download into a slot.
async fn ota_self_tests(watchdogs: &Watchdogs) -> bool {
    let mut ok = report(
        self_test::ota_lifecycle().await,
        "OTA lifecycle (RAM flash)",
        |run| {
            info!(
                "OTA lifecycle self-test (RAM flash): ok (write + verify, activate, rollback, \
                 re-activate, confirmed as seq {}, {} otadata writes/erases)",
                run.confirmed_seq, run.otadata_ops
            );
        },
    );
    watchdogs.feed();
    ok &= report(
        self_test::session_http_get(watchdogs).await,
        "HTTPS GET into OTA slot (simulated modem)",
        |run| {
            info!(
                "HTTPS GET into OTA slot self-test (simulated modem): ok ({} B in {} AT+SHREAD, \
                 stream + read-back SHA-256, {} activated as seq {}, {} ms virtual)",
                run.installed.len, run.reads, run.installed.slot, run.installed.seq, run.virtual_ms
            );
        },
    );
    ok
}

/// Logs a self-test result; `true` if it passed.
fn report_self_test(name: &str, result: Result<(), &'static str>) -> bool {
    match result {
        Ok(()) => {
            info!("{name} self-test: ok");
            true
        }
        Err(reason) => {
            error!("{name} self-test: {reason}");
            false
        }
    }
}

/// Logs a self-test result with `on_ok`, or its failure; `true` if it
/// passed.
fn report<T>(result: Result<T, &'static str>, name: &str, on_ok: impl FnOnce(T)) -> bool {
    match result {
        Ok(value) => {
            on_ok(value);
            true
        }
        Err(reason) => {
            error!("{name} self-test: {reason}");
            false
        }
    }
}

/// Round-trips a record header through the codec on the target.
fn storage_self_test() -> bool {
    let result = StoredRecordHeader::new(RecordKind::Telemetry, 32).and_then(|header| {
        StoredRecordHeader::decode(&header.encode()).map(|decoded| (header, decoded))
    });
    match result {
        Ok((header, decoded)) if header == decoded => {
            info!("storage codec self-test: ok");
            true
        }
        Ok(_) => {
            error!("storage codec self-test: round trip mismatch");
            false
        }
        Err(error) => {
            error!("storage codec self-test: {error}");
            false
        }
    }
}

/// Runs [`self_test::dry_run_wake`] and logs what the controller did.
/// Returns the battery tier it settled on, to seed the heartbeat, and
/// whether the dry run passed.
async fn dry_run_wake(battery: &mut PmuBattery<'_>) -> (BatteryTier, bool) {
    match self_test::dry_run_wake(battery).await {
        Ok(run) => {
            let summary = &run.summary;
            info!(
                "wake-cycle dry run: tier={:?} mode={:?} gnss={:?} queue={:?} flush={:?} \
                 accepted={} queued_after={} next_sleep={}s config v{} device {}",
                summary.tier,
                summary.mode,
                summary.gnss,
                summary.queue_write,
                summary.flush.status,
                summary.flush.accepted,
                run.queued_after,
                summary.next_sleep_s,
                run.config.config_version,
                run.config.device_uuid(),
            );
            // The loopback uplink accepts everything, so whatever was queued
            // (nothing on a critical battery) must have been drained.
            let drained = run.queued_after == 0
                && matches!(
                    summary.flush.status,
                    FlushStatus::Drained | FlushStatus::QueueEmpty
                );
            let passed = report_self_test(
                "wake-cycle dry run",
                if drained {
                    Ok(())
                } else {
                    Err("queue not drained")
                },
            );
            (summary.tier, passed)
        }
        Err(error) => {
            error!("wake-cycle dry run: storage error: {error}");
            (BatteryTier::Normal, false)
        }
    }
}

/// Logs an error if the peripheral handed to a driver is not the GPIO the pin
/// map assigns to `signal` (catches edits that update only one side).
fn check_pin_map(pin: &impl Pin, expected: board::Gpio, signal: &str) {
    if pin.number() != expected {
        error!(
            "pin map mismatch: {signal} is GPIO{expected} in board.rs, firmware uses GPIO{}",
            pin.number()
        );
    }
}

/// Brings up I2C0 on the PMU pins, identifies the AXP2101 and runs the
/// board bring-up. Returns the PMU (if it answered) and whether the bring-up
/// succeeded; without it the modem rails are in an unknown state and the
/// radio must not be used.
async fn bring_up_pmu(
    i2c: I2C0<'static>,
    sda: GPIO15<'static>,
    scl: GPIO7<'static>,
) -> (Option<Pmu>, bool) {
    check_pin_map(&sda, board::pmu::SDA, "PMU I2C SDA");
    check_pin_map(&scl, board::pmu::SCL, "PMU I2C SCL");

    let bus = match I2c::new(i2c, I2cConfig::default()) {
        Ok(bus) => bus.with_sda(sda).with_scl(scl).into_async(),
        Err(error) => {
            error!("PMU I2C configuration failed: {error:?}");
            return (None, false);
        }
    };
    let mut pmu = Axp2101::new(bus);
    match with_timeout(PMU_TIMEOUT, pmu.verify_chip_id()).await {
        Ok(Ok(())) => info!("AXP2101 detected (chip id {:#04x})", axp2101::CHIP_ID),
        Ok(Err(error)) => {
            error!("AXP2101 probe failed: {error}");
            return (None, false);
        }
        Err(_) => {
            error!("AXP2101 probe timed out");
            return (None, false);
        }
    }
    let ready = match with_timeout(PMU_INIT_TIMEOUT, pmu.init_t_sim7080g_s3()).await {
        Ok(Ok(())) => {
            info!(
                "AXP2101 bring-up: ok (battery ADC on, level shifter on, modem and GNSS antenna \
                 off and preset, microSD off)"
            );
            true
        }
        Ok(Err(error)) => {
            error!("AXP2101 bring-up failed: {error}");
            false
        }
        Err(_) => {
            error!("AXP2101 bring-up timed out");
            false
        }
    };
    log_battery_voltage(&mut pmu).await;
    (Some(pmu), ready)
}

/// Logs the battery voltage ADC reading (enabled by the bring-up).
async fn log_battery_voltage(pmu: &mut Pmu) {
    match with_timeout(PMU_TIMEOUT, pmu.battery_voltage_mv()).await {
        Ok(Ok(Some(mv))) => info!("battery voltage ADC: {mv} mV"),
        Ok(Ok(None)) => info!("battery voltage ADC: no battery"),
        Ok(Err(error)) => warn!("battery voltage read failed: {error}"),
        Err(_) => warn!("battery voltage read timed out"),
    }
}

/// Locates the partitions and opens the stores on the data partitions.
/// Nothing is written. Returns the stores (if they mounted) and the OTA
/// layout (if usable).
fn mount_stores<'f, 'd>(
    flash: &'f SharedFlash<'d>,
    watchdogs: &'f Watchdogs,
) -> (Option<Stores<'f, 'd>>, Option<OtaPartitions>) {
    let capacity = flash.try_borrow().map_or(0, |flash| flash.capacity());
    info!("SPI flash: {} KiB", capacity / 1024);
    let partitions = match flash::locate(flash) {
        Ok(partitions) => partitions,
        Err(error) => {
            error!("flash mount: {error}");
            return (None, None);
        }
    };
    let ota_regions = partitions.ota.map(|ota| {
        [
            (storage::ota::OTADATA_PARTITION_LABEL, ota.otadata),
            (storage::ota::APP0_PARTITION_LABEL, ota.app0),
            (storage::ota::APP1_PARTITION_LABEL, ota.app1),
        ]
    });
    for (label, region) in [
        (storage::CONFIG_PARTITION_LABEL, partitions.config),
        (storage::TELEMETRY_PARTITION_LABEL, partitions.telemetry),
    ]
    .into_iter()
    .chain(ota_regions.into_iter().flatten())
    {
        info!(
            "flash partition `{label}`: {:#08x}..{:#08x} ({} KiB)",
            region.offset,
            region.offset.saturating_add(region.len),
            region.len / 1024
        );
    }
    let stores = match open_stores(flash, &partitions, watchdogs) {
        Ok(stores) => Some(stores),
        Err(error) => {
            error!("flash mount: {error}");
            None
        }
    };
    (stores, partitions.ota)
}

/// Opens the config store and the telemetry queue on their partitions.
fn open_stores<'f, 'd>(
    flash: &'f SharedFlash<'d>,
    partitions: &flash::BoardPartitions,
    watchdogs: &'f Watchdogs,
) -> Result<Stores<'f, 'd>, StorageError> {
    let config_flash = PartitionFlash::new(flash, partitions.config, watchdogs);
    let config_range = config_flash.store_range();
    let queue_flash = PartitionFlash::new(flash, partitions.telemetry, watchdogs);
    let queue_range = queue_flash.store_range();
    Ok(Stores {
        config: ConfigStore::new(config_flash, config_range)?,
        queue: TelemetryQueue::new(queue_flash, queue_range)?,
    })
}

/// Reads both stores back (read-only) and returns the stored configuration.
async fn verify_stores(stores: &mut Stores<'_, '_>) -> Option<DeviceConfig> {
    let config = match stores.config.load().await {
        Ok(Some(config)) => {
            info!(
                "config store: v{} {:?} for device {}",
                config.config_version,
                config.tracking_mode,
                config.device_uuid()
            );
            Some(config)
        }
        Ok(None) => {
            info!("config store: empty (defaults)");
            None
        }
        Err(error) => {
            warn!("config store: {error} (defaults; the next save repairs it)");
            None
        }
    };
    match stores.config.load_ca_cert_meta().await {
        Ok(Some(meta)) => {
            let synced = matches!(
                stores.config.ca_sync_status(meta.name()).await,
                Ok(CaSyncStatus::Synced(_))
            );
            info!(
                "config store: CA certificate {meta} ({})",
                if synced {
                    "in the modem"
                } else {
                    "not yet in the modem"
                }
            );
        }
        Ok(None) => info!("config store: no CA certificate"),
        Err(error) => warn!("config store: CA certificate metadata: {error}"),
    }
    match stores.queue.len().await {
        Ok(len) => info!("telemetry queue: {len} fix(es) pending"),
        Err(error) => warn!("telemetry queue: {error}"),
    }
    config
}

// ---------------------------------------------------------------------------
// Battery and clock ports
// ---------------------------------------------------------------------------

async fn read_pmu_battery(pmu: &SharedPmu) -> Option<BatteryStatus> {
    let mut pmu = pmu.lock().await;
    match with_timeout(PMU_TIMEOUT, pmu.battery_status()).await {
        Ok(Ok(status)) => Some(status),
        Ok(Err(error)) => {
            warn!("battery status read failed: {error}");
            None
        }
        Err(_) => {
            warn!("battery status read timed out");
            None
        }
    }
}

/// The policy view of a PMU reading: `None` without a battery or a fuel
/// gauge estimate. USB power counts as charging (the collar never throttles
/// on external power, even once the battery is full).
fn battery_snapshot(status: &BatteryStatus) -> Option<BatterySnapshot> {
    if !status.battery_present {
        return None;
    }
    let level = status.percent.and_then(BatteryPercent::new)?;
    Some(BatterySnapshot {
        level,
        charging: status.is_charging() || status.vbus_good,
    })
}

/// Read-only [`BatteryReader`] over the shared AXP2101.
struct PmuBattery<'a>(Option<&'a SharedPmu>);

/// The PMU is absent, or a read failed or timed out (already logged).
#[derive(Debug)]
struct PmuUnavailable;

impl BatteryReader for PmuBattery<'_> {
    type Error = PmuUnavailable;

    async fn read_battery(&mut self) -> Result<Option<BatterySnapshot>, PmuUnavailable> {
        let pmu = self.0.ok_or(PmuUnavailable)?;
        let status = read_pmu_battery(pmu).await.ok_or(PmuUnavailable)?;
        Ok(battery_snapshot(&status))
    }
}

/// Wake clock on the Embassy time driver.
struct UptimeClock(Instant);

impl WakeClock for UptimeClock {
    fn elapsed_s(&mut self) -> u32 {
        u32::try_from(self.0.elapsed().as_secs()).unwrap_or(u32::MAX)
    }
}

// ---------------------------------------------------------------------------
// Log formatting
// ---------------------------------------------------------------------------

/// `Display` adapter for an optional battery status.
struct BatteryDisplay<'a>(Option<&'a BatteryStatus>);

impl core::fmt::Display for BatteryDisplay<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            None => f.write_str("unknown"),
            Some(status) if !status.battery_present => f.write_str("absent"),
            Some(status) => {
                match status.percent {
                    Some(percent) => write!(f, "{percent}%")?,
                    None => f.write_str("?%")?,
                }
                write!(f, " {:?}", status.charge_state)?;
                if status.vbus_good {
                    f.write_str(" (USB)")?;
                }
                Ok(())
            }
        }
    }
}

/// `Display` adapter for the wake's battery snapshot.
struct SnapshotDisplay<'a>(Option<&'a BatterySnapshot>, bool);

impl core::fmt::Display for SnapshotDisplay<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match (self.0, self.1) {
            (Some(snapshot), _) => write!(
                f,
                "{}{}",
                snapshot.level,
                if snapshot.charging { " charging" } else { "" }
            ),
            (None, true) => f.write_str("read failed"),
            (None, false) => f.write_str("unknown"),
        }
    }
}

/// `Display` adapter for the serving cell of the last attach. Its identity
/// (`tac`, `cell_id`) is a coarse position and never reaches the log.
struct CellDisplay(Option<sim7080g::CellSummary>);

impl core::fmt::Display for CellDisplay {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            Some(cell) => write!(f, "{cell}"),
            None => f.write_str("unknown"),
        }
    }
}

/// `Display` adapter for the user button level.
struct ButtonDisplay<'a, 'd>(&'a Input<'d>);

impl core::fmt::Display for ButtonDisplay<'_, '_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(if self.0.is_low() {
            "pressed"
        } else {
            "released"
        })
    }
}

/// Upper-case rail name for logs, e.g. `DC3`.
struct RailName(ControllableRail);

impl core::fmt::Display for RailName {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.pad(match self.0 {
            ControllableRail::Dc3 => "DC3",
            ControllableRail::Bldo1 => "BLDO1",
            ControllableRail::Bldo2 => "BLDO2",
            ControllableRail::Aldo3 => "ALDO3",
        })
    }
}
