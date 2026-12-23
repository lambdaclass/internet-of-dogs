//! The simulated collar that [`crate::e2e`] and [`crate::vopr`] run.
//!
//! [`SimCollar`] keeps everything that survives a wake as raw bytes (the
//! telemetry and config partitions as [`SimNorFlash`] images, `RtcState` as
//! its RTC-memory encoding) and reopens it at every boot. A wake
//! ([`SimCollar::wake`]) runs the real `tracker_core::run_wake_cycle` with
//! `storage::TelemetryQueue`, `storage::ConfigStore` and
//! `sim7080g::ModemSession` (GNSS fix and batch uplink) over the simulated
//! SIM7080G ([`SimModem`]).
//!
//! The simulated modem has no network, so each upload is **bridged**: the
//! batch body (`encode_telemetry_batch_json` over the fixes with the
//! simulated modem's signal strength stamped on as the uplink does,
//! [`SIM_SESSION_RSSI_DBM`]: the same bytes the modem will send) is handed to
//! a [`Carrier`] with the device's bearer token, the answer it brings back
//! is loaded into the simulated modem (no answer deactivates the PDP
//! context), and then the adapter runs the full AT sequence (`AT+SHBOD`,
//! `AT+SHREQ`, chunked `AT+SHREAD=<offset>,<len>`) and parses the piggybacked
//! `"config"` with the streaming `ConfigExtractor`. The bridge checks that
//! the modem sent exactly the bytes the carrier took, and that the collar
//! classified exactly the status the carrier brought.

use std::cell::RefCell;
use std::fmt;
use std::ops::Range;

use embassy_futures::block_on;
use sim7080g::cellular::csq_to_dbm;
use sim7080g::sim::{NO_FIX_CGNSINF, SimConfig, SimControl, SimModem, SimUart};
use sim7080g::{
    CellularConfig, GnssCriteria, HttpEndpoint, MAX_HTTP_BODY_BYTES, MIN_VALID_UNIX_TIME, Modem,
    ModemSession, ModemSlot, SAFE_BATCH_BODY_BYTES, SessionSettings, TlsConfig,
    encode_telemetry_batch_json, format_rfc3339_utc, parse_cgnsinf, with_session_rssi,
};
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash, Tear};
use storage::{ConfigStore, StorageError, TelemetryQueue};
use tracker_core::cycle::QueueWrite;
use tracker_core::ports::{QueuePushOutcome, TelemetryUplink, UplinkResponse, WakeClock};
use tracker_core::sim::FixedBattery;
use tracker_core::{
    BatteryPercent, DeviceConfig, MicroDegrees, RtcState, TelemetryFix, UnixTime, UploadOutcome,
    WakePorts, WakeSummary, run_wake_cycle,
};

use crate::backend_api::{DeviceToken, HttpResponse};

/// Centre of the Home safe zone (microdegrees).
pub const HOME: (i32, i32) = (-34_603_700, -58_381_600);
/// Radius of the Home safe zone, metres.
pub const SAFE_ZONE_RADIUS_M: f64 = 150.0;
/// One metre of latitude, to within 0.1 %.
pub const MICRODEG_PER_METRE: i32 = 9;
/// The signal strength the simulated modem reports (`+CSQ` code
/// `SimConfig::DEFAULT.csq`), which `ModemSession` stamps on every fix
/// without one once it has attached.
pub const SIM_SESSION_RSSI_DBM: Option<i16> = csq_to_dbm(SimConfig::DEFAULT.csq);
/// Largest telemetry partition modelled, 4 KiB sectors.
pub const MAX_QUEUE_SECTORS: usize = 8;

/// APN of the simulated attach.
const APN: &str = "iot.e2e";
/// Reset-to-boot time after a brown-out.
const REBOOT_S: u64 = 2;
/// Most fixes a scan reads (a full 8-sector queue holds 1023).
const SCAN_LIMIT: usize = 1200;

const QUEUE_FLASH_BYTES: usize = MAX_QUEUE_SECTORS * SECTOR_SIZE;
const CONFIG_FLASH_BYTES: usize = 2 * SECTOR_SIZE;
const CONFIG_REGION: Range<u32> = 0..CONFIG_FLASH_BYTES as u32;
type QueueFlash = SimNorFlash<QUEUE_FLASH_BYTES>;
type ConfigFlash = SimNorFlash<CONFIG_FLASH_BYTES>;

