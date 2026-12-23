//! Self-tests that run the drivers and the wake cycle over their
//! simulators (feature `self-test`).
//!
//! Drivers:
//!
//! - [`modem_round_trip`]: one complete duty cycle through the `Modem`
//!   typestate over the simulated SIM7080G (`sim7080g::sim::SimModem`):
//!   power on, GNSS fix, LTE-M attach, HTTPS POST, detach, power off.
//! - [`pmu_bring_up`]: `init_t_sim7080g_s3` on the simulated AXP2101
//!   register file (`axp2101::sim::SimPmu`), checking that DC1 is never
//!   touched and that a BLDO1 disable is refused before any I2C traffic.
//! - [`pmu_irq`]: the AXP2101 interrupt enable and the write-1-to-clear
//!   status registers on `SimPmu`: only pending bits are written back, the
//!   `IRQ` line is released, DC1 is never touched.
//! - [`session_round_trip`]: the `tracker-core` port adapters
//!   (`sim7080g::ModemSession`): GNSS fix, `POST /api/v1/telemetry/batch`,
//!   the >1 KiB answer read back with chunked `AT+SHREAD=<offset>,<len>`,
//!   the piggybacked config adopted, and a graceful power-off with both
//!   rails off.
//!
//! Provisioning:
//!
//! - [`provisioning_store`]: `ProvisioningData`, a chunked CA certificate,
//!   its sync record and a `DeviceConfig` side by side in one
//!   [`ConfigStore`], read back (the certificate through its SHA-256
//!   check); the token redacted by every `Display`/`Debug` on the way.
//! - [`console_flow`]: a whole provisioning session typed into the
//!   [`ProvisioningConsole`] (identity, token, backend, APN, a pasted PEM,
//!   `save`, `reboot`), plus tokens pasted into the wrong fields; the
//!   record must be stored and no reply may contain the token.
//! - [`ca_sync`]: [`sync_ca_cert_to_modem`] uploads the stored certificate
//!   once, then skips it with no AT traffic.
//!
//! OTA:
//!
//! - [`ota_lifecycle`]: the [`OtaWriter`] and the `otadata` store through a
//!   whole update cycle on RAM flash: the running slot refused before any
//!   flash access, a foreign image refused at its first byte, an image
//!   written and verified, activated, booted by the simulated bootloader
//!   (`PendingVerify`), rejected (rolled back), activated again and
//!   confirmed `Valid`.
//! - [`session_http_get`]: [`apply_ota_from_modem`]: a multi-block binary
//!   image downloaded with `ModemSession::http_get_stream` (`GET`, chunked
//!   `AT+SHREAD`), streamed into the inactive slot, verified on the stream
//!   and on a read-back, activated, and booted pending verification; the
//!   modem left `Idle`.
//!
//! The wake cycle, with the caller's battery reader:
//!
//! - [`dry_run_wake`]: one full [`run_wake_cycle`] over a [`TelemetryQueue`]
//!   and a [`ConfigStore`] on RAM-backed NOR flash ([`SimNorFlash`]), with a
//!   canned GNSS fix and a loopback uplink.

use core::cell::RefCell;
use core::convert::Infallible;
use core::fmt::{self, Write as _, from_fn};
use core::ops::Range;

use arrayvec::ArrayString;
use axp2101::register::DC1_VOLTAGE_ADDR;
use axp2101::sim::SimPmu;
use axp2101::{Axp2101, ControllableRail, IrqMask, RailError};
use embedded_storage_async::nor_flash::NorFlash;
use log::{error, info};
use sim7080g::sim::{SimBody, SimConfig, SimModem, sim_image_byte};
use sim7080g::state::StateKind;
use sim7080g::{
    CellularConfig, GnssCriteria, HttpEndpoint, Modem, ModemSession, ModemSlot,
    SAFE_BATCH_BODY_BYTES, SHREAD_CHUNK_BYTES, SessionSettings, TELEMETRY_PATH, TlsConfig,
    encode_telemetry_json,
};
use storage::console::{ConsoleAction, ProvisioningConsole};
use storage::ota::{
    BootVerdict, OTADATA_LEN, OtaDataStore, OtaError, OtaImageState, OtaSlot, OtaWriter,
};
use storage::sha256::{DIGEST_LEN, Sha256};
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash};
use storage::{
    CaSyncState, CaSyncStatus, ConfigStore, MAX_STORED_CA_PEM_BYTES, ProvisioningData,
    StorageError, TelemetryQueue,
};
use tracker_core::cycle::FlushStatus;
use tracker_core::ports::{BatteryReader, PositionSource, TelemetryUplink, UplinkResponse};
use tracker_core::sim::{ScriptedGnss, ScriptedUplink, SimClock};
use tracker_core::{
    BatteryTier, DeviceConfig, RtcState, TrackingMode, UploadOutcome, WakePorts, WakeSummary,
    run_wake_cycle,
};

use super::Runner;
use super::pure::{CREATED_RESPONSE, SELF_TEST_DEVICE_ID, is_expected_config, sample_fix};
use crate::Progress;
use crate::ca_sync::{CaSync, sync_ca_cert_to_modem};
use crate::ota::{OtaInstalled, OtaInstaller, OtaTarget, apply_ota_from_modem};
use crate::provisioning::{ProvisioningSource, RuntimeCredentials};

