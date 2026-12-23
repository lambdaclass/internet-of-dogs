//! Milestone 3 end-to-end flow: the collar firmware against a real HTTP
//! backend (`backend/docker-compose.yml`, or [`crate::mock_backend`]).
//!
//! Every wake runs the real firmware stack on the host:
//!
//! - `tracker_core::run_wake_cycle`, with
//! - `storage::TelemetryQueue` and `storage::ConfigStore` on
//!   [`SimNorFlash`] images that are reopened **from raw bytes** at every
//!   boot, and `RtcState` decoded from its RTC-memory bytes, and
//! - `sim7080g::ModemSession` (GNSS fix + batch uplink) driving the
//!   `Modem` typestate over the simulated SIM7080G ([`SimModem`]).
//!
//! The simulated modem has no network, so each upload is **bridged**: the
//! batch body (`encode_telemetry_batch_json` over the fixes with the
//! simulated modem's signal strength stamped on as the uplink does,
//! [`SIM_SESSION_RSSI_DBM`]: the same bytes the modem will send) is POSTed
//! to the backend over a real TCP connection with the
//! device's bearer token, the backend's real status and body are loaded
//! into the simulated modem, and then the adapter runs the full AT sequence
//! (`AT+SHBOD`, `AT+SHREQ`, chunked `AT+SHREAD=<offset>,<len>`) and parses
//! the piggybacked `"config"` with the streaming `ConfigExtractor`. The
//! bridge checks that the modem sent exactly the bytes the backend got.
//!
//! The flow ([`run`]) signs in as a throwaway owner through the
//! development sign-in, `POST /api/v1/auth/dev-session` (every device
//! route needs an owner session; the API must run with
//! `DEV_AUTH_ENABLED=true`), provisions a device and a 150 m "Home
//! Yard" safe zone as that owner, then walks the collar through healthy uploads, a coverage outage
//! with flash buffering, a power cut mid-write, a lost acknowledgement
//! (`504`) answered by a real `409` on retry, a remote switch to Live mode,
//! a geofence exit, low and critical battery, a token rotation (`403`, long
//! backoff, re-provisioning, drain), and finally reconciles the backend's
//! history and alerts with what the collar durably queued.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Write;
use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

use embassy_futures::block_on;
use serde_json::json;
use sim7080g::cellular::csq_to_dbm;
use sim7080g::sim::{NO_FIX_CGNSINF, SimConfig, SimControl, SimModem, SimUart};
use sim7080g::{
    CellularConfig, HttpEndpoint, MAX_HTTP_BODY_BYTES, Modem, ModemSession, ModemSlot,
    SAFE_BATCH_BODY_BYTES, SessionSettings, TlsConfig, encode_telemetry_batch_json,
    format_rfc3339_utc, with_session_rssi,
};
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash, Tear};
use storage::{ConfigStore, StorageError, TelemetryQueue};
use tracker_core::cycle::{FlushStatus, GnssOutcome, QueueWrite};
use tracker_core::ports::{BatteryReader, TelemetryUplink, UplinkResponse, WakeClock};
use tracker_core::{
    BatteryPercent, BatterySnapshot, BatteryTier, DeviceConfig, MicroDegrees, RtcState,
    TelemetryFix, TrackingMode, UnixTime, UploadOutcome, WakePorts, WakeSummary, parse_uuid,
    run_wake_cycle,
};

use crate::backend_api::{AlertRecord, ApiError, BackendApi, DeviceToken, HistoryPoint};

/// Telemetry partition model: eight 4 KiB sectors.
const QUEUE_FLASH_BYTES: usize = 8 * SECTOR_SIZE;
/// Config partition model: two 4 KiB sectors.
const CONFIG_FLASH_BYTES: usize = 2 * SECTOR_SIZE;
const QUEUE_REGION: Range<u32> = 0..QUEUE_FLASH_BYTES as u32;
const CONFIG_REGION: Range<u32> = 0..CONFIG_FLASH_BYTES as u32;
type QueueFlash = SimNorFlash<QUEUE_FLASH_BYTES>;
type ConfigFlash = SimNorFlash<CONFIG_FLASH_BYTES>;

/// Centre of the Home Yard safe zone (microdegrees).
pub const HOME: (i32, i32) = (-34_603_700, -58_381_600);
/// Radius of the Home Yard safe zone, metres.
pub const SAFE_ZONE_RADIUS_M: f64 = 150.0;
/// One metre of latitude, to within 0.1 %.
pub(crate) const MICRODEG_PER_METRE: i32 = 9;
/// APN of the simulated attach.
pub(crate) const APN: &str = "iot.e2e";
/// The scenario starts this long before the wall clock, so every
/// `recorded_at` is in the past (the backend rejects points more than
/// 5 minutes in the future).
const START_BEFORE_NOW_S: u64 = 8 * 3600;
/// Reset-to-boot time after the brown-out.
pub(crate) const REBOOT_S: u64 = 2;
/// Wakes allowed for the auth backoff to expire after the token rotation.
const MAX_BACKOFF_WAKES: usize = 16;
/// Body of the simulated gateway timeout.
const GATEWAY_TIMEOUT_BODY: &[u8] = br#"{"error":"upstream request timeout"}"#;

/// The flow failed: an expectation was not met, or a call failed.
#[derive(Debug)]
pub struct E2eError(String);

