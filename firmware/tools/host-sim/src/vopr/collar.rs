//! The simulated collar of a VOPR run.
//!
//! Everything that survives a wake is kept as raw bytes (the telemetry and
//! config partitions as [`SimNorFlash`] images, `RtcState` as its RTC-memory
//! encoding) and reopened at every boot. A wake runs the real
//! `tracker_core::run_wake_cycle` with `storage::TelemetryQueue`,
//! `storage::ConfigStore` and `sim7080g::ModemSession` over the simulated
//! SIM7080G. Every upload is bridged as in [`crate::e2e`], except that the
//! batch goes to the fault-injecting [`super::proxy`] over a real TCP
//! connection: whatever the collar receives from the proxy (or a dropped
//! connection, as a deactivated PDP context) is loaded into the simulated
//! modem before the adapter runs its full AT sequence.

use std::cell::RefCell;
use std::fmt;
use std::ops::Range;

use embassy_futures::block_on;
use sim7080g::sim::{NO_FIX_CGNSINF, SimConfig, SimControl, SimModem, SimUart};
use sim7080g::{
    CellularConfig, GnssCriteria, HttpEndpoint, MAX_HTTP_BODY_BYTES, Modem, ModemSession,
    ModemSlot, SAFE_BATCH_BODY_BYTES, SessionSettings, TlsConfig, encode_telemetry_batch_json,
    parse_cgnsinf,
};
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash};
use storage::{ConfigStore, StorageError, TelemetryQueue};
use tracker_core::cycle::QueueWrite;
use tracker_core::ports::{QueuePushOutcome, TelemetryUplink, UplinkResponse};
use tracker_core::{
    BatteryPercent, BatterySnapshot, Coordinates, DeviceConfig, RtcState, TelemetryFix, UnixTime,
    UploadOutcome, WakePorts, WakeSummary, run_wake_cycle,
};

use super::proxy::{BATCH_PATH, ProxyController, ProxyExchange};
use super::workload::{FUTURE_FIX_BASE, FlashTarget, Gnss, WakePlan};
use crate::backend_api::DeviceToken;
use crate::e2e::{APN, PlanBattery, REBOOT_S, SimClock, cgnsinf};
use crate::http_client::HttpClient;

/// Largest telemetry partition modelled, 4 KiB sectors.
pub const MAX_QUEUE_SECTORS: usize = 8;
const QUEUE_FLASH_BYTES: usize = MAX_QUEUE_SECTORS * SECTOR_SIZE;
const CONFIG_FLASH_BYTES: usize = 2 * SECTOR_SIZE;
const CONFIG_REGION: Range<u32> = 0..CONFIG_FLASH_BYTES as u32;
type QueueFlash = SimNorFlash<QUEUE_FLASH_BYTES>;
type ConfigFlash = SimNorFlash<CONFIG_FLASH_BYTES>;
/// Most fixes a scan reads (a full 8-sector queue holds 1023).
const SCAN_LIMIT: usize = 1200;
const PLACEHOLDER: TelemetryFix = TelemetryFix::new(Coordinates::ORIGIN, UnixTime::from_secs(0));

/// A harness failure of the simulated collar.
#[derive(Debug)]
pub struct CollarError(pub String);

impl fmt::Display for CollarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CollarError {}

impl From<StorageError> for CollarError {
    fn from(error: StorageError) -> Self {
        Self(format!("storage: {error}"))
    }
}

/// One upload request of the collar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollarExchange {
    /// `recorded_at` of the fixes read from the queue for the request.
    pub peeked: Vec<u32>,
    /// The ones the request carried.
    pub sent: Vec<u32>,
    /// How the proxy handled it (`None`: no coverage, nothing was sent).
    pub proxy: Option<ProxyExchange>,
    /// The collar's classification (`None`: transport error).
    pub outcome: Option<UploadOutcome>,
    /// `config_version` of the piggybacked configuration, if parsed.
    pub config_version: Option<u32>,
}

/// What one wake did.
#[derive(Clone, Debug)]
pub struct WakeResult {
    /// The controller's account.
    pub summary: WakeSummary,
    /// The configuration the wake ran with (as loaded at boot).
    pub config_at_boot: DeviceConfig,
    /// The wake reached deep sleep (no power cut hit it).
    pub committed: bool,
    /// For a planned cut: whether it hit.
    pub cut_hit: Option<bool>,
    /// Upload requests.
    pub exchanges: Vec<CollarExchange>,
    /// Wall clock at the start of the wake.
    pub utc_start: u64,
}