/// Runs every test of this module except [`dry_run_wake`], which needs the
/// board's battery reader ([`run_dry_wake`]).
///
/// Three groups, each its own future: a single body awaiting every self-test
/// would need one very large stack frame.
pub async fn run<P: Progress>(runner: &mut Runner<'_, P>) {
    run_drivers(runner).await;
    run_provisioning(runner).await;
    run_ota(runner).await;
}

async fn run_drivers<P: Progress>(runner: &mut Runner<'_, P>) {
    runner.check_with(
        "SIM7080G typestate (simulated modem)",
        modem_round_trip().await.map(|run| {
            from_fn(move |f| {
                write!(
                    f,
                    "HTTP {}, {} B, {} AT commands, {} ms virtual",
                    run.http_status, run.body_len, run.at_commands, run.virtual_ms
                )
            })
        }),
    );
    runner.check_with(
        "AXP2101 bring-up (simulated PMU)",
        pmu_bring_up()
            .await
            .map(|writes| from_fn(move |f| write!(f, "{writes} writes, DC1 untouched"))),
    );
    runner.check_with(
        "AXP2101 IRQ (simulated PMU)",
        pmu_irq().await.map(|writes| {
            from_fn(move |f| {
                write!(
                    f,
                    "enable + write-1-to-clear, {writes} writes, DC1 untouched"
                )
            })
        }),
    );
    runner.check_with(
        "ModemSession batch (simulated modem)",
        session_round_trip().await.map(|run| {
            from_fn(move |f| {
                write!(
                    f,
                    "HTTP {}, {} B answer in {} AT+SHREAD, config v{} adopted, {} ms virtual",
                    run.http_status,
                    run.response_len,
                    run.reads,
                    run.config_version,
                    run.virtual_ms
                )
            })
        }),
    );
}

async fn run_provisioning<P: Progress>(runner: &mut Runner<'_, P>) {
    runner.check_with(
        "provisioning store (RAM flash)",
        provisioning_store().await.map(|run| {
            from_fn(move |f| {
                write!(
                    f,
                    "provisioning + {} B CA in {} chunk(s) + sync + config, token redacted",
                    run.ca_bytes, run.ca_chunks
                )
            })
        }),
    );
    runner.check_with(
        "provisioning console (RAM flash)",
        console_flow()
            .await
            .map(|len| from_fn(move |f| write!(f, "{len} B of replies, no token in them"))),
    );
    runner.check_with(
        "CA sync (simulated modem)",
        ca_sync()
            .await
            .map(|len| from_fn(move |f| write!(f, "{len} B uploaded once, then already synced"))),
    );
}

async fn run_ota<P: Progress>(runner: &mut Runner<'_, P>) {
    runner.check_with(
        "OTA lifecycle (RAM flash)",
        ota_lifecycle().await.map(|run| {
            from_fn(move |f| {
                write!(
                    f,
                    "write + verify, activate, rollback, re-activate, confirmed as seq {}, {} \
                     otadata writes/erases",
                    run.confirmed_seq, run.otadata_ops
                )
            })
        }),
    );
    let progress = runner.progress;
    runner.check_with(
        "HTTPS GET into OTA slot (simulated modem)",
        session_http_get(progress).await.map(|run| {
            from_fn(move |f| {
                write!(
                    f,
                    "{} B in {} AT+SHREAD, stream + read-back SHA-256, {} activated as seq {}, \
                     {} ms virtual",
                    run.installed.len,
                    run.reads,
                    run.installed.slot,
                    run.installed.seq,
                    run.virtual_ms
                )
            })
        }),
    );
}

/// Runs [`dry_run_wake`] with the caller's `battery` and logs what the
/// controller did. Returns the battery tier it settled on and whether the
/// dry run passed.
pub async fn run_dry_wake(
    battery: &mut impl BatteryReader,
    progress: &impl Progress,
) -> (BatteryTier, bool) {
    let run = match dry_run_wake(battery).await {
        Ok(run) => run,
        Err(error) => {
            error!("wake-cycle dry run: storage error: {error}");
            return (BatteryTier::Normal, false);
        }
    };
    let summary = &run.summary;
    info!(
        "wake-cycle dry run: tier={:?} mode={:?} gnss={:?} queue={:?} flush={:?} accepted={} \
         queued_after={} next_sleep={}s config v{} device {}",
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
    let mut runner = Runner::new(progress);
    runner.check("wake-cycle dry run", run.drained());
    (summary.tier, runner.all_passed())
}

// ---------------------------------------------------------------------------
// Wake-cycle dry run
// ---------------------------------------------------------------------------

/// RAM stand-in for the flash partitions: two 4 KiB sectors for the queue,
/// two for the configuration.
type RamFlash = SimNorFlash<{ 4 * SECTOR_SIZE }>;
const QUEUE_REGION: Range<u32> = 0..(2 * SECTOR_SIZE) as u32;
const CONFIG_REGION: Range<u32> = (2 * SECTOR_SIZE) as u32..(4 * SECTOR_SIZE) as u32;

/// Result of [`dry_run_wake`].
pub struct DryRun {
    /// The controller's account of the wake.
    pub summary: WakeSummary,
    /// Fixes left in the queue afterwards (0 expected: the loopback uplink
    /// accepts everything).
    pub queued_after: usize,
    /// The configuration loaded back from the RAM config store.
    pub config: DeviceConfig,
}

impl DryRun {
    /// The loopback uplink accepts everything, so whatever was queued
    /// (nothing on a critical battery) must have been drained.
    ///
    /// # Errors
    ///
    /// Fixes were left in the queue.
    pub fn drained(&self) -> Result<(), &'static str> {
        let flushed = matches!(
            self.summary.flush.status,
            FlushStatus::Drained | FlushStatus::QueueEmpty
        );
        if self.queued_after == 0 && flushed {
            Ok(())
        } else {
            Err("queue not drained")
        }
    }
}