impl fmt::Display for E2eError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for E2eError {}

impl From<ApiError> for E2eError {
    fn from(error: ApiError) -> Self {
        Self(format!("backend API: {error}"))
    }
}

impl From<StorageError> for E2eError {
    fn from(error: StorageError) -> Self {
        Self(format!("storage: {error}"))
    }
}

impl From<std::io::Error> for E2eError {
    fn from(error: std::io::Error) -> Self {
        Self(format!("output: {error}"))
    }
}

fn fail<T>(message: impl Into<String>) -> Result<T, E2eError> {
    Err(E2eError(message.into()))
}

fn ensure(condition: bool, message: impl FnOnce() -> String) -> Result<(), E2eError> {
    if condition { Ok(()) } else { fail(message()) }
}

/// What the network does during one wake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Network {
    /// LTE-M attaches; requests reach the backend.
    Up,
    /// No coverage: registration never completes, nothing is sent.
    NoCoverage,
    /// The backend commits the batch, but the answer is lost on the way
    /// back: the collar sees `504`.
    ResponseLost,
}

/// One scripted wake.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    /// What happens, in words.
    pub event: &'static str,
    /// Battery level the PMU reports.
    pub battery_pct: u8,
    /// External power present.
    pub charging: bool,
    /// Metres north of [`HOME`] the GNSS reports; `None`: no fix.
    pub north_m: Option<i32>,
    /// Network behaviour.
    pub network: Network,
    /// Power fails during the first flash write or erase of the wake.
    pub power_cut: bool,
}

impl Step {
    const fn new(event: &'static str, battery_pct: u8, north_m: Option<i32>) -> Self {
        Self {
            event,
            battery_pct,
            charging: false,
            north_m,
            network: Network::Up,
            power_cut: false,
        }
    }
}

/// One upload request as seen from both ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exchange {
    /// Fixes the request carried.
    pub fixes: usize,
    /// Status the backend returned (`None`: not contacted).
    pub backend_status: Option<u16>,
    /// What the collar concluded (`None`: transport error).
    pub outcome: Option<UploadOutcome>,
    /// `config_version` of the piggybacked configuration, if parsed.
    pub config_version: Option<u32>,
    /// The adapter's transport error, if any.
    pub error: Option<String>,
}

/// What one wake did.
#[derive(Clone, Debug)]
pub struct WakeLog {
    /// 1-based wake number.
    pub wake: usize,
    /// The script.
    pub step: Step,
    /// The controller's account.
    pub summary: WakeSummary,
    /// Upload requests.
    pub exchanges: Vec<Exchange>,
    /// The wake reached deep sleep (no brown-out).
    pub committed: bool,
    /// Fixes queued when the next boot reopens the queue from raw flash.
    pub queued_after: usize,
    /// Configuration in the config partition after the wake.
    pub stored_config: DeviceConfig,
    /// `recorded_at` of the fix this wake acquired, Unix seconds.
    pub fix_utc: Option<u32>,
}

/// Result of [`run`].
#[derive(Clone, Debug)]
pub struct E2eReport {
    /// Backend base URL.
    pub base_url: String,
    /// The provisioned device.
    pub device_id: String,
    /// Every wake.
    pub wakes: Vec<WakeLog>,
    /// Fixes the collar durably queued (what the backend must hold).
    pub expected_points: usize,
    /// Points in the backend history.
    pub history_points: usize,
    /// Alerts in the backend, by type.
    pub alerts: BTreeMap<String, usize>,
    /// Upload requests answered `201`, `409` and `403`.
    pub statuses: BTreeMap<u16, usize>,
}

impl E2eReport {
    /// Upload requests the backend answered with `status`.
    #[must_use]
    pub fn status_count(&self, status: u16) -> usize {
        self.statuses.get(&status).copied().unwrap_or(0)
    }
}

impl fmt::Display for E2eReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "[e2e] PASS against {}: {} wakes, device {}",
            self.base_url,
            self.wakes.len(),
            self.device_id
        )?;
        writeln!(
            f,
            "  history: {} points == {} durably queued fixes (0 missing, 0 duplicates)",
            self.history_points, self.expected_points
        )?;
        let alerts: Vec<String> = self
            .alerts
            .iter()
            .map(|(kind, count)| format!("{kind} x{count}"))
            .collect();
        writeln!(f, "  alerts: {}", alerts.join(", "))?;
        let statuses: Vec<String> = self
            .statuses
            .iter()
            .map(|(status, count)| format!("{status} x{count}"))
            .collect();
        writeln!(f, "  backend statuses: {}", statuses.join(", "))
    }
}