/// A real GNSS fix (parsed from a `+CGNSINF` report by the `sim7080g`
/// driver) `north_m` metres north of `HOME` at `utc`, with `battery_pct`
/// attached as the wake cycle would.
///
/// # Errors
///
/// The report does not parse into a fix.
pub fn gnss_fix(north_m: i32, utc: u32, battery_pct: u8) -> Result<TelemetryFix, CollarError> {
    let report = cgnsinf(north_m, utc);
    let sample = parse_cgnsinf(&format!("+CGNSINF: {report}"))
        .map_err(|error| CollarError(format!("+CGNSINF {report}: {error:?}")))?;
    let fix = GnssCriteria::DEFAULT
        .evaluate(&sample)
        .map_err(|error| CollarError(format!("+CGNSINF {report}: {error:?}")))?;
    Ok(fix.with_battery(BatteryPercent::saturating(battery_pct)))
}

fn queue_region(sectors: usize) -> Result<Range<u32>, CollarError> {
    if !(2..=MAX_QUEUE_SECTORS).contains(&sectors) {
        return Err(CollarError(format!(
            "telemetry partition of {sectors} sectors (2..={MAX_QUEUE_SECTORS} supported)"
        )));
    }
    let end = u32::try_from(sectors * SECTOR_SIZE)
        .map_err(|_| CollarError("partition too large".to_owned()))?;
    Ok(0..end)
}

/// Fixes a telemetry partition of `sectors` holds before the next push
/// evicts, measured with real fixes on a scratch flash.
///
/// # Errors
///
/// Storage failures, or no eviction within the scan limit.
pub fn probe_capacity(sectors: usize) -> Result<usize, CollarError> {
    let region = queue_region(sectors)?;
    let mut queue = TelemetryQueue::new(QueueFlash::new(), region)?;
    for index in 0..SCAN_LIMIT {
        let at = super::DEFAULT_EPOCH_UNIX + u32::try_from(index).unwrap_or(0);
        let fix = gnss_fix(0, at, 90)?;
        if let QueuePushOutcome::StoredWithEviction { .. } = block_on(queue.push(&fix))? {
            return Ok(index);
        }
    }
    Err(CollarError("the probe never evicted".to_owned()))
}

/// The collar: its persistent state as raw bytes.
pub struct Collar {
    uuid: [u8; 16],
    token: DeviceToken,
    rtc_memory: [u8; RtcState::ENCODED_LEN],
    queue_image: Box<[u8; QUEUE_FLASH_BYTES]>,
    queue_region: Range<u32>,
    config_image: Box<[u8; CONFIG_FLASH_BYTES]>,
    utc: u64,
    zero_to_one_bits: u64,
    queue_formats: u64,
}

impl fmt::Debug for Collar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Collar")
            .field("token", &self.token)
            .field("utc", &self.utc)
            .finish_non_exhaustive()
    }
}

impl Collar {
    /// Factory state: an erased telemetry partition of `queue_sectors`, a
    /// config partition holding the provisioned UUID at version 0, RTC
    /// memory holding power-on noise, the wall clock at `utc`.
    ///
    /// # Errors
    ///
    /// An unsupported partition size, or a storage failure.
    pub fn provision(
        uuid: [u8; 16],
        token: DeviceToken,
        utc: u64,
        queue_sectors: usize,
    ) -> Result<Self, CollarError> {
        let queue_region = queue_region(queue_sectors)?;
        let mut store = ConfigStore::new(ConfigFlash::new(), CONFIG_REGION)?;
        block_on(store.save(&DeviceConfig {
            device_id: uuid,
            config_version: 0,
            ..DeviceConfig::DEFAULT
        }))?;
        Ok(Self {
            uuid,
            token,
            rtc_memory: [0xA5; RtcState::ENCODED_LEN],
            queue_image: Box::new(*QueueFlash::new().image()),
            queue_region,
            config_image: Box::new(*store.into_flash().image()),
            utc,
            zero_to_one_bits: 0,
            queue_formats: 0,
        })
    }

    fn queue_flash(&self) -> QueueFlash {
        let mut flash = QueueFlash::new();
        *flash.image_mut() = *self.queue_image;
        flash
    }

    fn config_flash(&self) -> ConfigFlash {
        let mut flash = ConfigFlash::new();
        *flash.image_mut() = *self.config_image;
        flash
    }