/// Runs one wake cycle against RAM-backed storage and stub radios.
///
/// # Errors
///
/// A storage error from the RAM flash (a bug: it cannot fail physically).
pub async fn dry_run_wake<B: BatteryReader>(battery: &mut B) -> Result<DryRun, StorageError> {
    let mut config_store = ConfigStore::new(RamFlash::new(), CONFIG_REGION)?;
    config_store.save(&DeviceConfig::DEFAULT).await?;
    let config = config_store.load().await?.unwrap_or(DeviceConfig::DEFAULT);

    let mut queue = TelemetryQueue::new(config_store.into_flash(), QUEUE_REGION)?;
    let mut rtc = RtcState::DEFAULT;
    let summary = run_wake_cycle(
        &mut rtc,
        &config,
        WakePorts {
            gnss: &mut ScriptedGnss::new(|_timeout_s| sample_fix()),
            // Acknowledges every batch without transmitting.
            uplink: &mut ScriptedUplink::new(|_batch| {
                Ok::<_, Infallible>(UplinkResponse::new(UploadOutcome::Accepted))
            }),
            queue: &mut queue,
            battery,
            clock: &mut &SimClock::new(),
        },
    )
    .await;
    let queued_after = queue.len().await?;
    Ok(DryRun {
        summary,
        queued_after,
        config,
    })
}

// ---------------------------------------------------------------------------
// Drivers
// ---------------------------------------------------------------------------

/// Endpoint used against the simulated modem (nothing leaves the board).
const SELF_TEST_ENDPOINT: HttpEndpoint<'static> = HttpEndpoint {
    base_url: "https://api.internet-of-dogs.test",
    tls: TlsConfig::Tls12 {
        ca_cert_name: "ca.pem",
    },
    bearer_token: Some("self-test"),
};

/// Outcome of [`modem_round_trip`].
pub struct ModemRun {
    /// HTTP status returned by the simulated backend.
    pub http_status: u16,
    /// Bytes POSTed.
    pub body_len: usize,
    /// AT command lines the simulator received.
    pub at_commands: u32,
    /// Virtual time the cycle took, milliseconds.
    pub virtual_ms: u64,
}

/// Runs one duty cycle through the `Modem` typestate over the simulated
/// SIM7080G and checks the uploaded body and the final power state.
///
/// # Errors
///
/// The failing step.
pub async fn modem_round_trip() -> Result<ModemRun, &'static str> {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let off = Modem::new(sim.uart(), sim.control());

    let idle = off.power_on().await.map_err(|_| "power_on failed")?;
    let mut gnss = idle.start_gnss().await.map_err(|_| "start_gnss failed")?;
    let fix = gnss
        .acquire_fix(&GnssCriteria::DEFAULT, 30_000)
        .await
        .map_err(|_| "acquire_fix failed")?;
    let idle = gnss.stop_gnss().await.map_err(|_| "stop_gnss failed")?;
    let (mut cellular, _attach) = idle
        .attach_cellular(&CellularConfig::new("iot.example"))
        .await
        .map_err(|_| "attach_cellular failed")?;

    let mut body = [0_u8; SAFE_BATCH_BODY_BYTES];
    let len = encode_telemetry_json(&SELF_TEST_DEVICE_ID, &fix, &mut body)
        .map_err(|_| "JSON encode failed")?;
    let body = body.get(..len).ok_or("JSON length out of range")?;
    let response = cellular
        .http_post_json(&SELF_TEST_ENDPOINT, TELEMETRY_PATH, body, &mut [])
        .await
        .map_err(|_| "http_post_json failed")?;
    let mut sent = [0_u8; SAFE_BATCH_BODY_BYTES];
    let sent_len = sim.last_body(&mut sent);
    if sent.get(..sent_len) != Some(body) {
        return Err("uploaded body differs from the encoded one");
    }

    let idle = cellular
        .detach_cellular()
        .await
        .map_err(|_| "detach_cellular failed")?;
    let (_off, shutdown) = idle.power_off().await;
    let snapshot = sim.snapshot();
    if !(shutdown.graceful && shutdown.rails_off) || snapshot.dc3 || snapshot.antenna {
        return Err("modem not powered down cleanly");
    }
    Ok(ModemRun {
        http_status: response.status,
        body_len: len,
        at_commands: sim.stats().commands,
        virtual_ms: snapshot.now_ms,
    })
}