/// The scripted wakes and checks. See the module docs.
///
/// Progress is written to `out` as it happens.
///
/// # Errors
///
/// The first failed expectation or call.
pub fn run(base_url: &str, out: &mut dyn Write) -> Result<E2eReport, E2eError> {
    let api = BackendApi::new(base_url).map_err(|error| E2eError(error.to_string()))?;
    let base_url = api.base_url();
    writeln!(out, "[e2e] backend {base_url}")?;

    // --- Provisioning ----------------------------------------------------
    let health = api.health()?;
    writeln!(out, "[e2e] GET /health -> 200 {health}")?;
    // One throwaway owner per run, through the development sign-in. Only
    // the redacted form of its session token is ever printed.
    let api = api.create_ephemeral_owner("e2e")?;
    let session = api
        .session_token()
        .map_or_else(|| "<none>".to_owned(), ToString::to_string);
    writeln!(
        out,
        "[e2e] POST /api/v1/auth/dev-session -> 200 owner session {session}"
    )?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let created = api.create_device("Rex (host-sim e2e)", &format!("host-sim-e2e-{stamp}"))?;
    ensure(created.token.is_well_formed(), || {
        format!("device token is not ptk_ + 64 hex ({})", created.token)
    })?;
    ensure(
        created
            .config
            .get("config_version")
            .and_then(serde_json::Value::as_u64)
            == Some(1),
        || format!("new device config is not version 1: {}", created.config),
    )?;
    let device_uuid = parse_uuid(&created.id)
        .ok_or_else(|| E2eError(format!("device id {:?} is not a UUID", created.id)))?;
    writeln!(
        out,
        "[e2e] POST /api/v1/devices -> 201 device {} token {}",
        created.id, created.token
    )?;
    let home = (micro(HOME.0), micro(HOME.1));
    api.create_safe_zone(&created.id, "Home Yard", home, SAFE_ZONE_RADIUS_M)?;
    writeln!(
        out,
        "[e2e] POST /api/v1/devices/:id/safe-zones -> 201 Home Yard ({SAFE_ZONE_RADIUS_M} m at {:.6},{:.6})",
        home.0, home.1
    )?;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let mut device = Device::provision(
        device_uuid,
        created.token,
        now.saturating_sub(START_BEFORE_NOW_S),
    )?;
    let mut flow = Flow {
        api: &api,
        device_id: created.id.clone(),
        out,
    };

    // --- 1-2: healthy uploads, config v1 downlink --------------------------
    let wake = flow.wake(&mut device, Step::new("at home, first upload", 82, Some(0)))?;
    flow.expect_statuses(&wake, &[201])?;
    ensure(
        wake.summary.config_update.map(|c| c.config_version) == Some(1),
        || "the first upload did not adopt config v1".to_owned(),
    )?;
    ensure(wake.stored_config.config_version == 1, || {
        "config v1 was not persisted in the ConfigStore".to_owned()
    })?;
    let wake = flow.wake(&mut device, Step::new("at home", 81, Some(20)))?;
    flow.expect_statuses(&wake, &[201])?;

    // --- 3-4: coverage outage, flash buffering -------------------------------
    for (battery, north) in [(80, 40), (79, 60)] {
        let wake = flow.wake(
            &mut device,
            Step {
                network: Network::NoCoverage,
                ..Step::new(
                    "no LTE coverage: fix buffered in flash",
                    battery,
                    Some(north),
                )
            },
        )?;
        ensure(
            wake.exchanges.iter().all(|e| e.backend_status.is_none()),
            || "the backend was contacted without coverage".to_owned(),
        )?;
        ensure(
            matches!(
                wake.summary.flush.status,
                FlushStatus::TransportError | FlushStatus::BackoffActive { .. }
            ),
            || format!("outage flush status {:?}", wake.summary.flush.status),
        )?;
    }
    ensure(device.queued()? == 2, || {
        "two fixes should be buffered".to_owned()
    })?;

    // --- 5: power cut mid-write; reopen everything from raw bytes ----------
    let rtc_before = device.rtc_memory;
    let config_before = device.load_config()?;
    let wake = flow.wake(
        &mut device,
        Step {
            power_cut: true,
            ..Step::new("power cut while the fix is written to flash", 78, Some(80))
        },
    )?;
    ensure(!wake.committed, || {
        "the power cut did not hit the wake".to_owned()
    })?;
    ensure(wake.exchanges.is_empty(), || {
        "nothing may be sent after the cut".to_owned()
    })?;
    ensure(device.rtc_memory == rtc_before, || {
        "RTC memory must hold the image of the last completed sleep".to_owned()
    })?;
    ensure(device.queued()? == 2, || {
        "the reopened queue must hold the two buffered fixes intact".to_owned()
    })?;
    ensure(device.load_config()? == config_before, || {
        "the reopened ConfigStore lost the configuration".to_owned()
    })?;
    writeln!(
        flow.out,
        "      reboot: TelemetryQueue, ConfigStore and RtcState reopened from raw bytes: \
         2 fixes, config v{}, RTC image of the last sleep",
        config_before.config_version
    )?;

    // --- 6-7: lost acknowledgement, then a real 409 ------------------------
    let wake = flow.wake(
        &mut device,
        Step {
            network: Network::ResponseLost,
            ..Step::new(
                "coverage back; backend commits, the 201 is lost (504)",
                77,
                Some(100),
            )
        },
    )?;
    ensure(
        wake.exchanges.len() == 1
            && wake
                .exchanges
                .first()
                .map(|e| (e.backend_status, e.fixes, e.outcome))
                == Some((Some(201), 3, Some(UploadOutcome::TransientFailure))),
        || format!("lost-response exchange: {:?}", wake.exchanges),
    )?;
    ensure(wake.queued_after == 3, || {
        "the unacknowledged batch must stay queued".to_owned()
    })?;
    // Three consecutive failures (two outages, one lost answer): the
    // exponential backoff may hold the retry for a wake or two.
    let mut retry = None;
    for _ in 0..MAX_BACKOFF_WAKES {
        let wake = flow.wake(
            &mut device,
            Step::new("indoors (no fix); retry of the stored batch", 76, None),
        )?;
        if wake.exchanges.is_empty() {
            ensure(
                matches!(wake.summary.flush.status, FlushStatus::BackoffActive { .. }),
                || {
                    format!(
                        "expected the backoff to hold the retry: {:?}",
                        wake.summary.flush
                    )
                },
            )?;
            continue;
        }
        retry = Some(wake);
        break;
    }
    let wake = retry.ok_or_else(|| E2eError("the stored batch was never retried".to_owned()))?;
    flow.expect_statuses(&wake, &[409])?;
    ensure(
        wake.exchanges.first().and_then(|e| e.config_version) == Some(1),
        || "the 409 answer's \"config\" was not parsed".to_owned(),
    )?;
    ensure(
        wake.summary.flush.duplicates == 3 && wake.queued_after == 0,
        || format!("409 must pop the 3 duplicates: {:?}", wake.summary.flush),
    )?;

    // --- 8-9: remote switch to Live (config v2) -----------------------------
    let config = api.patch_config(&flow.device_id, &json!({ "tracking_mode": "live" }))?;
    ensure(
        config
            .get("config_version")
            .and_then(serde_json::Value::as_u64)
            == Some(2),
        || format!("PATCH did not produce config v2: {config}"),
    )?;
    writeln!(
        flow.out,
        "[e2e] PATCH /api/v1/devices/:id/config {{\"tracking_mode\":\"live\"}} -> 200 v2"
    )?;
    let wake = flow.wake(
        &mut device,
        Step::new("owner switched to Live; next upload", 75, Some(110)),
    )?;
    flow.expect_statuses(&wake, &[201])?;
    ensure(
        wake.stored_config.config_version == 2
            && wake.stored_config.tracking_mode == TrackingMode::Live,
        || "config v2 (live) was not persisted".to_owned(),
    )?;
    let wake = flow.wake(
        &mut device,
        Step::new("running config v2 from flash", 74, Some(120)),
    )?;
    flow.expect_statuses(&wake, &[201])?;
    ensure(
        wake.summary.mode == TrackingMode::Live && wake.summary.next_sleep_s == 30,
        || {
            format!(
                "Live mode expected: {:?}, sleep {} s",
                wake.summary.mode, wake.summary.next_sleep_s
            )
        },
    )?;

    // --- 10-12: geofence exit, low and critical battery ---------------------
    let exit = flow.wake(
        &mut device,
        Step::new("pet leaves the yard (400 m)", 72, Some(400)),
    )?;
    flow.expect_statuses(&exit, &[201])?;
    let low = flow.wake(&mut device, Step::new("battery low", 19, Some(600)))?;
    flow.expect_statuses(&low, &[201])?;
    ensure(
        low.summary.tier == BatteryTier::Low && low.summary.mode == TrackingMode::Normal,
        || "Low battery must downgrade Live to Normal".to_owned(),
    )?;
    let critical = flow.wake(
        &mut device,
        Step::new("battery critical: last-gasp fix", 9, Some(650)),
    )?;
    flow.expect_statuses(&critical, &[201])?;
    ensure(
        critical.summary.tier == BatteryTier::Critical
            && matches!(critical.summary.gnss, GnssOutcome::Fixed { .. }),
        || "entering Critical must take one fix".to_owned(),
    )?;

    // --- 13: back to Normal (config v3) on the charger ----------------------
    api.patch_config(&flow.device_id, &json!({ "tracking_mode": "normal" }))?;
    writeln!(
        flow.out,
        "[e2e] PATCH /api/v1/devices/:id/config {{\"tracking_mode\":\"normal\"}} -> 200 v3"
    )?;
    let wake = flow.wake(
        &mut device,
        Step {
            charging: true,
            ..Step::new("charger connected; owner back to Normal", 12, Some(640))
        },
    )?;
    flow.expect_statuses(&wake, &[201])?;
    ensure(wake.stored_config.config_version == 3, || {
        "config v3 not persisted".to_owned()
    })?;

    // --- 14+: token rotation ------------------------------------------------
    let rotated = api.rotate_token(&flow.device_id)?;
    ensure(rotated.is_well_formed() && rotated != device.token, || {
        "rotate-token did not return a new ptk_ token".to_owned()
    })?;
    writeln!(
        flow.out,
        "[e2e] POST /api/v1/devices/:id/rotate-token -> 200 {rotated}"
    )?;
    let wake = flow.wake(
        &mut device,
        Step {
            charging: true,
            ..Step::new("collar still holds the old token", 14, Some(642))
        },
    )?;
    flow.expect_statuses(&wake, &[403])?;
    ensure(
        wake.summary.flush.status == FlushStatus::AuthRejected && wake.queued_after == 1,
        || {
            format!(
                "403 must keep the fix and back off: {:?}",
                wake.summary.flush
            )
        },
    )?;
    let rtc = RtcState::decode_or_default(&device.rtc_memory).0;
    let wake_end = rtc.monotonic_secs.saturating_sub(wake.summary.next_sleep_s);
    let backoff = rtc.backoff.remaining_s(wake_end);
    ensure(backoff >= 3060, || {
        format!("auth backoff {backoff} s, expected ~3600 s")
    })?;
    writeln!(
        flow.out,
        "      auth backoff {backoff} s; the collar is re-provisioned with the rotated token"
    )?;
    device.token = rotated;

    let mut drained = false;
    for attempt in 0..MAX_BACKOFF_WAKES {
        let battery = u8::try_from(16 + 2 * attempt).unwrap_or(100).min(100);
        let wake = flow.wake(
            &mut device,
            Step {
                charging: true,
                ..Step::new(
                    "charging; rotated token, retrying once the auth backoff expires",
                    battery,
                    Some(645),
                )
            },
        )?;
        if wake.exchanges.is_empty() {
            ensure(
                matches!(wake.summary.flush.status, FlushStatus::BackoffActive { .. }),
                || {
                    format!(
                        "expected the backoff to hold uploads: {:?}",
                        wake.summary.flush
                    )
                },
            )?;
            continue;
        }
        ensure(
            wake.exchanges.iter().all(|e| e.backend_status == Some(201)),
            || format!("rotated token must be accepted: {:?}", wake.exchanges),
        )?;
        ensure(wake.queued_after == 0, || "the queue must drain".to_owned())?;
        drained = true;
        break;
    }
    ensure(drained, || {
        "the queue never drained after the token rotation".to_owned()
    })?;

    // --- Reconciliation -------------------------------------------------------
    flow.reconcile(&device, &exit, &low, &critical)
}