    /// Queues `fixes` (a backlog from before the first wake).
    ///
    /// # Errors
    ///
    /// A storage failure, or a push that evicted.
    pub fn prefill(&mut self, fixes: &[TelemetryFix]) -> Result<(), CollarError> {
        let mut queue = TelemetryQueue::new(self.queue_flash(), self.queue_region.clone())?;
        for fix in fixes {
            if block_on(queue.push(fix))? != QueuePushOutcome::Stored {
                return Err(CollarError("the backlog overflowed the queue".to_owned()));
            }
        }
        *self.queue_image = *queue.into_flash().image();
        Ok(())
    }

    /// The fixes the next boot finds in the telemetry partition, oldest
    /// first (read from a copy of the raw image).
    ///
    /// # Errors
    ///
    /// A storage failure.
    pub fn scan(&self) -> Result<Vec<TelemetryFix>, CollarError> {
        let mut queue = TelemetryQueue::new(self.queue_flash(), self.queue_region.clone())?;
        let mut out = vec![PLACEHOLDER; SCAN_LIMIT];
        let count = block_on(queue.peek_batch(&mut out))?;
        out.truncate(count);
        Ok(out)
    }

    /// The configuration the next boot loads.
    ///
    /// # Errors
    ///
    /// A storage failure.
    pub fn load_config(&self) -> Result<DeviceConfig, CollarError> {
        let mut store = ConfigStore::new(self.config_flash(), CONFIG_REGION)?;
        Ok(block_on(store.load())?.unwrap_or(DeviceConfig::DEFAULT))
    }

    /// The `RtcState` the next boot decodes.
    #[must_use]
    pub fn rtc(&self) -> RtcState {
        RtcState::decode_or_default(&self.rtc_memory).0
    }

    /// Wall clock at the start of the next wake, Unix seconds.
    #[must_use]
    pub const fn utc(&self) -> u64 {
        self.utc
    }

    /// Bits any write tried to raise from 0 to 1 without an erase, on
    /// either partition, over the whole run.
    #[must_use]
    pub const fn zero_to_one_bits(&self) -> u64 {
        self.zero_to_one_bits
    }

    /// Times the telemetry queue had to erase its partition.
    #[must_use]
    pub const fn queue_formats(&self) -> u64 {
        self.queue_formats
    }

    /// The device token, redacted in `Debug` and `Display`.
    #[must_use]
    pub const fn token(&self) -> &DeviceToken {
        &self.token
    }