/// Runs the board bring-up on the simulated AXP2101. Returns the number of
/// register writes it made.
///
/// # Errors
///
/// The violated invariant.
pub async fn pmu_bring_up() -> Result<usize, &'static str> {
    let mut pmu = Axp2101::new(SimPmu::new());
    pmu.init_t_sim7080g_s3()
        .await
        .map_err(|_| "init_t_sim7080g_s3 failed")?;
    let mut bus = pmu.release();
    let writes = bus.write_count();
    if bus.writes().iter().any(|w| w.addr == DC1_VOLTAGE_ADDR) || bus.dc1_violated() {
        return Err("DC1 touched");
    }

    bus.clear_log();
    let mut pmu = Axp2101::new(bus);
    let refused = matches!(
        pmu.set_rail_enabled(ControllableRail::Bldo1, false).await,
        Err(axp2101::Error::Rail(RailError::Protected(
            ControllableRail::Bldo1
        )))
    );
    let bldo1_on = pmu
        .rail_enabled(ControllableRail::Bldo1)
        .await
        .map_err(|_| "rail read failed")?;
    let dc3_on = pmu
        .rail_enabled(ControllableRail::Dc3)
        .await
        .map_err(|_| "rail read failed")?;
    let bus = pmu.release();
    // Two reads (BLDO1, DC3) and nothing for the refused disable.
    if !refused || bus.transactions() != 2 || bus.write_count() != 0 {
        return Err("BLDO1 disable not refused before I2C");
    }
    if !bldo1_on || dc3_on {
        return Err("unexpected rail state after bring-up");
    }
    Ok(writes)
}

/// The sleep-time PMU interrupt setup on the simulated AXP2101. Returns the
/// register writes it made.
///
/// # Errors
///
/// The violated expectation.
pub async fn pmu_irq() -> Result<usize, &'static str> {
    let mut pmu = Axp2101::new(SimPmu::new());
    pmu.set_irq_enable(IrqMask::SLEEP_WAKE_DEFAULTS)
        .await
        .map_err(|_| "IRQ enable failed")?;
    if pmu.irq_enabled().await != Ok(IrqMask::SLEEP_WAKE_DEFAULTS) {
        return Err("IRQ enable read-back mismatch");
    }
    let mut bus = pmu.release();
    // A charger plug-in (enabled) and a fuel-gauge warning (not enabled).
    let pending = IrqMask::VBUS_INSERT.union(IrqMask::WARNING_LEVEL1);
    bus.raise_irq(pending);
    if !bus.irq_line_asserted() {
        return Err("enabled event does not assert the IRQ line");
    }
    bus.clear_log();

    let mut pmu = Axp2101::new(bus);
    if pmu.clear_irq_status().await != Ok(pending) {
        return Err("clear did not return the pending events");
    }
    let bus = pmu.release();
    if bus.irq_status() != IrqMask::NONE || bus.irq_line_asserted() {
        return Err("events still pending after the clear");
    }
    // Two status registers had bits pending; each got exactly those bits.
    let [first, second, _] = pending.to_registers();
    let expected = [
        (axp2101::Register::IrqStatus1.addr(), first),
        (axp2101::Register::IrqStatus2.addr(), second),
    ];
    let writes = bus.writes();
    if writes.len() != expected.len()
        || writes
            .iter()
            .zip(expected)
            .any(|(write, (addr, bits))| write.addr != addr || write.after != bits)
    {
        return Err("write-1-to-clear wrote other bits or registers");
    }
    if bus.dc1_violated() {
        return Err("DC1 touched");
    }
    Ok(bus.write_count())
}

/// Outcome of [`session_round_trip`].
pub struct SessionRun {
    /// HTTP status of the batch upload.
    pub http_status: u16,
    /// `AT+SHREAD` commands that read the answer.
    pub reads: u16,
    /// Answer length.
    pub response_len: usize,
    /// `config_version` adopted from the answer.
    pub config_version: u32,
    /// Virtual time the session took, milliseconds.
    pub virtual_ms: u64,
}

/// One fix and one batch upload through the `tracker-core` port adapters
/// over the simulated SIM7080G, then a graceful power-off.
///
/// # Errors
///
/// The failing step.
pub async fn session_round_trip() -> Result<SessionRun, &'static str> {
    let sim = SimModem::new(SimConfig::DEFAULT);
    if !sim.set_http_response(201, CREATED_RESPONSE.as_bytes()) {
        return Err("answer exceeds the simulator buffer");
    }
    let slot = RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())));
    let session = ModemSession::new(
        &slot,
        SessionSettings::new(
            SELF_TEST_DEVICE_ID,
            SELF_TEST_ENDPOINT,
            CellularConfig::new("iot.example"),
        ),
    );

    let fix = (&session)
        .acquire_fix(30)
        .await
        .map_err(|_| "GNSS fix failed")?;
    let response = (&session)
        .upload(&[fix])
        .await
        .map_err(|_| "batch upload failed")?;
    if response.outcome != UploadOutcome::Accepted || response.fixes_sent != Some(1) {
        return Err("upload not acknowledged");
    }
    let config = response
        .config_update
        .ok_or("piggybacked config not parsed")?;
    if !is_expected_config(&config) {
        return Err("wrong piggybacked config");
    }
    let stats = session.stats();
    let expected_reads = CREATED_RESPONSE.len().div_ceil(SHREAD_CHUNK_BYTES);
    if usize::from(stats.last_reads) != expected_reads {
        return Err("answer not read in AT+SHREAD chunks");
    }

    let shutdown = session.power_off().await.map_err(|_| "power_off failed")?;
    let snapshot = sim.snapshot();
    if !(shutdown.graceful && shutdown.rails_off) || snapshot.dc3 || snapshot.antenna {
        return Err("modem not powered down cleanly");
    }
    Ok(SessionRun {
        http_status: stats.last_status.unwrap_or(0),
        reads: stats.last_reads,
        response_len: CREATED_RESPONSE.len(),
        config_version: config.config_version,
        virtual_ms: snapshot.now_ms,
    })
}