fn micro(value: i32) -> f64 {
    f64::from(value) / 1e6
}

struct Flow<'a> {
    api: &'a BackendApi,
    device_id: String,
    out: &'a mut dyn Write,
}

impl Flow<'_> {
    fn wake(&mut self, device: &mut Device, step: Step) -> Result<WakeLog, E2eError> {
        let log = device.wake(step, self.api)?;
        write_wake(self.out, &log)?;
        Ok(log)
    }

    fn expect_statuses(&self, wake: &WakeLog, expected: &[u16]) -> Result<(), E2eError> {
        let statuses: Vec<u16> = wake
            .exchanges
            .iter()
            .filter_map(|e| e.backend_status)
            .collect();
        ensure(statuses == expected, || {
            format!(
                "wake {} ({}): backend statuses {statuses:?}, expected {expected:?}",
                wake.wake, wake.step.event
            )
        })
    }

    fn reconcile(
        &mut self,
        device: &Device,
        exit: &WakeLog,
        low: &WakeLog,
        critical: &WakeLog,
    ) -> Result<E2eReport, E2eError> {
        let history = self.api.history(&self.device_id)?;
        let expected = &device.expected;
        let mut seen = BTreeSet::new();
        let mut duplicates = 0;
        for point in &history {
            if !seen.insert(point.recorded_at) {
                duplicates += 1;
            }
        }
        let missing: Vec<u32> = expected
            .keys()
            .filter(|at| !seen.contains(at))
            .copied()
            .collect();
        let unexpected: Vec<u32> = seen
            .iter()
            .filter(|at| !expected.contains_key(at))
            .copied()
            .collect();
        writeln!(
            self.out,
            "[e2e] GET /api/v1/devices/:id/history -> {} points; durably queued {}; missing {}, \
             unexpected {}, duplicates {duplicates}",
            history.len(),
            expected.len(),
            missing.len(),
            unexpected.len()
        )?;
        ensure(
            missing.is_empty() && unexpected.is_empty() && duplicates == 0,
            || {
                format!(
                    "history mismatch: missing {missing:?}, unexpected {unexpected:?}, {duplicates} duplicates"
                )
            },
        )?;
        ensure(history.len() == expected.len(), || {
            "history count mismatch".to_owned()
        })?;
        for point in &history {
            check_point(point, expected.get(&point.recorded_at))?;
        }
        if let Some(lost) = device.lost_fix {
            ensure(!seen.contains(&lost), || {
                "the fix lost to the power cut must not exist anywhere".to_owned()
            })?;
        }

        let alerts = self.api.alerts(&self.device_id)?;
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for alert in &alerts {
            *counts.entry(alert.alert_type.clone()).or_default() += 1;
        }
        writeln!(
            self.out,
            "[e2e] GET /api/v1/devices/:id/alerts -> {} alerts",
            alerts.len()
        )?;
        for alert in &alerts {
            writeln!(
                self.out,
                "      {} @ {}: {}",
                alert.alert_type, alert.recorded_at, alert.message
            )?;
        }
        for (kind, wake) in [
            ("exited_safe_zone", exit),
            ("low_battery", low),
            ("critical_battery", critical),
        ] {
            check_alert(&alerts, kind, wake)?;
        }
        ensure(alerts.len() == 3, || {
            format!("exactly 3 alerts expected (no entered_safe_zone, no repeats): {counts:?}")
        })?;

        let mut statuses = BTreeMap::new();
        for wake in &device.logs {
            for status in wake.exchanges.iter().filter_map(|e| e.backend_status) {
                *statuses.entry(status).or_default() += 1;
            }
        }
        Ok(E2eReport {
            base_url: self.api.base_url(),
            device_id: self.device_id.clone(),
            wakes: device.logs.clone(),
            expected_points: expected.len(),
            history_points: history.len(),
            alerts: counts,
            statuses,
        })
    }
}

