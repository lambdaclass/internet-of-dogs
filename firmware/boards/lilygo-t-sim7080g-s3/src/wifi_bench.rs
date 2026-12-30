//! `bench-wifi-scan`: Experiment B of `research/hybrid-positioning.md` §7.
//! How many access points does a passive scan hear, how fast, and with how
//! much heap? Compiled only with that feature; never in a production image.
//!
//! [`run`] is called once per boot, after the boot phases and before the
//! modem is powered, whatever the provisioning. It goes through
//! [`SETTINGS`] [`ROUNDS`] times, so that a site's scans of every setting
//! are spread over the same minutes, and ends with one summary per setting.
//! The board then goes on to `bench-modem-test`, if built with it, and drops
//! into bench mode. A reset starts another series.
//!
//! # One scan
//!
//! Radio on, scan, radio off: every scan pays for its own start-up, as the
//! scan of a real wake would, and a current profile shows one pulse per
//! scan. This module logs nothing while the radio is on. `esp-radio` scans one
//! channel or all of them, so 1/6/11 is three scans in a row whose results
//! are merged.
//!
//! Only the first start of a boot is `start=cold`: it includes the full RF
//! calibration. `esp-phy` keeps the result in RAM and skips it afterwards.
//! A collar that wakes from deep sleep has lost its RAM, so the cold figure
//! is the one that applies to it.
//!
//! # Rules
//!
//! - **Listens only:** passive scans and no connection, so nothing here asks
//!   the driver to transmit.
//! - **Private:** everything heard goes through the filter of
//!   [`collar_app::wifi_scan`], and the log has counts and signal strengths,
//!   never an SSID or a BSSID. `bench-wifi-raw-bssid` adds the BSSIDs that
//!   passed the filter; that log is private. Hidden networks are not asked
//!   for: they do not say whether they opted out.
//! - **The heap is the radio's:** [`run`] creates it, this module allocates
//!   nothing, and no other feature has one.
//! - **Watchdogs:** both layers are fed before every pass, and no pass waits
//!   longer than its dwell plus [`SCAN_MARGIN`].

use core::fmt;

use collar_app::wifi_scan::{AccessPoint, Bssid, HomeBssids, ScanResult, ScanSummary, ScanTally};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::peripherals::WIFI;
use esp_hal::ram;
use esp_radio::wifi::scan::{ScanConfig, ScanTypeConfig};
use esp_radio::wifi::{ControllerConfig, CountryInfo, SecondaryChannel, WifiController, WifiError};
use log::{error, info, warn};

use crate::watchdog::AttendedWatchdogs;

/// The radio's heap, in the RAM the bootloader leaves behind and in the RAM
/// the main stack grows into: the sizes of `esp-radio`'s own example. Its
/// documentation measures 47 to 57 KB for a station.
const RECLAIMED_HEAP: usize = 64 * 1024;
const MAIN_HEAP: usize = 36 * 1024;

/// Argentina: channels 1 to 13. ESP-IDF does not list it among the codes of
/// `esp_wifi_set_country_code`; `esp-radio` calls `esp_wifi_set_country`,
/// with the channels filled in.
const COUNTRY: [u8; 2] = *b"AR";

/// Tried only if the radio does not start with [`COUNTRY`], to tell a
/// refused country from a broken radio: `esp-radio`'s default, with the same
/// 13 channels.
const FALLBACK_COUNTRY: [u8; 2] = *b"CN";

/// The channels of [`COUNTRY`] that ESP-IDF's default domain leaves out.
const UPPER_CHANNELS: [u8; 2] = [12, 13];

/// How much longer than its dwell a pass may take.
const SCAN_MARGIN: Duration = Duration::from_secs(5);

/// Pause after a scan that failed.
const RETRY_PAUSE: Duration = Duration::from_secs(1);

/// Scans that may fail in a row before the series is given up.
const MAX_CONSECUTIVE_FAILURES: usize = SETTINGS.len();