// ---------------------------------------------------------------------------
// Provisioning
// ---------------------------------------------------------------------------

/// The whole [`RamFlash`] as one `config` partition (room for a chunked
/// certificate next to the small records).
const WHOLE_RAM_FLASH: Range<u32> = 0..(4 * SECTOR_SIZE) as u32;

/// A well-formed but meaningless bearer token (not a credential).
const SELF_TEST_TOKEN: &str =
    "ptk_5e1f7e575e1f7e575e1f7e575e1f7e575e1f7e575e1f7e575e1f7e575e1f7e57";

/// A PEM-shaped test certificate (markers and base64-looking lines; not a
/// real certificate, the simulated modem does not parse it).
const SELF_TEST_PEM: &[u8] = b"-----BEGIN CERTIFICATE-----
MIIBszCCAVmgAwIBAgIUSELFTESTSELFTESTSELFTESTSELFTESTwCgYIKoZIzj0E
AwIwHzEdMBsGA1UEAwwUcGV0LXRyYWNrZXIgc2VsZi10ZXN0MB4XDTI2MDEwMTAw
MDAwMFoXDTM2MDEwMTAwMDAwMFowHzEdMBsGA1UEAwwUcGV0LXRyYWNrZXIgc2Vs
Zi10ZXN0MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEc2VsZi10ZXN0c2VsZi10
ZXN0c2VsZi10ZXN0c2VsZi10ZXN0c2VsZi10ZXN0c2VsZi10ZXN0c2VsZi10ZXN0
c2VsZi10ZXN0c2VsZi10ZXN0o1MwUTAdBgNVHQ4EFgQUc2VsZi10ZXN0c2VsZi10
ZXN0MB8GA1UdIwQYMBaAFHNlbGYtdGVzdHNlbGYtdGVzdDAPBgNVHRMBAf8EBTAD
AQH/MAoGCCqGSM49BAMCA0gAMEUCIHNlbGYtdGVzdHNlbGYtdGVzdHNlbGYtdGVz
dAIhAHNlbGYtdGVzdHNlbGYtdGVzdHNlbGYtdGVzdHNlbGYt
-----END CERTIFICATE-----
";

/// `true` if `text` holds the token, or any 16-character piece of it (so a
/// truncated or partly redacted token counts too).
fn leaks_token(text: &str) -> bool {
    SELF_TEST_TOKEN
        .as_bytes()
        .windows(16)
        .filter_map(|piece| core::str::from_utf8(piece).ok())
        .any(|piece| text.contains(piece))
}

/// The console's replies. The console ignores write errors, so an overflow
/// has to be remembered here.
struct Replies {
    text: ArrayString<4096>,
    overflowed: bool,
}

impl fmt::Write for Replies {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let written = self.text.write_str(text);
        self.overflowed |= written.is_err();
        written
    }
}

/// Outcome of [`provisioning_store`].
pub struct ProvisioningRun {
    /// Length of the stored test certificate.
    pub ca_bytes: usize,
    /// Chunk records it took.
    pub ca_chunks: u8,
}

/// Stores provisioning, a CA certificate, its sync record and a
/// configuration in one [`ConfigStore`] on RAM flash, reads everything back
/// and checks that no rendering of the credentials shows the token.
///
/// # Errors
///
/// The violated expectation.
pub async fn provisioning_store() -> Result<ProvisioningRun, &'static str> {
    let data = ProvisioningData::new(
        SELF_TEST_DEVICE_ID,
        SELF_TEST_TOKEN,
        "https://api.internet-of-dogs.test",
        "iot.example",
        "ca.pem",
    )
    .map_err(|_| "valid provisioning refused")?;
    let config = DeviceConfig {
        device_id: SELF_TEST_DEVICE_ID,
        tracking_mode: TrackingMode::Eco,
        ..DeviceConfig::DEFAULT
    };
    let mut store = ConfigStore::new(RamFlash::new(), WHOLE_RAM_FLASH)
        .map_err(|_| "store construction failed")?;
    store
        .save_provisioning(&data)
        .await
        .map_err(|_| "provisioning save failed")?;
    let meta = store
        .save_ca_cert("ca.pem", SELF_TEST_PEM)
        .await
        .map_err(|_| "CA certificate save failed")?;
    store
        .save(&config)
        .await
        .map_err(|_| "config save failed")?;

    if store.load_provisioning().await != Ok(Some(data)) {
        return Err("provisioning read-back mismatch");
    }
    if store.load().await != Ok(Some(config)) {
        return Err("config read-back mismatch");
    }
    let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
    match store.load_ca_cert(&mut pem).await {
        Ok(Some((loaded, len))) if loaded == meta && pem.get(..len) == Some(SELF_TEST_PEM) => {}
        _ => return Err("CA certificate read-back mismatch"),
    }
    if store.ca_sync_status("ca.pem").await != Ok(CaSyncStatus::NeedsSync(meta)) {
        return Err("a fresh certificate is not pending a modem sync");
    }
    store
        .save_ca_sync(&CaSyncState::from_meta(&meta))
        .await
        .map_err(|_| "sync record save failed")?;
    if store.ca_sync_status("ca.pem").await != Ok(CaSyncStatus::Synced(meta)) {
        return Err("sync record not honoured");
    }

    let credentials = RuntimeCredentials::new(data, ProvisioningSource::Flash)
        .map_err(|_| "the modem driver refuses the provisioning")?;
    let mut text = ArrayString::<1024>::new();
    write!(
        text,
        "{data}|{data:?}|{credentials}|{:?}|{:?}",
        credentials.endpoint(),
        data.redacted_token()
    )
    .map_err(|_| "rendering overflowed")?;
    if leaks_token(&text) || !text.contains("<redacted, 68 chars>") {
        return Err("token not redacted");
    }
    Ok(ProvisioningRun {
        ca_bytes: meta.total_len(),
        ca_chunks: meta.chunk_count(),
    })
}