/// A harness failure of the simulated collar (never a simulated fault).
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

/// Which partition a power cut hits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlashTarget {
    /// The telemetry queue (`TelemetryQueue` push and pops).
    Queue,
    /// The configuration store (`ConfigStore::save`).
    Config,
}

/// A power cut during the `op_index`-th mutating flash operation of the
/// wake on `target`, torn as `tear`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlashCut {
    /// Partition.
    pub target: FlashTarget,
    /// 1-based mutating operation (write or erase) that fails.
    pub op_index: u32,
    /// How much of that operation reaches the cells.
    pub tear: Tear,
}

impl fmt::Display for FlashCut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let target = match self.target {
            FlashTarget::Queue => "queue",
            FlashTarget::Config => "config",
        };
        write!(f, "{target}@{}:{:?}", self.op_index, self.tear)
    }
}

/// A fix the simulated GNSS reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GnssReport {
    /// Metres north of [`HOME`].
    pub north_m: i32,
    /// The UTC time it carries, Unix seconds.
    pub utc: u32,
}

impl GnssReport {
    /// `+CGNSINF` body of a good 3D fix (4.5 km/h, HDOP 1.1, HPA 15.9 m), in
    /// the 18 fields of a real SIM7080G.
    fn cgnsinf(self) -> String {
        let stamp = format_rfc3339_utc(UnixTime::from_secs(self.utc));
        let digits: String = String::from_utf8_lossy(&stamp)
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
        let latitude = MicroDegrees::new(HOME.0 + self.north_m * MICRODEG_PER_METRE);
        let longitude = MicroDegrees::new(HOME.1);
        format!(
            "1,1,{digits}.000,{latitude},{longitude},25.500,4.500,90.0,0,,1.1,1.6,1.2,,12,,15.9,19.3"
        )
    }

    /// The fix the `sim7080g` driver parses from this report, with
    /// `battery_pct` attached as the wake cycle would.
    ///
    /// # Errors
    ///
    /// The report does not parse into a fix.
    pub fn fix(self, battery_pct: u8) -> Result<TelemetryFix, CollarError> {
        let report = self.cgnsinf();
        let sample = parse_cgnsinf(&format!("+CGNSINF: {report}"))
            .map_err(|error| CollarError(format!("+CGNSINF {report}: {error:?}")))?;
        let fix = GnssCriteria::DEFAULT
            .evaluate(&sample)
            .map_err(|error| CollarError(format!("+CGNSINF {report}: {error:?}")))?;
        Ok(fix.with_battery(BatteryPercent::saturating(battery_pct)))
    }
}

/// The world around the collar during one wake.
#[derive(Clone, Copy, Debug)]
pub struct WakeInput {
    /// What the GNSS reports (`None`: no fix before the timeout).
    pub gnss: Option<GnssReport>,
    /// Battery level the PMU reports.
    pub battery_pct: u8,
    /// External power present.
    pub charging: bool,
    /// LTE coverage (otherwise registration never completes and nothing is
    /// sent).
    pub coverage: bool,
    /// A flash power cut.
    pub cut: Option<FlashCut>,
}

/// Takes the collar's upload requests to the backend, in place of the
/// network the simulated modem does not have.
pub trait Carrier {
    /// The carrier's own account of one request.
    type Record;

    /// The base URL the collar is configured with.
    fn base_url(&self) -> &str;

    /// Carries one `POST /api/v1/telemetry/batch` with the collar's token.
    ///
    /// # Errors
    ///
    /// A harness failure: the run aborts.
    fn carry(
        &mut self,
        token: &DeviceToken,
        body: &[u8],
    ) -> Result<Carried<Self::Record>, CollarError>;
}

/// What a [`Carrier`] brings back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried<R> {
    /// The answer the collar gets (`None`: the connection died).
    pub answer: Option<HttpResponse>,
    /// The carrier's account of the request.
    pub record: R,
}

/// One upload request of the collar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollarExchange<R> {
    /// `recorded_at` of the fixes read from the queue for the request.
    pub peeked: Vec<u32>,
    /// The ones the request carried.
    pub sent: Vec<u32>,
    /// The carrier's account (`None`: no coverage, nothing was sent).
    pub record: Option<R>,
    /// The collar's classification (`None`: transport error).
    pub outcome: Option<UploadOutcome>,
    /// `config_version` of the piggybacked configuration, if parsed.
    pub config_version: Option<u32>,
}

