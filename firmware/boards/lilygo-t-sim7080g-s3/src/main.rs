//! internet-of-dogs collar firmware for the LILYGO T-SIM7080G-S3.
//!
//! This crate is the board: peripherals, pins, power rails, watchdogs, RTC
//! memory, deep sleep and the boot sequence below. What the collar does with
//! them is portable and tested on the host: `collar_app` (the wake, the
//! provisioning, the self-tests) over `tracker_core`, `sim7080g` and
//! `storage`.
//!
//! One wake per boot (in Live mode, a chain of wake cycles with the modem
//! kept warm), deep sleep in between, the controller's `RtcState` kept
//! across both in RTC slow memory, the collar's identity read from flash,
//! two hardware watchdogs and dual-slot OTA updates with automatic rollback.
//!
//! 1. Initialise the stack monitor ([`stack`]), esp-hal, start the esp-rtos
//!    scheduler and Embassy executor.
//! 2. Take the RTC timer and arm the watchdogs ([`watchdog`]: the 45 s
//!    phase watchdog fed at every progress boundary, and the 300 s wake
//!    ceiling no provisioned wake cycle can feed), then the low-power
//!    controller and the wake pins ([`sleep::WakePins`]: user button GPIO0,
//!    PMU `IRQ` GPIO6, modem `RI` GPIO3).
//! 3. Inspect the boot ([`sleep::inspect_boot`]): reset reason and wake
//!    source; the images in RTC slow memory ([`rtc_mem`]); the clock
//!    reconciled with the RTC timer after a deep sleep (an early wake cannot
//!    shorten an upload backoff); an unannounced watchdog or brown-out reset
//!    (`SysBrownOut`) counted like a panic.
//! 4. Boot-loop breaker: after three panics within 120 s
//!    ([`panic`] records each one in RTC memory), sleep 900 s on the timer
//!    alone, before any other peripheral is touched.
//! 5. Mount the real SPI flash ([`flash`]): the `config` and `telemetry`
//!    partitions, the `ConfigStore` and the `TelemetryQueue` (read-only),
//!    and the OTA layout; read `otadata` ([`ota::OtaBootGate`]): the
//!    running slot, its sequence and state.
//! 6. Resolve the provisioning ([`collar_app::provisioning`]): the
//!    `ProvisioningData` record in flash first, the `INTERNET_OF_DOGS_*`
//!    build environment as a fallback. This decides whether the wake is
//!    lean, so a flash-provisioned collar skips the self-tests on its
//!    deep-sleep wakes exactly like a build-time one, unless the running
//!    image is a new OTA image awaiting verification, which always boots in
//!    full.
//! 7. Log the banner (compact on a provisioned deep-sleep wake) and the
//!    provisioning with its source (the bearer token is always redacted).
//! 8. Self-tests ([`collar_app::self_test`]), skipped on a provisioned
//!    collar's deep-sleep wakes, which keep the radio-off time short. The
//!    fleet image runs the pure ones; feature `self-test` adds the drivers,
//!    the console, the OTA lifecycle and (after step 9) a dry run of the
//!    wake cycle, over their simulators.
//! 9. Bring up the real AXP2101 ([`pmu`]: battery ADC on, level shifter on,
//!    modem `DC3` and GNSS antenna `BLDO2` off and preset, microSD off;
//!    `DC1` is never touched), then log and clear its pending interrupts
//!    (they tell why GPIO6 woke the collar).
//! 10. OTA boot gate ([`ota::OtaBootGate::confirm`]): an image awaiting
//!     verification is marked `Valid` if every self-test passed, the PMU
//!     came up and the stores mounted; otherwise it is marked `Invalid` and
//!     the chip resets into the previous image.
//! 11. Then, as [`BootMode`] says:
//!     - **Wake** (provisioned in flash or at build time, PMU initialised,
//!       flash mounted): after a wake by the user button with USB power
//!       present, a maintenance window serves the provisioning console
//!       ([`console_io`]) until 60 s pass without input. Then
//!       [`collar_app::wake`] runs on the real peripherals ([`wake`],
//!       [`modem_hw`]): CA certificate sync, one wake cycle or a warm Live
//!       chain, modem off. Then [`sleep::enter_deep_sleep`] for the
//!       controller's `next_sleep_s` (the modem pins isolated, the stack
//!       high-water mark logged and both watchdogs disabled right before the
//!       sleep).
//!     - **Bench** (anything missing): bench mode ([`bench`]), radio off,
//!       until someone resets or provisions the collar. Feature
//!       `bench-deep-sleep` (unprovisioned only, no console) replaces it
//!       with a 5 s deep-sleep loop.
//!     - Feature `bench-modem-test` (any provisioning, PMU present): the live
//!       AXP2101 + SIM7080G diagnostic (`modem_diag`) instead of either,
//!       then bench mode (never a wake, never a deep sleep).
//!     - Feature `bench-at-trace` (any provisioning) changes none of this: it
//!       logs the modem's AT traffic, with the bearer token redacted.