/// Types a complete provisioning session into the [`ProvisioningConsole`]
/// over RAM flash. Returns the length of the console's replies.
///
/// # Errors
///
/// The violated expectation.
pub async fn console_flow() -> Result<usize, &'static str> {
    let mut store = ConfigStore::new(RamFlash::new(), WHOLE_RAM_FLASH)
        .map_err(|_| "store construction failed")?;
    let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
    let mut console = ProvisioningConsole::new(&mut pem);
    let mut out = Replies {
        text: ArrayString::new(),
        overflowed: false,
    };
    let token = SELF_TEST_TOKEN.as_bytes();
    let session: [&[u8]; 22] = [
        b"help\r\n",
        b"set-device 3f2a6c1e-9b4d-4f8a-a152-0e7c45d3906b\r\n",
        b"set-token ",
        token,
        b"\r\n",
        b"set-url https://api.internet-of-dogs.test\r\n",
        b"set-apn iot.example\r\n",
        b"set-ca-name ca.pem\r\n",
        b"begin-ca\r\n",
        SELF_TEST_PEM,
        b"save\r\n",
        b"status\r\n",
        // A token pasted where it does not belong is refused, never echoed.
        b"set-apn ",
        token,
        b"\r\n",
        b"set-url https://",
        token,
        b"\r\n",
        token,
        b"\r\n",
        b"set-token ptk_not-a-token\r\n",
        b"wipe\r\n",
    ];
    for input in session {
        if console.feed(input, &mut store, &mut out).await != ConsoleAction::Continue {
            return Err("unexpected reboot request");
        }
    }
    if console.feed(b"reboot\n", &mut store, &mut out).await != ConsoleAction::Reboot {
        return Err("`reboot` not reported");
    }
    if !console.changed() {
        return Err("a successful save not reported as a change");
    }

    let stored = store
        .load_provisioning()
        .await
        .ok()
        .flatten()
        .ok_or("provisioning not stored")?;
    if stored.device_id() != SELF_TEST_DEVICE_ID
        || stored.device_token() != SELF_TEST_TOKEN
        || stored.apn() != "iot.example"
        || stored.ca_cert_name() != "ca.pem"
    {
        return Err("stored provisioning differs from what was typed");
    }
    let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
    match store.load_ca_cert(&mut pem).await {
        Ok(Some((meta, len)))
            if meta.name() == "ca.pem" && pem.get(..len) == Some(SELF_TEST_PEM) => {}
        _ => return Err("pasted certificate not stored intact"),
    }

    let text = out.text.as_str();
    if out.overflowed {
        return Err("reply buffer overflowed");
    }
    if leaks_token(text) {
        return Err("a reply contains the token");
    }
    if !text.contains("OK: provisioning saved") || !text.contains("OK: rebooting") {
        return Err("missing confirmation replies");
    }
    Ok(text.len())
}

/// [`sync_ca_cert_to_modem`] over the simulated SIM7080G: the stored
/// certificate is uploaded once and recorded, then skipped. Returns the
/// bytes the modem received.
///
/// # Errors
///
/// The violated expectation.
pub async fn ca_sync() -> Result<usize, &'static str> {
    let mut store = ConfigStore::new(RamFlash::new(), WHOLE_RAM_FLASH)
        .map_err(|_| "store construction failed")?;
    store
        .save_ca_cert("ca.pem", SELF_TEST_PEM)
        .await
        .map_err(|_| "CA certificate save failed")?;
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())));
    let session = ModemSession::new(
        &slot,
        SessionSettings::new(
            SELF_TEST_DEVICE_ID,
            SELF_TEST_ENDPOINT,
            CellularConfig::new("iot.example"),
        ),
    );

    match sync_ca_cert_to_modem(&session, &mut store, "ca.pem").await {
        CaSync::Synced(meta) if meta.total_len() == SELF_TEST_PEM.len() => {}
        _ => return Err("first sync did not upload and record the certificate"),
    }
    if sim.stats().cert_bytes != SELF_TEST_PEM.len() {
        return Err("the modem did not receive the whole certificate");
    }
    let commands = sim.stats().commands;
    if !matches!(
        sync_ca_cert_to_modem(&session, &mut store, "ca.pem").await,
        CaSync::AlreadySynced(_)
    ) {
        return Err("an unchanged certificate was not recognised as synced");
    }
    if sim.stats().commands != commands {
        return Err("AT traffic for an already-synced certificate");
    }
    let stored = store
        .load_ca_cert_meta()
        .await
        .ok()
        .flatten()
        .ok_or("certificate vanished")?;
    if sync_ca_cert_to_modem(&session, &mut store, "other.pem").await != CaSync::OtherName(stored) {
        return Err("a name mismatch was not reported");
    }

    let shutdown = session.power_off().await.map_err(|_| "power_off failed")?;
    if !shutdown.rails_off || sim.snapshot().dc3 {
        return Err("modem not powered down");
    }
    Ok(sim.stats().cert_bytes)
}