fn check_point(point: &HistoryPoint, expected: Option<&TelemetryFix>) -> Result<(), E2eError> {
    let Some(fix) = expected else {
        return fail(format!("unexpected point {point:?}"));
    };
    let coordinates = fix.coordinates();
    let lat = micro(coordinates.latitude().get());
    let lon = micro(coordinates.longitude().get());
    ensure(
        (point.latitude - lat).abs() < 1e-6
            && (point.longitude - lon).abs() < 1e-6
            && point.battery_pct == fix.battery().map(BatteryPercent::get),
        || format!("point {point:?} differs from the queued fix {fix:?}"),
    )
}

fn check_alert(alerts: &[AlertRecord], kind: &str, wake: &WakeLog) -> Result<(), E2eError> {
    let matching: Vec<&AlertRecord> = alerts.iter().filter(|a| a.alert_type == kind).collect();
    ensure(
        matching.len() == 1 && matching.first().map(|a| a.recorded_at) == wake.fix_utc,
        || {
            format!(
                "expected one {kind} alert at the fix of wake {} ({:?}): {matching:?}",
                wake.wake, wake.fix_utc
            )
        },
    )
}

/// Everything that survives between wakes, as raw bytes.
struct Device {
    uuid: [u8; 16],
    token: DeviceToken,
    rtc_memory: [u8; RtcState::ENCODED_LEN],
    queue_image: Box<[u8; QUEUE_FLASH_BYTES]>,
    config_image: Box<[u8; CONFIG_FLASH_BYTES]>,
    /// Wall clock at the start of the next wake.
    utc: u64,
    /// Durably queued fixes by `recorded_at`.
    expected: BTreeMap<u32, TelemetryFix>,
    /// The fix that was being written when power failed.
    lost_fix: Option<u32>,
    logs: Vec<WakeLog>,
}