/// Times each setting is scanned per boot: the 60 scans per site of Phase 2,
/// or a single round before a modem diagnostic. `BENCH_WIFI_ROUNDS` in the
/// build environment overrides it.
const ROUNDS: u16 = match option_env!("BENCH_WIFI_ROUNDS") {
    Some(rounds) if !rounds.is_empty() => match u16::from_str_radix(rounds, 10) {
        Ok(rounds) => rounds,
        Err(_) => 0,
    },
    _ if cfg!(feature = "bench-modem-test") => 1,
    _ => 60,
};
const _: () = assert!(ROUNDS > 0, "BENCH_WIFI_ROUNDS must be 1 to 65535");

/// The home access points, from `BENCH_HOME_BSSIDS` in the build
/// environment. They locate a home, and they are in the image: keep it
/// private too.
const HOME: Option<HomeBssids> = match option_env!("BENCH_HOME_BSSIDS") {
    Some(list) => HomeBssids::parse(list),
    None => Some(HomeBssids::NONE),
};
const _: () = assert!(
    HOME.is_some(),
    "BENCH_HOME_BSSIDS must be 1 to 8 addresses like aa:bb:cc:dd:ee:ff, comma-separated"
);

/// What a setting scans.
#[derive(Clone, Copy)]
enum Channels {
    /// One pass per channel.
    Each(&'static [u8]),
    /// One pass over every channel of the regulatory domain (1 to 13).
    All,
}

/// One of the scans compared.
struct Setting {
    name: &'static str,
    channels: Channels,
    /// Per channel.
    dwell_ms: u16,
}

/// The five settings of the plan.
const SETTINGS: [Setting; 5] = [
    Setting::three_channels("1/6/11@100ms", 100),
    Setting::three_channels("1/6/11@200ms", 200),
    Setting::three_channels("1/6/11@300ms", 300),
    Setting::three_channels("1/6/11@360ms", 360),
    Setting {
        name: "1-13@300ms",
        channels: Channels::All,
        dwell_ms: 300,
    },
];

impl Setting {
    const fn three_channels(name: &'static str, dwell_ms: u16) -> Self {
        Self {
            name,
            channels: Channels::Each(&[1, 6, 11]),
            dwell_ms,
        }
    }
}

/// Why a scan gave no result.
enum ScanError {
    /// The radio did not start.
    Start(WifiError),
    /// The driver refused the scan.
    Scan(WifiError),
    /// The driver never reported the end of the scan.
    Timeout,
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start(error) => write!(f, "the radio did not start ({error:?})"),
            Self::Scan(error) => write!(f, "the driver refused the scan ({error:?})"),
            Self::Timeout => f.write_str("the driver never reported the end of the scan"),
        }
    }
}

/// Heap use, bytes.
struct Heap {
    used: usize,
    free: usize,
    /// The most ever used, since boot.
    peak: usize,
}

impl Heap {
    fn now() -> Self {
        let stats = esp_alloc::HEAP.stats();
        Self {
            used: stats.current_usage,
            free: stats.size.saturating_sub(stats.current_usage),
            peak: stats.max_usage,
        }
    }
}

/// What one scan took.
struct Measured {
    /// The first radio start of this boot.
    cold: bool,
    /// Firmware boot to result, on the clock every log line uses.
    boot_to_result_ms: u64,
    /// Driver and RF start-up, calibration included if `cold`.
    radio_start: Duration,
    /// Start of the first pass to result.
    scan: Duration,
    /// With the result read and the radio still on.
    heap: Heap,
    /// Whether the driver tunes to channels 12 and 13, if this scan checked.
    upper_channels: Option<[Result<(), WifiError>; 2]>,
}

/// The Wi-Fi peripheral and what is known about it.
struct Radio {
    wifi: WIFI<'static>,
    country: [u8; 2],
    /// Whether the driver has ever started, that is, accepted `country`.
    started: bool,
    /// Whether channels 12 and 13 have been checked.
    channels_checked: bool,
}