// ---------------------------------------------------------------------------
// OTA
// ---------------------------------------------------------------------------

/// RAM stand-in for the two app slots: two 4 KiB sectors each.
type RamApps = SimNorFlash<{ 4 * SECTOR_SIZE }>;
/// RAM stand-in for `otadata`.
type RamOtadata = SimNorFlash<{ 2 * SECTOR_SIZE }>;
/// Each simulated slot.
const RAM_SLOT_LEN: u32 = (2 * SECTOR_SIZE) as u32;
/// The self-test image: 12 `AT+SHREAD` blocks, the last one partial.
const SELF_TEST_IMAGE_LEN: u32 = 5_800;
/// Generator seed of the self-test image.
const SELF_TEST_IMAGE_SEED: u32 = 0x0060_7A00;

fn ram_slot(slot: OtaSlot) -> Range<u32> {
    let start = u32::from(slot.index()) * RAM_SLOT_LEN;
    start..start + RAM_SLOT_LEN
}

/// SHA-256 of the generated image `sim_image_byte(seed, ..len)`.
fn generated_image_sha(len: u32, seed: u32) -> [u8; DIGEST_LEN] {
    let mut hasher = Sha256::new();
    let mut block = [0_u8; 64];
    let mut done = 0_usize;
    let len = usize::try_from(len).unwrap_or(0);
    while done < len {
        let take = (len - done).min(block.len());
        for (index, byte) in block.iter_mut().take(take).enumerate() {
            *byte = sim_image_byte(seed, done + index);
        }
        hasher.update(block.get(..take).unwrap_or(&[]));
        done += take;
    }
    hasher.finalize()
}

/// Streams the generated image into `writer` in 256-byte pieces.
async fn write_generated_image<F: NorFlash>(
    writer: &mut OtaWriter<F>,
    len: u32,
    seed: u32,
) -> Result<(), OtaError> {
    let mut piece = [0_u8; 256];
    let mut done = 0_usize;
    let len = usize::try_from(len).unwrap_or(0);
    while done < len {
        let take = (len - done).min(piece.len());
        for (index, byte) in piece.iter_mut().take(take).enumerate() {
            *byte = sim_image_byte(seed, done + index);
        }
        writer.write_chunk(piece.get(..take).unwrap_or(&[])).await?;
        done += take;
    }
    Ok(())
}

/// Outcome of [`ota_lifecycle`].
pub struct OtaLifecycleRun {
    /// `ota_seq` of the confirmed update.
    pub confirmed_seq: u32,
    /// Flash writes and erases on `otadata` over the whole cycle.
    pub otadata_ops: u32,
}

/// The whole update cycle on RAM flash (see the module docs).
///
/// # Errors
///
/// The violated expectation.
pub async fn ota_lifecycle() -> Result<OtaLifecycleRun, &'static str> {
    let mut apps = RamApps::new();
    let mut otadata = RamOtadata::new();
    let sha = generated_image_sha(SELF_TEST_IMAGE_LEN, SELF_TEST_IMAGE_SEED);

    // The running slot is refused before any flash access.
    if !matches!(
        OtaWriter::new(
            &mut apps,
            ram_slot(OtaSlot::App0),
            OtaSlot::App0,
            OtaSlot::App0
        ),
        Err(OtaError::TargetIsRunning(OtaSlot::App0))
    ) || apps.mutating_ops() != 0
        || apps.stats().reads != 0
    {
        return Err("the running slot was not refused up front");
    }
    // A foreign image is refused at its first byte.
    let mut writer = OtaWriter::new(
        &mut apps,
        ram_slot(OtaSlot::App1),
        OtaSlot::App0,
        OtaSlot::App1,
    )
    .map_err(|_| "writer construction failed")?;
    if writer.write_chunk(b"\x7fELF").await != Err(OtaError::BadImageMagic(0x7F)) {
        return Err("a foreign image was accepted");
    }

    let mut store = OtaDataStore::new(&mut otadata, 0..OTADATA_LEN)
        .map_err(|_| "otadata construction failed")?;
    // A fresh flash: the bootloader boots app0 and records seq 1.
    let boot = store
        .simulate_bootloader_boot()
        .await
        .map_err(|_| "first boot failed")?;
    if boot.slot != OtaSlot::App0 {
        return Err("a fresh flash did not boot app0");
    }

    for attempt in 0..2 {
        let mut writer = OtaWriter::new(
            &mut apps,
            ram_slot(OtaSlot::App1),
            OtaSlot::App0,
            OtaSlot::App1,
        )
        .map_err(|_| "writer construction failed")?;
        write_generated_image(&mut writer, SELF_TEST_IMAGE_LEN, SELF_TEST_IMAGE_SEED)
            .await
            .map_err(|_| "image write failed")?;
        writer
            .finish_and_verify(&sha)
            .await
            .map_err(|_| "image verification failed")?;
        let seq = store
            .select_next_slot(OtaSlot::App1)
            .await
            .map_err(|_| "activation failed")?;
        let boot = store
            .simulate_bootloader_boot()
            .await
            .map_err(|_| "update boot failed")?;
        let pending = boot.entry.and_then(|entry| entry.state());
        if boot.slot != OtaSlot::App1 || pending != Some(OtaImageState::PendingVerify) {
            return Err("the update did not boot pending verification");
        }
        if attempt == 0 {
            // The health gates fail: rolled back to app0.
            if store.confirm_boot(OtaSlot::App1, false).await
                != Ok(BootVerdict::RolledBack(OtaSlot::App0))
            {
                return Err("a failed gate did not roll back");
            }
            let boot = store
                .simulate_bootloader_boot()
                .await
                .map_err(|_| "rollback boot failed")?;
            if boot.slot != OtaSlot::App0 {
                return Err("the rollback did not boot app0");
            }
        } else {
            if store.confirm_boot(OtaSlot::App1, true).await != Ok(BootVerdict::MarkedValid) {
                return Err("a passed gate did not confirm the image");
            }
            let boot = store
                .simulate_bootloader_boot()
                .await
                .map_err(|_| "confirmed boot failed")?;
            let state = boot.entry.and_then(|entry| entry.state());
            if boot.slot != OtaSlot::App1 || state != Some(OtaImageState::Valid) {
                return Err("the confirmed image did not stay");
            }
            return Ok(OtaLifecycleRun {
                confirmed_seq: seq,
                otadata_ops: store.flash_mut().mutating_ops(),
            });
        }
    }
    Err("lifecycle incomplete")
}