impl Device {
    /// Factory state: erased telemetry partition, a config partition with
    /// the provisioned UUID (version 0: the backend's v1 is newer), RTC
    /// memory holding power-on noise.
    fn provision(uuid: [u8; 16], token: DeviceToken, utc: u64) -> Result<Self, E2eError> {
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
            config_image: Box::new(*store.into_flash().image()),
            utc,
            expected: BTreeMap::new(),
            lost_fix: None,
            logs: Vec::new(),
        })
    }

    fn config_flash(&self) -> ConfigFlash {
        let mut flash = ConfigFlash::new();
        *flash.image_mut() = *self.config_image;
        flash
    }

    fn queue_flash(&self) -> QueueFlash {
        let mut flash = QueueFlash::new();
        *flash.image_mut() = *self.queue_image;
        flash
    }

    fn load_config(&self) -> Result<DeviceConfig, E2eError> {
        let mut store = ConfigStore::new(self.config_flash(), CONFIG_REGION)?;
        Ok(block_on(store.load())?.unwrap_or(DeviceConfig::DEFAULT))
    }

    fn queued(&self) -> Result<usize, E2eError> {
        let mut queue = TelemetryQueue::new(self.queue_flash(), QUEUE_REGION)?;
        Ok(block_on(queue.len())?)
    }

    fn wake(&mut self, step: Step, api: &BackendApi) -> Result<WakeLog, E2eError> {
        // Boot: everything from raw bytes.
        let (mut rtc, _) = RtcState::decode_or_default(&self.rtc_memory);
        let mut config_store = ConfigStore::new(self.config_flash(), CONFIG_REGION)?;
        let config = block_on(config_store.load())?.unwrap_or(DeviceConfig::DEFAULT);
        let mut queue_flash = self.queue_flash();
        if step.power_cut {
            queue_flash.fail_after_ops(1, Tear::Midway);
        }
        let mut queue = TelemetryQueue::new(queue_flash, QUEUE_REGION)?;

        let sim = SimModem::new(SimConfig {
            registration_polls: match step.network {
                Network::NoCoverage => u32::MAX,
                Network::Up | Network::ResponseLost => 1,
            },
            ..SimConfig::DEFAULT
        });
        let fix_utc = u32::try_from(self.utc.saturating_add(2)).unwrap_or(u32::MAX);
        let report = match step.north_m {
            Some(north) => cgnsinf(north, fix_utc),
            None => NO_FIX_CGNSINF.to_owned(),
        };
        if !sim.set_gnss_report(&report) {
            return fail(format!(
                "+CGNSINF report rejected by the simulator: {report}"
            ));
        }
        let slot = RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())));
        let base_url = api.base_url();
        let endpoint = HttpEndpoint {
            base_url: &base_url,
            tls: TlsConfig::PlainHttp,
            bearer_token: Some(self.token.expose()),
        };
        let session = ModemSession::new(
            &slot,
            SessionSettings::new(config.device_id, endpoint, CellularConfig::new(APN)),
        );
        let mut gnss = session.position_source();
        let mut uplink = BridgedUplink {
            session: &session,
            sim: &sim,
            api,
            token: &self.token,
            device_id: config.device_id,
            network: step.network,
            exchanges: Vec::new(),
            fatal: None,
        };
        let mut battery = PlanBattery(BatterySnapshot {
            level: BatteryPercent::saturating(step.battery_pct),
            charging: step.charging,
        });
        let mut clock = SimClock {
            sim: &sim,
            last: Cell::new(0),
        };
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
            return fail(fatal);
        }
        if !shutdown.is_ok_and(|report| report.rails_off) || sim.snapshot().dc3 {
            return fail(format!(
                "modem not powered off at the end of wake: {shutdown:?}"
            ));
        }
        if config.device_id != self.uuid {
            return fail("the configuration lost the provisioned device id");
        }
        let exchanges = uplink.exchanges;
        let elapsed = u64::from(clock.elapsed_s());

        let flash = queue.into_flash();
        let committed = flash.is_powered();
        *self.queue_image = *flash.image();
        if committed {
            // The board persists a configuration update, then saves the RTC
            // state right before deep sleep.
            if let Some(update) = summary.config_update {
                block_on(config_store.save(&update))?;
            }
            *self.config_image = *config_store.into_flash().image();
            self.rtc_memory = rtc.encode();
            self.utc = self
                .utc
                .saturating_add(elapsed)
                .saturating_add(u64::from(summary.next_sleep_s));
            if let (QueueWrite::Stored(_), Some(fix)) = (summary.queue_write, summary.fix) {
                self.expected.insert(fix.recorded_at().as_secs(), fix);
            }
        } else {
            // Brown-out: the RTC image of the last sleep stays, the flash
            // is exactly what the cut left.
            self.lost_fix = summary.fix.map(|fix| fix.recorded_at().as_secs());
            self.utc = self.utc.saturating_add(elapsed).saturating_add(REBOOT_S);
        }

        let log = WakeLog {
            wake: self.logs.len() + 1,
            step,
            summary,
            exchanges,
            committed,
            queued_after: self.queued()?,
            stored_config: self.load_config()?,
            fix_utc: summary.fix.map(|fix| fix.recorded_at().as_secs()),
        };
        self.logs.push(log.clone());
        Ok(log)
    }
}