/// Runs the whole series (see the module docs). The radio is off when it
/// returns.
pub async fn run(wifi: WIFI<'static>, watchdogs: &mut AttendedWatchdogs<'_>) {
    esp_alloc::heap_allocator!(#[ram(reclaimed)] size: RECLAIMED_HEAP);
    esp_alloc::heap_allocator!(size: MAIN_HEAP);

    let home = HOME.unwrap_or(HomeBssids::NONE);
    info!(
        "bench-wifi-scan: {} settings x {ROUNDS} round(s), passive; home BSSIDs: {}; heap {} B",
        SETTINGS.len(),
        if home.is_empty() {
            "none configured"
        } else {
            "configured"
        },
        Heap::now().free,
    );
    if cfg!(feature = "bench-wifi-raw-bssid") {
        warn!(
            "bench-wifi-raw-bssid: this log names access points, which locates it: keep it private"
        );
    }

    let mut radio = Radio {
        wifi,
        country: COUNTRY,
        started: false,
        channels_checked: false,
    };
    let mut tallies = [ScanTally::default(); SETTINGS.len()];
    let mut failures = 0;
    'series: for round in 1..=ROUNDS {
        for (setting, tally) in SETTINGS.iter().zip(&mut tallies) {
            let mut result = ScanResult::new();
            let first_start = !radio.started;
            let outcome = radio.scan(setting, &mut result, watchdogs).await;
            if first_start && radio.started {
                info!(
                    "bench-wifi-scan: the driver accepted country {} (channels 1-13)",
                    CountryName(radio.country)
                );
            }
            match outcome {
                Ok(measured) => {
                    failures = 0;
                    let summary = result.summary(&home);
                    tally.record(&summary);
                    log_scan(round, setting, &summary, &measured);
                    #[cfg(feature = "bench-wifi-raw-bssid")]
                    log_raw(round, setting, &result);
                }
                Err(error) => {
                    failures += 1;
                    tally.record_failure();
                    error!(
                        "bench-wifi-scan: round={round}/{ROUNDS} setting={} failed: {error}",
                        setting.name
                    );
                    if !radio.started {
                        radio.try_fallback_country();
                    }
                    if failures >= MAX_CONSECUTIVE_FAILURES {
                        error!("bench-wifi-scan: {failures} failures in a row: giving up");
                        break 'series;
                    }
                    Timer::after(RETRY_PAUSE).await;
                }
            }
        }
    }
    watchdogs.feed();

    for (setting, tally) in SETTINGS.iter().zip(&tallies) {
        info!("bench-wifi-scan: summary setting={} {tally}", setting.name);
    }
    let heap = Heap::now();
    info!(
        "bench-wifi-scan: finished, radio off; heap_used={} heap_free={} heap_peak={}",
        heap.used, heap.free, heap.peak
    );
}

impl Radio {
    /// Radio on, every pass of `setting` into `result`, radio off.
    async fn scan(
        &mut self,
        setting: &Setting,
        result: &mut ScanResult,
        watchdogs: &mut AttendedWatchdogs<'_>,
    ) -> Result<Measured, ScanError> {
        watchdogs.feed();
        let cold = !self.started;

        let begun = Instant::now();
        let mut controller = start(&mut self.wifi, self.country).map_err(ScanError::Start)?;
        let on = Instant::now();
        self.started = true;
        match setting.channels {
            Channels::Each(channels) => {
                for channel in channels {
                    let config = setting.scan_config().with_channel(*channel);
                    pass(&mut controller, &config, setting.dwell_ms, result).await?;
                    watchdogs.feed();
                }
            }
            Channels::All => {
                let dwell_ms = setting.dwell_ms.saturating_mul(13);
                pass(&mut controller, &setting.scan_config(), dwell_ms, result).await?;
            }
        }
        let done = Instant::now();
        let heap = Heap::now();
        let upper_channels =
            (!self.channels_checked).then(|| check_upper_channels(&mut controller));
        self.channels_checked = true;
        // Stops the driver and powers the radio down.
        drop(controller);
        watchdogs.feed();

        Ok(Measured {
            cold,
            boot_to_result_ms: done.as_millis(),
            radio_start: on.duration_since(begun),
            scan: done.duration_since(on),
            heap,
            upper_channels,
        })
    }

    /// The radio has never started: is it the country?
    fn try_fallback_country(&mut self) {
        let refused = self.country;
        if refused == FALLBACK_COUNTRY {
            return;
        }
        match start(&mut self.wifi, FALLBACK_COUNTRY).map(drop) {
            Ok(()) => {
                self.country = FALLBACK_COUNTRY;
                self.started = true;
                error!(
                    "bench-wifi-scan: the driver REFUSED country {} and accepted {}: carrying on \
                     with {}, also channels 1-13",
                    CountryName(refused),
                    CountryName(self.country),
                    CountryName(self.country)
                );
            }
            Err(error) => {
                error!(
                    "bench-wifi-scan: the radio does not start with country {} either: {error:?}",
                    CountryName(FALLBACK_COUNTRY)
                );
            }
        }
    }
}