    /// Runs one wake of `plan`, uploading through the proxy at `proxy_url`.
    ///
    /// # Errors
    ///
    /// A harness failure (not a seeded fault).
    pub fn wake(
        &mut self,
        plan: &WakePlan,
        proxy_url: &str,
        controller: &ProxyController,
    ) -> Result<WakeResult, CollarError> {
        // Boot: everything from raw bytes.
        let (mut rtc, _) = RtcState::decode_or_default(&self.rtc_memory);
        let mut config_store = ConfigStore::new(self.config_flash(), CONFIG_REGION)?;
        let config = block_on(config_store.load())?.unwrap_or(DeviceConfig::DEFAULT);
        let mut config_flash = config_store.into_flash();
        let mut queue_flash = self.queue_flash();
        let cut = plan.cut;
        if let Some(cut) = cut.filter(|cut| cut.target == FlashTarget::Queue) {
            queue_flash.fail_after_ops(cut.op_index, cut.tear);
        }
        let mut queue = TelemetryQueue::new(queue_flash, self.queue_region.clone())?;

        let sim = SimModem::new(SimConfig {
            registration_polls: if plan.coverage { 1 } else { u32::MAX },
            ..SimConfig::DEFAULT
        });
        let utc_start = self.utc;
        let report = match plan.gnss {
            Gnss::Fix { north_m } => cgnsinf(
                north_m,
                u32::try_from(utc_start.saturating_add(2)).unwrap_or(u32::MAX),
            ),
            Gnss::Malformed { north_m } => cgnsinf(
                north_m,
                FUTURE_FIX_BASE.saturating_add(u32::try_from(plan.wake).unwrap_or(0)),
            ),
            Gnss::NoFix => NO_FIX_CGNSINF.to_owned(),
        };
        if !sim.set_gnss_report(&report) {
            return Err(CollarError(format!(
                "+CGNSINF report rejected by the simulator: {report}"
            )));
        }
        let slot = RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())));
        let endpoint = HttpEndpoint {
            base_url: proxy_url,
            tls: TlsConfig::PlainHttp,
            bearer_token: Some(self.token.expose()),
        };
        let session = ModemSession::new(
            &slot,
            SessionSettings::new(config.device_id, endpoint, CellularConfig::new(APN)),
        );
        let mut gnss = session.position_source();
        let client = HttpClient::new(proxy_url).map_err(|error| CollarError(error.to_string()))?;
        let mut uplink = VoprUplink {
            session: &session,
            sim: &sim,
            client,
            token: &self.token,
            device_id: config.device_id,
            coverage: plan.coverage,
            controller,
            exchanges: Vec::new(),
            fatal: None,
        };
        let mut battery = PlanBattery(BatterySnapshot {
            level: BatteryPercent::saturating(plan.battery_pct),
            charging: plan.charging,
        });
        let mut clock = SimClock::new(&sim);
        let summary = block_on(run_wake_cycle(
            &mut rtc,
            &config,
            WakePorts {
                gnss: &mut gnss,
                uplink: &mut uplink,
                queue: &mut queue,
                battery: &mut battery,
                clock: &mut clock,
            },
        ));
        let shutdown = block_on(session.power_off());
        if let Some(fatal) = uplink.fatal.take() {
            return Err(CollarError(fatal));
        }
        if !shutdown.is_ok_and(|report| report.rails_off) || sim.snapshot().dc3 {
            return Err(CollarError(format!(
                "modem not powered off at the end of the wake: {shutdown:?}"
            )));
        }
        if config.device_id != self.uuid {
            return Err(CollarError(
                "the configuration lost the provisioned device id".to_owned(),
            ));
        }
        let exchanges = uplink.exchanges;
        let elapsed = u64::from(tracker_core::ports::WakeClock::elapsed_s(&mut clock));

        let queue_stats = queue.stats();
        let flash = queue.into_flash();
        self.zero_to_one_bits += u64::from(flash.stats().zero_to_one_bits);
        self.queue_formats += u64::from(queue_stats.formats);
        let queue_powered = flash.is_powered();
        *self.queue_image = *flash.image();
        if summary.queue_write == QueueWrite::Failed && queue_powered {
            return Err(CollarError(
                "the telemetry queue failed a push without a power cut".to_owned(),
            ));
        }

        let mut cut_hit = cut.map(|cut| cut.target == FlashTarget::Queue && !queue_powered);
        let mut config_powered = true;
        if queue_powered && let Some(update) = summary.config_update {
            // The board persists the new configuration right before deep
            // sleep.
            let config_cut = cut.filter(|cut| cut.target == FlashTarget::Config);
            if let Some(cut) = config_cut {
                config_flash.fail_after_ops(cut.op_index, cut.tear);
            }
            let mut store = ConfigStore::new(config_flash, CONFIG_REGION)?;
            let saved = block_on(store.save(&update));
            config_flash = store.into_flash();
            config_powered = config_flash.is_powered();
            if config_powered {
                saved?;
            }
            if config_cut.is_some() {
                cut_hit = Some(!config_powered);
            }
        }
        self.zero_to_one_bits += u64::from(config_flash.stats().zero_to_one_bits);
        *self.config_image = *config_flash.image();

        let committed = queue_powered && config_powered;
        if committed {
            self.rtc_memory = rtc.encode();
            self.utc = self
                .utc
                .saturating_add(elapsed)
                .saturating_add(u64::from(summary.next_sleep_s));
        } else {
            // Brown-out: RTC memory keeps the image of the last sleep.
            self.utc = self
                .utc
                .saturating_add(elapsed.max(1))
                .saturating_add(REBOOT_S);
        }
        Ok(WakeResult {
            summary,
            config_at_boot: config,
            committed,
            cut_hit,
            exchanges,
            utc_start,
        })
    }
}

/// Why the bridge failed a request.
#[derive(Debug)]
enum BridgeError {
    /// The adapter failed (no status), as the collar must see it.
    Session,
    /// The harness failed (recorded as fatal; the run aborts).
    Harness,
}

/// The collar's uplink with the simulated modem's HTTP exchange bridged
/// through the proxy (see the module docs).
struct VoprUplink<'s, 'a> {
    session: &'s ModemSession<'a, SimUart<'a>, SimControl<'a>>,
    sim: &'a SimModem,
    client: HttpClient,
    token: &'a DeviceToken,
    device_id: [u8; 16],
    coverage: bool,
    controller: &'a ProxyController,
    exchanges: Vec<CollarExchange>,
    fatal: Option<String>,
}