/// `+CGNSINF` body of a good 3D fix `north_m` metres north of [`HOME`] at
/// `utc` (4.5 km/h, HDOP 1.1, HPA 15.9 m), in the 18 fields of a real
/// SIM7080G.
pub(crate) fn cgnsinf(north_m: i32, utc: u32) -> String {
    let stamp = format_rfc3339_utc(UnixTime::from_secs(utc));
    let digits: String = String::from_utf8_lossy(&stamp)
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    let latitude = MicroDegrees::new(
        HOME.0
            .saturating_add(north_m.saturating_mul(MICRODEG_PER_METRE)),
    );
    let longitude = MicroDegrees::new(HOME.1);
    format!(
        "1,1,{digits}.000,{latitude},{longitude},25.500,4.500,90.0,0,,1.1,1.6,1.2,,12,,15.9,19.3"
    )
}

/// A battery reader that reports a fixed snapshot.
pub(crate) struct PlanBattery(pub(crate) BatterySnapshot);

impl BatteryReader for PlanBattery {
    type Error = std::convert::Infallible;

    async fn read_battery(&mut self) -> Result<Option<BatterySnapshot>, Self::Error> {
        Ok(Some(self.0))
    }
}

/// Wake clock on the simulated modem's virtual time (every AT command,
/// registration poll and GNSS poll advances it).
pub(crate) struct SimClock<'a> {
    sim: &'a SimModem,
    last: Cell<u32>,
}

impl<'a> SimClock<'a> {
    /// A clock reading `sim`'s virtual time from 0.
    pub(crate) const fn new(sim: &'a SimModem) -> Self {
        Self {
            sim,
            last: Cell::new(0),
        }
    }
}

impl WakeClock for SimClock<'_> {
    fn elapsed_s(&mut self) -> u32 {
        let now = u32::try_from(self.sim.snapshot().now_ms / 1000).unwrap_or(u32::MAX);
        let now = now.max(self.last.get());
        self.last.set(now);
        now
    }
}

/// Why the bridge failed a request.
#[derive(Debug)]
enum BridgeError {
    /// The adapter failed (no status); the error is in the [`Exchange`].
    Session,
    /// The harness failed (recorded as fatal; the flow aborts).
    Harness,
}

/// The collar's uplink with the simulated modem's HTTP exchange bridged to
/// the real backend (see the module docs).
struct BridgedUplink<'s, 'a> {
    session: &'s ModemSession<'a, SimUart<'a>, SimControl<'a>>,
    sim: &'a SimModem,
    api: &'a BackendApi,
    token: &'a DeviceToken,
    device_id: [u8; 16],
    network: Network,
    exchanges: Vec<Exchange>,
    fatal: Option<String>,
}

/// The signal strength the simulated modem reports (`+CSQ` code
/// `SimConfig::DEFAULT.csq`), which `ModemUplink` stamps on every fix
/// without one once it has attached.
pub const SIM_SESSION_RSSI_DBM: Option<i16> = csq_to_dbm(SimConfig::DEFAULT.csq);

/// `batch` as `ModemUplink` sends it over the simulated modem: the session's
/// signal strength on every fix without one ([`with_session_rssi`]).
pub fn stamp_like_the_uplink(batch: &[TelemetryFix]) -> Vec<TelemetryFix> {
    batch
        .iter()
        .map(|fix| with_session_rssi(*fix, SIM_SESSION_RSSI_DBM))
        .collect()
}