/// What one wake did.
#[derive(Clone, Debug)]
pub struct WakeResult<R> {
    /// The controller's account.
    pub summary: WakeSummary,
    /// The configuration the wake ran with (as loaded at boot).
    pub config_at_boot: DeviceConfig,
    /// The wake reached deep sleep (no power cut hit it).
    pub committed: bool,
    /// For a planned cut: whether it hit.
    pub cut_hit: Option<bool>,
    /// Upload requests.
    pub exchanges: Vec<CollarExchange<R>>,
    /// Wall clock at the start of the wake.
    pub utc_start: u64,
}

fn queue_region(sectors: usize) -> Result<Range<u32>, CollarError> {
    if !(2..=MAX_QUEUE_SECTORS).contains(&sectors) {
        return Err(CollarError(format!(
            "telemetry partition of {sectors} sectors (2..={MAX_QUEUE_SECTORS} supported)"
        )));
    }
    Ok(0..u32::try_from(sectors * SECTOR_SIZE).expect("at most eight sectors"))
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
    for (index, utc) in (MIN_VALID_UNIX_TIME..).take(SCAN_LIMIT).enumerate() {
        let fix = GnssReport { north_m: 0, utc }.fix(90)?;
        if let QueuePushOutcome::StoredWithEviction { .. } = block_on(queue.push(&fix))? {
            return Ok(index);
        }
    }
    Err(CollarError("the probe never evicted".to_owned()))
}

/// The collar: its persistent state as raw bytes.
pub struct SimCollar {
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

impl fmt::Debug for SimCollar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SimCollar")
            .field("token", &self.token)
            .field("utc", &self.utc)
            .finish_non_exhaustive()
    }
}

impl SimCollar {
    /// Factory state: an erased telemetry partition of `queue_sectors`, a
    /// config partition holding the provisioned UUID at version 0 (the
    /// backend's v1 is newer), RTC memory holding power-on noise, the wall
    /// clock at `utc`.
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

    fn config_store(&self) -> Result<ConfigStore<ConfigFlash>, CollarError> {
        let mut flash = ConfigFlash::new();
        *flash.image_mut() = *self.config_image;
        Ok(ConfigStore::new(flash, CONFIG_REGION)?)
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
        let mut out = vec![TelemetryFix::PLACEHOLDER; SCAN_LIMIT];
        let count = block_on(queue.peek_batch(&mut out))?;
        out.truncate(count);
        Ok(out)
    }

    /// The configuration the next boot loads.
    ///
    /// # Errors
    ///
    /// A storage failure, or an empty config partition (a provisioned collar
    /// always has a configuration).
    pub fn load_config(&self) -> Result<DeviceConfig, CollarError> {
        load(&mut self.config_store()?)
    }

    /// The `RtcState` the next boot decodes.
    #[must_use]
    pub fn rtc(&self) -> RtcState {
        RtcState::decode_or_default(&self.rtc_memory).0
    }

    /// The RTC-memory image of the last completed sleep.
    #[must_use]
    pub const fn rtc_memory(&self) -> &[u8; RtcState::ENCODED_LEN] {
        &self.rtc_memory
    }