/// Starts the driver. The radio stays on until the controller is dropped.
fn start<'a>(
    wifi: &'a mut WIFI<'static>,
    country: [u8; 2],
) -> Result<WifiController<'a>, WifiError> {
    let config = ControllerConfig::default().with_country_info(CountryInfo::from(country));
    WifiController::new(wifi.reborrow(), config)
}

impl Setting {
    fn scan_config(&self) -> ScanConfig {
        let dwell = esp_hal::time::Duration::from_millis(u64::from(self.dwell_ms));
        ScanConfig::default()
            .with_show_hidden(false)
            .with_scan_type(ScanTypeConfig::Passive(dwell))
    }
}

/// One driver scan of `dwell_ms` in all, added to `result`.
async fn pass(
    controller: &mut WifiController<'_>,
    config: &ScanConfig,
    dwell_ms: u16,
    result: &mut ScanResult,
) -> Result<(), ScanError> {
    let limit = Duration::from_millis(u64::from(dwell_ms)) + SCAN_MARGIN;
    let heard = with_timeout(limit, controller.scan_async(config))
        .await
        .map_err(|_| ScanError::Timeout)?
        .map_err(ScanError::Scan)?;
    for ap in heard {
        let seen = AccessPoint {
            bssid: Bssid::new(ap.bssid),
            channel: ap.channel,
            rssi_dbm: ap.signal_strength,
        };
        result.add(seen, ap.ssid.as_str(), ap.ssid.len());
    }
    Ok(())
}

/// Whether the driver tunes to channels 12 and 13. It should refuse them
/// outside the regulatory domain, while a scan that skipped them would only
/// come back sooner and hear nothing there.
fn check_upper_channels(controller: &mut WifiController<'_>) -> [Result<(), WifiError>; 2] {
    UPPER_CHANNELS.map(|channel| {
        controller.set_channel(channel, SecondaryChannel::None)?;
        match controller.channel()? {
            (tuned, _) if tuned == channel => Ok(()),
            _ => Err(WifiError::Other),
        }
    })
}

/// The publishable line of one scan.
fn log_scan(round: u16, setting: &Setting, summary: &ScanSummary, measured: &Measured) {
    info!(
        "bench-wifi-scan: round={round}/{ROUNDS} setting={} {summary} start={} \
         boot_to_result_ms={} radio_start_ms={} scan_ms={} heap_used={} heap_free={} heap_peak={}",
        setting.name,
        if measured.cold { "cold" } else { "warm" },
        measured.boot_to_result_ms,
        measured.radio_start.as_millis(),
        measured.scan.as_millis(),
        measured.heap.used,
        measured.heap.free,
        measured.heap.peak,
    );
    if let Some(upper_channels) = &measured.upper_channels {
        for (channel, tuned) in UPPER_CHANNELS.iter().zip(upper_channels) {
            match tuned {
                Ok(()) => info!("bench-wifi-scan: the driver accepted channel {channel}"),
                Err(error) => error!("bench-wifi-scan: channel {channel} REFUSED: {error:?}"),
            }
        }
    }
}

/// `bench-wifi-raw-bssid`: the access points that passed the filter, for the
/// provider lookups of Phase 3. Never an SSID.
#[cfg(feature = "bench-wifi-raw-bssid")]
fn log_raw(round: u16, setting: &Setting, result: &ScanResult) {
    for ap in result.reportable() {
        let [a, b, c, d, e, f] = ap.bssid.octets();
        info!(
            "bench-wifi-raw-bssid: PRIVATE round={round}/{ROUNDS} setting={} \
             bssid={a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x} channel={} rssi={}",
            setting.name, ap.channel, ap.rssi_dbm
        );
    }
}

/// A two-letter country code.
struct CountryName([u8; 2]);

impl fmt::Display for CountryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(core::str::from_utf8(&self.0).unwrap_or("??"))
    }
}