impl BridgedUplink<'_, '_> {
    fn harness_error(&mut self, message: String) -> BridgeError {
        self.fatal.get_or_insert(message);
        BridgeError::Harness
    }
}

impl TelemetryUplink for BridgedUplink<'_, '_> {
    type Error = BridgeError;
    const MAX_BATCH_FIXES: usize = tracker_core::cycle::MAX_BATCH_FIXES;

    async fn upload(&mut self, batch: &[TelemetryFix]) -> Result<UplinkResponse, BridgeError> {
        let mut buf = [0_u8; SAFE_BATCH_BODY_BYTES];
        let stamped = stamp_like_the_uplink(batch);
        let (len, packed) = encode_telemetry_batch_json(&self.device_id, &stamped, &mut buf)
            .map_err(|error| self.harness_error(format!("encoding the batch: {error}")))?;
        let body = buf.get(..len).unwrap_or_default();

        let backend_status = match self.network {
            Network::NoCoverage => None,
            Network::Up | Network::ResponseLost => {
                let response = match self.api.post_batch(self.token, body) {
                    Ok(response) => response,
                    Err(error) => {
                        return Err(
                            self.harness_error(format!("POST /api/v1/telemetry/batch: {error}"))
                        );
                    }
                };
                let (status, reply) = if self.network == Network::ResponseLost {
                    if response.status != 201 {
                        return Err(self.harness_error(format!(
                            "the backend should commit before the lost answer, got {}",
                            response.status
                        )));
                    }
                    (504, GATEWAY_TIMEOUT_BODY)
                } else {
                    (response.status, response.body.as_slice())
                };
                if !self.sim.set_http_response(status, reply) {
                    return Err(self.harness_error(format!(
                        "backend answer of {} B exceeds the simulated modem buffer",
                        reply.len()
                    )));
                }
                Some(response.status)
            }
        };

        let result = self.session.uplink().upload(batch).await;

        if backend_status.is_some() {
            let mut sent = [0_u8; MAX_HTTP_BODY_BYTES];
            let sent_len = self.sim.last_body(&mut sent);
            if sent.get(..sent_len) != Some(body) {
                return Err(self.harness_error(
                    "the modem sent a different body than the backend received".to_owned(),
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
        self.exchanges.push(Exchange {
            fixes: packed,
            backend_status,
            outcome: result.as_ref().ok().map(|response| response.outcome),
            config_version: result
                .as_ref()
                .ok()
                .and_then(|response| response.config_update)
                .map(|config| config.config_version),
            error: result.as_ref().err().map(ToString::to_string),
        });
        result.map_err(|_| BridgeError::Session)
    }
}

fn write_wake(out: &mut dyn Write, log: &WakeLog) -> std::io::Result<()> {
    let summary = &log.summary;
    let gnss = match summary.gnss {
        GnssOutcome::Fixed { .. } => "fix",
        GnssOutcome::Failed { .. } => "no fix",
        GnssOutcome::Skipped(_) => "skipped",
    };
    let uplink: Vec<String> = log
        .exchanges
        .iter()
        .map(|exchange| {
            let seen = match exchange.outcome {
                Some(UploadOutcome::Accepted) => "ack",
                Some(UploadOutcome::DuplicateAccepted) => "dup-ack",
                Some(UploadOutcome::MalformedRejected) => "rejected",
                Some(UploadOutcome::AuthOrDeviceRejected) => "auth",
                Some(UploadOutcome::TransientFailure) => "retry",
                None => "no-net",
            };
            let status = exchange
                .backend_status
                .map_or_else(|| "-".to_owned(), |status| status.to_string());
            let config = exchange
                .config_version
                .map_or_else(String::new, |version| format!(" cfg v{version}"));
            format!("{status}({}){seen}{config}", exchange.fixes)
        })
        .collect();
    let flush = match summary.flush.status {
        FlushStatus::BackoffActive { remaining_s } => format!("backoff {remaining_s} s"),
        status => format!("{status:?}"),
    };
    writeln!(
        out,
        "  wake {:>2} {:>3}%{} {:<8} {:<6} {:<7} uplink [{}] {} queued={} config v{} sleep {} s{}",
        log.wake,
        log.step.battery_pct,
        if log.step.charging { "+" } else { " " },
        format!("{:?}", summary.tier),
        format!("{:?}", summary.mode),
        gnss,
        uplink.join(" "),
        flush,
        log.queued_after,
        log.stored_config.config_version,
        summary.next_sleep_s,
        if log.committed { "" } else { " [BROWN-OUT]" },
    )?;
    writeln!(out, "      {}", log.step.event)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cgnsinf_reports_parse_into_the_scripted_fix() {
        let report = cgnsinf(400, 1_797_258_600);
        let sample = sim7080g::parse_cgnsinf(&format!("+CGNSINF: {report}")).unwrap();
        let fix = sim7080g::GnssCriteria::DEFAULT.evaluate(&sample).unwrap();
        assert_eq!(fix.recorded_at().as_secs(), 1_797_258_600);
        assert_eq!(fix.coordinates().latitude().get(), HOME.0 + 3600);
        assert_eq!(fix.coordinates().longitude().get(), HOME.1);
        assert_eq!(fix.accuracy_m(), Some(15.9), "HPA, not 5 m per HDOP");
    }
}