    /// When a fix of the next wake is taken, Unix seconds.
    #[must_use]
    pub fn next_fix_utc(&self) -> u32 {
        u32::try_from(self.utc + 2).expect("the simulated clock is before 2106")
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

    /// Re-provisions the collar with a rotated token.
    pub fn set_token(&mut self, token: DeviceToken) {
        self.token = token;
    }

    /// Runs one wake, uploading through `carrier`.
    ///
    /// # Errors
    ///
    /// A harness failure (not a simulated fault).
    pub fn wake<C: Carrier>(
        &mut self,
        input: &WakeInput,
        carrier: &mut C,
    ) -> Result<WakeResult<C::Record>, CollarError> {
        // Boot: everything from raw bytes.
        let mut rtc = self.rtc();
        let mut config_store = self.config_store()?;
        let config = load(&mut config_store)?;
        let mut config_flash = config_store.into_flash();
        let mut queue_flash = self.queue_flash();
        let cut_on = |target| input.cut.filter(|cut| cut.target == target);
        if let Some(cut) = cut_on(FlashTarget::Queue) {
            queue_flash.fail_after_ops(cut.op_index, cut.tear);
        }
        let mut queue = TelemetryQueue::new(queue_flash, self.queue_region.clone())?;

        let sim = SimModem::new(SimConfig {
            registration_polls: if input.coverage { 1 } else { u32::MAX },
            ..SimConfig::DEFAULT
        });
        let report = input
            .gnss
            .map_or_else(|| NO_FIX_CGNSINF.to_owned(), GnssReport::cgnsinf);
        if !sim.set_gnss_report(&report) {
            return Err(CollarError(format!(
                "+CGNSINF report rejected by the simulator: {report}"
            )));
        }
        let slot = RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())));
        let base_url = carrier.base_url().to_owned();
        let endpoint = HttpEndpoint {
            base_url: &base_url,
            tls: TlsConfig::PlainHttp,
            bearer_token: Some(self.token.expose()),
        };
        let session = ModemSession::new(
            &slot,
            SessionSettings::new(config.device_id, endpoint, CellularConfig::new(APN)),
        );
        let mut uplink = BridgedUplink {
            session: &session,
            sim: &sim,
            carrier,
            token: &self.token,
            device_id: config.device_id,
            coverage: input.coverage,
            exchanges: Vec::new(),
            fatal: None,
        };
        let mut clock = ModemClock(&sim);
        let summary = block_on(run_wake_cycle(
            &mut rtc,
            &config,
            WakePorts {
                gnss: &mut &session,
                uplink: &mut uplink,
                queue: &mut queue,
                battery: &mut FixedBattery::new(
                    BatteryPercent::saturating(input.battery_pct),
                    input.charging,
                ),
                clock: &mut clock,
            },
        ));
        let shutdown = block_on(session.power_off());
        if let Some(fatal) = uplink.fatal {
            return Err(fatal);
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
        let elapsed = u64::from(clock.elapsed_s());

        self.queue_formats += u64::from(queue.stats().formats);
        let flash = queue.into_flash();
        self.zero_to_one_bits += u64::from(flash.stats().zero_to_one_bits);
        let queue_powered = flash.is_powered();
        *self.queue_image = *flash.image();
        if summary.queue_write == QueueWrite::Failed && queue_powered {
            return Err(CollarError(
                "the telemetry queue failed a push without a power cut".to_owned(),
            ));
        }

        let mut cut_hit = input
            .cut
            .map(|cut| cut.target == FlashTarget::Queue && !queue_powered);
        let mut config_powered = true;
        if queue_powered && let Some(update) = summary.config_update {
            // The board persists the new configuration right before deep
            // sleep.
            let config_cut = cut_on(FlashTarget::Config);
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

        let utc_start = self.utc;
        let committed = queue_powered && config_powered;
        if committed {
            // The board saves the RTC state right before deep sleep.
            self.rtc_memory = rtc.encode();
            self.utc += elapsed + u64::from(summary.next_sleep_s);
        } else {
            // Brown-out: RTC memory keeps the image of the last sleep, the
            // flash is exactly what the cut left.
            self.utc += elapsed.max(1) + REBOOT_S;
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

fn load(store: &mut ConfigStore<ConfigFlash>) -> Result<DeviceConfig, CollarError> {
    block_on(store.load())?
        .ok_or_else(|| CollarError("the config partition holds no configuration".to_owned()))
}

/// Wake clock on the simulated modem's virtual time (every AT command,
/// registration poll and GNSS poll advances it).
struct ModemClock<'a>(&'a SimModem<'a>);

impl WakeClock for ModemClock<'_> {
    fn elapsed_s(&mut self) -> u32 {
        u32::try_from(self.0.snapshot().now_ms / 1000).expect("a wake lasts less than 136 years")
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
/// through a [`Carrier`] (see the module docs).
struct BridgedUplink<'s, 'a, C: Carrier> {
    session: &'s ModemSession<'a, SimUart<'a>, SimControl<'a>>,
    sim: &'a SimModem<'a>,
    carrier: &'s mut C,
    token: &'a DeviceToken,
    device_id: [u8; 16],
    coverage: bool,
    exchanges: Vec<CollarExchange<C::Record>>,
    fatal: Option<CollarError>,
}

impl<C: Carrier> BridgedUplink<'_, '_, C> {
    /// One request; the outer error is a harness failure.
    async fn bridge(
        &mut self,
        batch: &[TelemetryFix],
    ) -> Result<Result<UplinkResponse, BridgeError>, CollarError> {
        let mut buf = [0_u8; SAFE_BATCH_BODY_BYTES];
        // The bytes the modem will send: the uplink stamps its signal
        // strength on the fixes without one.
        let stamped: Vec<TelemetryFix> = batch
            .iter()
            .map(|fix| with_session_rssi(*fix, SIM_SESSION_RSSI_DBM))
            .collect();
        let (len, packed) = encode_telemetry_batch_json(&self.device_id, &stamped, &mut buf)
            .map_err(|error| CollarError(format!("encoding the batch: {error}")))?;
        let body = &buf[..len];
        let peeked: Vec<u32> = batch
            .iter()
            .map(|fix| fix.recorded_at().as_secs())
            .collect();

        let mut record = None;
        let mut status = None;
        if self.coverage {
            let carried = self.carrier.carry(self.token, body)?;
            record = Some(carried.record);
            if let Some(answer) = carried.answer {
                if !self.sim.set_http_response(answer.status, &answer.body) {
                    return Err(CollarError(format!(
                        "an answer of {} B exceeds the simulated modem buffer",
                        answer.body.len()
                    )));
                }
                status = Some(answer.status);
            } else {
                // The connection died without an answer: the modem loses its
                // PDP context on `AT+SHREQ`.
                self.sim
                    .configure(|config| config.drop_pdp_on_request = true);
            }
        }

        let result = self.session.upload(batch).await;
        self.sim
            .configure(|config| config.drop_pdp_on_request = false);
        self.sim.clear_http_response();

        if self.coverage {
            let mut modem_body = [0_u8; MAX_HTTP_BODY_BYTES];
            let modem_len = self.sim.last_body(&mut modem_body);
            if &modem_body[..modem_len] != body {
                return Err(CollarError(
                    "the modem sent a different body than the backend's side received".to_owned(),
                ));
            }
        }
        if let Ok(response) = &result
            && response.fixes_sent != Some(packed)
        {
            return Err(CollarError(format!(
                "adapter sent {:?} fixes, encoder packed {packed}",
                response.fixes_sent
            )));
        }
        let outcome = result.as_ref().ok().map(|response| response.outcome);
        if outcome != status.map(UploadOutcome::from_http_status) {
            return Err(CollarError(format!(
                "the collar concluded {outcome:?} from status {status:?}: {:?}",
                result.err()
            )));
        }
        self.exchanges.push(CollarExchange {
            sent: peeked[..packed].to_vec(),
            peeked,
            record,
            outcome,
            config_version: result
                .as_ref()
                .ok()
                .and_then(|response| response.config_update)
                .map(|config| config.config_version),
        });
        Ok(result.map_err(|_| BridgeError::Session))
    }
}

impl<C: Carrier> TelemetryUplink for BridgedUplink<'_, '_, C> {
    type Error = BridgeError;
    const MAX_BATCH_FIXES: usize = tracker_core::cycle::MAX_BATCH_FIXES;

    async fn upload(&mut self, batch: &[TelemetryFix]) -> Result<UplinkResponse, BridgeError> {
        self.bridge(batch).await.unwrap_or_else(|error| {
            self.fatal.get_or_insert(error);
            Err(BridgeError::Harness)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_parse_into_the_scripted_fix() {
        let report = GnssReport {
            north_m: 400,
            utc: 1_797_258_600,
        };
        let fix = report.fix(55).unwrap();
        assert_eq!(fix.recorded_at().as_secs(), 1_797_258_600);
        assert_eq!(fix.coordinates().latitude().get(), HOME.0 + 3600);
        assert_eq!(fix.coordinates().longitude().get(), HOME.1);
        assert_eq!(fix.accuracy_m(), Some(15.9), "HPA, not 5 m per HDOP");
        assert_eq!(fix.battery().map(BatteryPercent::get), Some(55));
    }

    #[test]
    fn capacity_is_measured() {
        let small = probe_capacity(2).unwrap();
        assert!(small > 100, "{small}");
        assert!(probe_capacity(3).unwrap() > small);
        assert!(probe_capacity(1).is_err());
    }
}