impl VoprUplink<'_, '_> {
    fn harness_error(&mut self, message: String) -> BridgeError {
        self.fatal.get_or_insert(message);
        BridgeError::Harness
    }
}

impl TelemetryUplink for VoprUplink<'_, '_> {
    type Error = BridgeError;
    const MAX_BATCH_FIXES: usize = tracker_core::cycle::MAX_BATCH_FIXES;

    async fn upload(&mut self, batch: &[TelemetryFix]) -> Result<UplinkResponse, BridgeError> {
        let mut buf = [0_u8; SAFE_BATCH_BODY_BYTES];
        // The bytes the modem will send: the uplink stamps its signal
        // strength on the fixes without one.
        let stamped = crate::e2e::stamp_like_the_uplink(batch);
        let (len, packed) = encode_telemetry_batch_json(&self.device_id, &stamped, &mut buf)
            .map_err(|error| self.harness_error(format!("encoding the batch: {error}")))?;
        let body = buf.get(..len).unwrap_or_default();
        let peeked: Vec<u32> = batch
            .iter()
            .map(|fix| fix.recorded_at().as_secs())
            .collect();
        let sent: Vec<u32> = peeked.iter().take(packed).copied().collect();

        let mut proxy = None;
        if self.coverage {
            let authorization = format!("Bearer {}", self.token.expose());
            match self.client.request(
                "POST",
                BATCH_PATH,
                &[("Authorization", &authorization)],
                Some(body),
            ) {
                Ok(response) => {
                    if !self.sim.set_http_response(response.status, &response.body) {
                        return Err(self.harness_error(format!(
                            "an answer of {} B exceeds the simulated modem buffer",
                            response.body.len()
                        )));
                    }
                }
                // The connection died without an answer: the modem loses
                // its PDP context on `AT+SHREQ`.
                Err(_) => self
                    .sim
                    .configure(|config| config.drop_pdp_on_request = true),
            }
            let mut records = self.controller.take_exchanges();
            if records.len() != 1 {
                return Err(self.harness_error(format!(
                    "the proxy recorded {} exchanges for one request",
                    records.len()
                )));
            }
            proxy = records.pop();
        }

        let result = self.session.uplink().upload(batch).await;
        self.sim
            .configure(|config| config.drop_pdp_on_request = false);
        self.sim.clear_http_response();

        if self.coverage {
            let mut modem_body = [0_u8; MAX_HTTP_BODY_BYTES];
            let modem_len = self.sim.last_body(&mut modem_body);
            if modem_body.get(..modem_len) != Some(body) {
                return Err(self.harness_error(
                    "the modem sent a different body than the proxy received".to_owned(),
                ));
            }
        }
        if let Ok(response) = &result
            && response.fixes_sent != Some(packed)
        {
            return Err(self.harness_error(format!(
                "adapter sent {:?} fixes, encoder packed {packed}",
                response.fixes_sent
            )));
        }
        let collar_status = proxy.as_ref().and_then(|record| record.collar_status);
        let outcome = result.as_ref().ok().map(|response| response.outcome);
        if outcome.is_some() != collar_status.is_some()
            || collar_status
                .is_some_and(|status| outcome != Some(UploadOutcome::from_http_status(status)))
        {
            return Err(self.harness_error(format!(
                "the collar concluded {outcome:?} from status {collar_status:?}"
            )));
        }
        self.exchanges.push(CollarExchange {
            peeked,
            sent,
            proxy,
            outcome,
            config_version: result
                .as_ref()
                .ok()
                .and_then(|response| response.config_update)
                .map(|config| config.config_version),
        });
        result.map_err(|_| BridgeError::Session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gnss_fixes_parse_and_capacity_is_measured() {
        let fix = gnss_fix(400, super::super::DEFAULT_EPOCH_UNIX, 55).unwrap();
        assert_eq!(
            fix.recorded_at().as_secs(),
            super::super::DEFAULT_EPOCH_UNIX
        );
        assert_eq!(fix.battery().map(BatteryPercent::get), Some(55));
        let small = probe_capacity(2).unwrap();
        assert!(small > 100, "{small}");
        assert!(probe_capacity(3).unwrap() > small);
        assert!(probe_capacity(1).is_err());
    }
}