#![no_std]
#![no_main]

mod bench;
mod board;
mod console_io;
mod flash;
#[cfg(feature = "bench-modem-test")]
mod modem_diag;
mod modem_hw;
mod ota;
mod panic;
mod pmu;
mod rtc_mem;
mod sleep;
mod stack;
mod wake;
mod watchdog;

use core::cell::RefCell;

use collar_app::provisioning::{self, BuildTimeEnv, Provisioning, RuntimeCredentials, boot_config};
use collar_app::self_test;
use embassy_executor::Spawner;
use embassy_sync::mutex::Mutex;
use embedded_storage_async::nor_flash::MultiwriteNorFlash;
use esp_hal::clock::CpuClock;
use esp_hal::gpio::Pin;
use esp_hal::rtc_cntl::Rtc;
use esp_hal::rtc_cntl::sleep::LowPower;
use esp_hal::timer::timg::TimerGroup;
use esp_storage::FlashStorage;
use log::{error, info, warn};
use storage::{CaSyncStatus, ConfigStore, MAX_STORED_CA_PEM_BYTES, StorageError, TelemetryQueue};
use tracker_core::{DeviceConfig, ResetCause, RtcState};

use crate::bench::Bench;
use crate::console_io::{ConsoleIo, WindowOutcome};
use crate::flash::{OtaPartitions, PartitionFlash, SharedFlash};
use crate::modem_hw::{ModemPins, ModemUart};
use crate::ota::{BootHealth, FirmwareInfo, OtaBootGate};
use crate::pmu::SharedPmu;
use crate::rtc_mem::RtcMemory;
use crate::sleep::{SleepControl, WakePins};
use crate::stack::StackMonitor;
use crate::wake::BoardPlatform;
use crate::watchdog::{AttendedWatchdogs, Watchdogs};

// Application descriptor required by the ESP-IDF second-stage bootloader.
esp_bootloader_esp_idf::esp_app_desc!();

/// The build-time credentials, used only without a usable record in flash.
/// Read here because Cargo rebuilds the crate that names an `option_env!`
/// variable when the variable changes.
const BUILD_TIME_ENV: BuildTimeEnv<'static> = BuildTimeEnv {
    device_id: option_env!("INTERNET_OF_DOGS_DEVICE_ID"),
    device_token: option_env!("INTERNET_OF_DOGS_DEVICE_TOKEN"),
    backend_url: option_env!("INTERNET_OF_DOGS_BACKEND_URL"),
    ca_cert_name: option_env!("INTERNET_OF_DOGS_CA_CERT_NAME"),
    apn: option_env!("INTERNET_OF_DOGS_APN"),
};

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

/// What a boot does once the board is up. Decided once
/// ([`BootMode::choose`]).
enum BootMode<'a, 'f, 'd> {
    /// One provisioned wake, then deep sleep.
    Wake {
        credentials: &'a RuntimeCredentials,
        pmu: &'a SharedPmu,
        stores: &'a mut Stores<'f, 'd>,
    },
    /// `bench-modem-test`: the live modem diagnostic, then bench mode.
    #[cfg(feature = "bench-modem-test")]
    ModemDiagnostic { pmu: &'a SharedPmu },
    /// `bench-deep-sleep`: a short deep sleep.
    BenchDeepSleep,
    /// Bench mode, the radio off.
    Bench,
}