/// Outcome of [`session_http_get`].
pub struct HttpGetRun {
    /// The installed image.
    pub installed: OtaInstalled,
    /// `AT+SHREAD` commands that read it.
    pub reads: u16,
    /// Virtual time the session took, milliseconds.
    pub virtual_ms: u64,
}

/// [`apply_ota_from_modem`] over the simulated SIM7080G and RAM flash (see
/// the module docs).
///
/// # Errors
///
/// The violated expectation.
pub async fn session_http_get(progress: &impl Progress) -> Result<HttpGetRun, &'static str> {
    let sim = SimModem::new(SimConfig {
        http_get_body: SimBody::Image {
            len: SELF_TEST_IMAGE_LEN,
            seed: SELF_TEST_IMAGE_SEED,
        },
        ..SimConfig::DEFAULT
    });
    let slot = RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())));
    let session = ModemSession::new(
        &slot,
        SessionSettings::new(
            SELF_TEST_DEVICE_ID,
            SELF_TEST_ENDPOINT,
            CellularConfig::new("iot.example"),
        ),
    );
    let mut apps = RamApps::new();
    let mut otadata = RamOtadata::new();
    let first = OtaDataStore::new(&mut otadata, 0..OTADATA_LEN)
        .map_err(|_| "otadata construction failed")?
        .simulate_bootloader_boot()
        .await
        .map_err(|_| "first boot failed")?;
    if first.slot != OtaSlot::App0 {
        return Err("a fresh flash did not boot app0");
    }

    let target = OtaTarget {
        app_flash: &mut apps,
        app_range: ram_slot(OtaSlot::App1),
        otadata: OtaDataStore::new(&mut otadata, 0..OTADATA_LEN)
            .map_err(|_| "otadata construction failed")?,
        running: OtaSlot::App0,
    };
    let sha = generated_image_sha(SELF_TEST_IMAGE_LEN, SELF_TEST_IMAGE_SEED);
    let mut sink =
        OtaInstaller::new(target, progress).map_err(|_| "installer construction failed")?;
    let path = "/api/v1/firmware/self-test.bin";
    let installed = apply_ota_from_modem(&session, path, &sha, &mut sink)
        .await
        .map_err(|_| "download, verification or activation failed")?;
    if installed.slot != OtaSlot::App1 || installed.len != SELF_TEST_IMAGE_LEN {
        return Err("wrong image installed");
    }
    let stats = session.stats();
    let expected_reads = usize::try_from(SELF_TEST_IMAGE_LEN)
        .unwrap_or(0)
        .div_ceil(SHREAD_CHUNK_BYTES);
    if usize::from(stats.last_reads) != expected_reads || stats.last_status != Some(200) {
        return Err("image not read in AT+SHREAD blocks");
    }
    if session.state() != Some(StateKind::Idle) || sim.snapshot().pdp_active {
        return Err("modem not left idle and detached");
    }
    let boot = OtaDataStore::new(&mut otadata, 0..OTADATA_LEN)
        .map_err(|_| "otadata construction failed")?
        .simulate_bootloader_boot()
        .await
        .map_err(|_| "update boot failed")?;
    let pending = boot.entry.and_then(|entry| entry.state());
    if boot.slot != OtaSlot::App1 || pending != Some(OtaImageState::PendingVerify) {
        return Err("the update did not boot pending verification");
    }

    let shutdown = session.power_off().await.map_err(|_| "power_off failed")?;
    if !shutdown.rails_off || sim.snapshot().dc3 {
        return Err("modem not powered down");
    }
    Ok(HttpGetRun {
        installed,
        reads: stats.last_reads,
        virtual_ms: sim.snapshot().now_ms,
    })
}
