//! `collar_app::wake` on this board: the modem on its pins, and the clock,
//! button, watchdogs, RTC memory and rails behind [`WakePlatform`].

use core::cell::RefCell;

use collar_app::Progress;
use collar_app::provisioning::RuntimeCredentials;
use collar_app::wake::{Wake, WakePlatform, run_wake};
use embassy_time::Timer;
use esp_hal::gpio::Input;
use esp_hal::rtc_cntl::Rwdt;
use esp_hal::time::Instant;
use esp_hal::uart::ConfigError;
use sim7080g::{CellularConfig, Modem, ModemSession, ModemSlot, SessionSettings};
use tracker_core::{DeviceConfig, RtcState};

use crate::Stores;
use crate::modem_hw::{BoardModemControl, ModemPins, ModemUart};
use crate::pmu::{self, PmuBattery, SharedPmu};
use crate::rtc_mem::RtcMemory;
use crate::watchdog::Watchdogs;

/// Longest wait for neighbor cells, once per attach
/// ([`SessionSettings::ceng_neighbor_wait_ms`]). 30 s covers the 28 s an
/// indoor bench needed for two. The fleet image does not wait.
pub const CENG_NEIGHBOR_WAIT_MS: u32 = if cfg!(feature = "ceng-neighbor-wait") {
    30_000
} else {
    0
};

/// The modem in whichever state it is, shared by the wake's port adapters.
type BoardModemSlot<'p> = RefCell<ModemSlot<ModemUart<'p>, BoardModemControl<'p>>>;

/// The board side of one wake.
pub struct BoardPlatform<'a> {
    /// The phase watchdog, fed at every progress boundary.
    pub watchdogs: &'a Watchdogs,
    /// The wake ceiling (`Rtc::rwdt`). Reachable only through
    /// [`WakePlatform::feed_between_cycles`]: neither the modem driver nor
    /// a wake cycle can name it.
    pub ceiling: &'a mut Rwdt,
    /// The user button ends a warm Live wait early.
    pub button: &'a Input<'static>,
    /// The modem rails, for the last-resort cut.
    pub pmu: &'a SharedPmu,
    /// The images kept across a reset.
    pub rtc_memory: RtcMemory,
}

impl Progress for BoardPlatform<'_> {
    fn feed(&self) {
        self.watchdogs.feed();
    }
}

impl WakePlatform for BoardPlatform<'_> {
    type Images = RtcMemory;

    fn uptime_us(&self) -> u64 {
        Instant::now().duration_since_epoch().as_micros()
    }

    fn button_pressed(&self) -> bool {
        self.button.is_low()
    }

    async fn wait_1s(&mut self) {
        Timer::after_secs(1).await;
    }

    fn feed_between_cycles(&mut self) {
        self.watchdogs.feed_between_live_cycles(self.ceiling);
    }

    fn rtc_images(&mut self) -> &mut RtcMemory {
        &mut self.rtc_memory
    }

    async fn cut_modem_rails(&mut self) {
        pmu::cut_modem_rails(self.pmu).await;
    }
}

/// One provisioned wake ([`run_wake`]) over the real modem, PMU and flash.
/// Returns the sleep the controller chose. The modem drivers are dropped on
/// return, so the pins are back in `modem_pins`.
///
/// # Errors
///
/// The modem UART rejected its configuration (nothing was powered).
pub async fn run(
    credentials: &RuntimeCredentials,
    stores: &mut Stores<'_, '_>,
    modem_pins: &mut ModemPins,
    mut platform: BoardPlatform<'_>,
    rtc: &mut RtcState,
    config: DeviceConfig,
) -> Result<u32, ConfigError> {
    let (uart, control) = modem_pins.attach(platform.pmu, platform.watchdogs)?;
    let slot: BoardModemSlot<'_> = RefCell::new(ModemSlot::Off(Modem::new(uart, control)));
    let settings = SessionSettings {
        ceng_neighbor_wait_ms: CENG_NEIGHBOR_WAIT_MS,
        ..SessionSettings::new(
            credentials.device_id(),
            credentials.endpoint(),
            CellularConfig::new(credentials.apn()),
        )
    };
    let session = ModemSession::new(&slot, settings);
    let mut battery = PmuBattery(Some(platform.pmu));
    let wake = Wake {
        session: &session,
        ca_cert_name: credentials.ca_cert_name(),
        config_store: &mut stores.config,
        queue: &mut stores.queue,
        battery: &mut battery,
        platform: &mut platform,
        rtc,
    };
    Ok(run_wake(wake, config).await)
}