impl<'a, 'f, 'd> BootMode<'a, 'f, 'd> {
    /// Picks the mode, and logs why if it is not a wake. `pmu` is the PMU if
    /// it answered; the radio needs it initialised too (`pmu_ready`).
    fn choose(
        provisioning: &'a Provisioning,
        pmu: Option<&'a SharedPmu>,
        pmu_ready: bool,
        stores: Option<&'a mut Stores<'f, 'd>>,
    ) -> Self {
        // Whatever the provisioning. Without a PMU nothing can power the
        // modem, and no wake runs either.
        #[cfg(feature = "bench-modem-test")]
        match pmu {
            Some(pmu) => return Self::ModemDiagnostic { pmu },
            None => error!("bench-modem-test: no AXP2101: the diagnostic cannot power the modem"),
        }
        let missing = match (provisioning, pmu.filter(|_| pmu_ready), stores) {
            (Provisioning::Provisioned(credentials), Some(pmu), Some(stores)) => {
                return Self::Wake {
                    credentials,
                    pmu,
                    stores,
                };
            }
            (Provisioning::Provisioned(_), None, _) => "the PMU is not initialised",
            (Provisioning::Provisioned(_), Some(_), None) => "the flash stores are not mounted",
            (Provisioning::Invalid(problem), ..) => {
                error!("provisioning rejected ({problem}): bench mode, the radio stays off");
                return Self::Bench;
            }
            (Provisioning::Unprovisioned, ..) => {
                info!("unprovisioned: bench mode, the radio stays off");
                return if cfg!(feature = "bench-deep-sleep") {
                    Self::BenchDeepSleep
                } else {
                    Self::Bench
                };
            }
        };
        error!("provisioned, but {missing}: bench mode, the radio stays off");
        Self::Bench
    }
}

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
    let mut control = SleepControl {
        lpwr: LowPower::new(peripherals.LPWR),
        rtc: rtc_timer,
        watchdogs,
    };
    let wake_pins = WakePins::new(peripherals.GPIO0, peripherals.GPIO6, peripherals.GPIO3);

    let (mut rtc, boot) = sleep::inspect_boot(&control.rtc, &wake_pins);
    boot.log(&rtc);
    if boot.record.boot_looping {
        sleep::enter_boot_loop_sleep(control, rtc);
    }
    let watchdogs = &control.watchdogs;
    watchdogs.feed();

    // The provisioning lives in the `config` partition and decides how lean
    // this wake is, so the stores are mounted (read-only) first.
    let flash: SharedFlash<'static> = RefCell::new(FlashStorage::new(peripherals.FLASH));
    let (mut stores, ota_partitions) = mount_stores(&flash, watchdogs);
    let ota_gate = match ota_partitions {
        Some(partitions) => OtaBootGate::inspect(&flash, partitions, watchdogs).await,
        None => None,
    };
    let firmware = ota_gate
        .as_ref()
        .map_or_else(FirmwareInfo::without_ota, OtaBootGate::firmware_info);
    let verifying = ota_gate
        .as_ref()
        .is_some_and(OtaBootGate::awaiting_verification);
    let config_store = stores.as_mut().map(|stores| &mut stores.config);
    let provisioning = provisioning::resolve(config_store, &BUILD_TIME_ENV).await;
    let lean_wake = provisioning.credentials().is_some()
        && boot.record.cause == ResetCause::DeepSleepWake
        && !verifying;
    log_banner(&provisioning, lean_wake, &firmware);
    watchdogs.feed();
    let mut self_tests_ok = true;
    if lean_wake {
        info!("provisioned deep-sleep wake: self-tests skipped");
    } else {
        if verifying {
            info!("OTA: new image awaiting verification: full boot, the self-tests gate it");
        }
        self_tests_ok = self_test::run(watchdogs).await;
    }

    let (pmu, pmu_ready) =
        pmu::bring_up(peripherals.I2C0, peripherals.GPIO15, peripherals.GPIO7).await;
    let pmu: Option<SharedPmu> = pmu.map(Mutex::new);
    if let Some(pmu) = pmu.as_ref() {
        pmu::clear_irqs(pmu, "at boot").await;
    }
    watchdogs.feed();

    let stored_config = match stores.as_mut() {
        Some(stores) => verify_stores(stores).await,
        None => None,
    };

    // Where bench mode starts from.
    let tier = rtc.last_battery_tier;
    #[cfg(feature = "self-test")]
    let tier = if lean_wake {
        tier
    } else {
        let mut battery = pmu::PmuBattery(pmu.as_ref());
        let (tier, passed) = self_test::simulated::run_dry_wake(&mut battery, watchdogs).await;
        self_tests_ok &= passed;
        tier
    };
    watchdogs.feed();

    // The OTA health gate: a new image is confirmed only after everything
    // above succeeded; a failed one resets into the previous image here.
    if let Some(gate) = ota_gate.as_ref() {
        let ceiling = &mut control.rtc.rwdt;
        let health = BootHealth {
            self_tests: self_tests_ok,
            pmu_ready,
            stores_mounted: stores.is_some(),
        };
        if cfg!(feature = "bench-ota-rollback-test") {
            bench::fail_ota_gate(gate, &flash, watchdogs, ceiling).await;
        } else {
            gate.confirm(&flash, watchdogs, &health, ceiling).await;
        }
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

    // The deep sleep this boot ends in, or `None` for bench mode.
    let sleep_s = match BootMode::choose(&provisioning, pmu.as_ref(), pmu_ready, stores.as_mut()) {
        BootMode::Wake {
            credentials,
            pmu,
            stores,
        } => {
            if boot.woke_by_button {
                let mut attended = AttendedWatchdogs::new(watchdogs, &mut control.rtc.rwdt);
                maintenance_window_on_usb(
                    pmu,
                    &mut console,
                    &mut stores.config,
                    &mut attended,
                    firmware,
                )
                .await;
            }
            let platform = BoardPlatform {
                watchdogs,
                ceiling: &mut control.rtc.rwdt,
                button: &wake_pins.button,
                pmu,
                rtc_memory: RtcMemory,
            };
            let config = boot_config(stored_config, credentials);
            wake::run(
                credentials,
                stores,
                &mut modem_pins,
                platform,
                &mut rtc,
                config,
            )
            .await
            .inspect_err(|error| error!("modem UART configuration failed: {error:?}; bench mode"))
            .ok()
        }
        #[cfg(feature = "bench-modem-test")]
        BootMode::ModemDiagnostic { pmu } => {
            let mut attended = AttendedWatchdogs::new(watchdogs, &mut control.rtc.rwdt);
            modem_diag::run(modem_diag::Diag {
                pmu,
                pmu_ready,
                modem_pins: &mut modem_pins,
                watchdogs,
                attended: &mut attended,
                apn: modem_diag::DiagApn::from_provisioning(&provisioning),
            })
            .await;
            info!("bench-modem-test: complete; entering idle bench console");
            None
        }
        BootMode::BenchDeepSleep => {
            Some(bench::deep_sleep_wake(&boot, &wake_pins, pmu.as_ref(), &mut rtc).await)
        }
        BootMode::Bench => None,
    };

    let Some(sleep_s) = sleep_s else {
        // The diagnostic dropped the UART and the control lines with the
        // modem off: high-impedance, as before a deep sleep.
        #[cfg(feature = "bench-modem-test")]
        let _isolated = modem_pins.isolate();
        let bench = Bench {
            button: &wake_pins.button,
            pmu: pmu.as_ref(),
            io: &mut console,
            watchdogs: AttendedWatchdogs::new(watchdogs, &mut control.rtc.rwdt),
            firmware,
            tier,
        };
        bench::run(bench, stores.as_mut().map(|stores| &mut stores.config)).await
    };
    sleep::enter_deep_sleep(control, wake_pins, modem_pins, pmu.as_ref(), rtc, sleep_s).await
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
    let on_usb = pmu::read_battery(pmu)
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

// ---------------------------------------------------------------------------
// Boot: banner, pin map, flash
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
            "  {rail:<6} {role}: {}{}",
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
