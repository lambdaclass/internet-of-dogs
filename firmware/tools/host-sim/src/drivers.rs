//! The Milestone 2 drivers, run end to end on the host.
//!
//! - [`pmu_bring_up`]: `axp2101::Axp2101::init_t_sim7080g_s3` on a
//!   [`SimPmu`] register file, with every write logged.
//! - [`gnss_pipeline`]: a raw `+CGNSINF` line through `parse_cgnsinf`, the
//!   fix-quality gates and the backend JSON encoder.
//! - [`modem_duty_cycle`]: one complete wake on [`SimModem`] — power on,
//!   GNSS fix, LTE-M attach, HTTPS `POST /api/v1/telemetry`, detach and
//!   graceful power-off — with the battery reading from the simulated PMU.
//!
//! Everything runs the real `no_std` driver code; only the UART, PMU bus and
//! clock are simulated.

use axp2101::sim::{PmuWrite, SimPmu};
use axp2101::{Axp2101, BatteryStatus, ControllableRail, Register};
use embassy_futures::block_on;
use sim7080g::sim::{SAMPLE_CGNSINF, SimConfig, SimModem, SimStats};
use sim7080g::state::StateKind;
use sim7080g::{
    AttachInfo, CellularConfig, FixRejection, GnssCriteria, GnssSample, HttpEndpoint, HttpResponse,
    MAX_HTTP_BODY_BYTES, Modem, ShutdownReport, TELEMETRY_PATH, TlsConfig,
    encode_telemetry_batch_json, encode_telemetry_json, parse_cgnsinf,
};
use tracker_core::{BatteryPercent, TelemetryFix};

/// Device UUID used in the demo payloads (a version-4 UUID).
pub const DEMO_DEVICE_ID: [u8; 16] = [
    0x3f, 0x2a, 0x6c, 0x1e, 0x9b, 0x4d, 0x4f, 0x8a, 0xa1, 0x52, 0x0e, 0x7c, 0x45, 0xd3, 0x90, 0x6b,
];

/// Simulated backend endpoint (TLS 1.2, CA stored as `ca.pem`).
pub const DEMO_ENDPOINT: HttpEndpoint<'static> = HttpEndpoint {
    base_url: "https://api.internet-of-dogs.test",
    tls: TlsConfig::Tls12 {
        ca_cert_name: DEMO_CA_NAME,
    },
    bearer_token: Some("demo-device-token"),
};

/// Name of the CA certificate in the modem file system.
pub const DEMO_CA_NAME: &str = "ca.pem";

/// Placeholder PEM uploaded by the demo (the simulator does not parse it).
const DEMO_CA_PEM: &[u8] =
    b"-----BEGIN CERTIFICATE-----\nTUlJQmhvc3Qtc2ltLWRlbW8=\n-----END CERTIFICATE-----\n";

/// APN used by the demo attach.
pub const DEMO_APN: &str = "iot.example";

/// Registers named in the bring-up log.
const NAMED_REGISTERS: [Register; 14] = [
    Register::Status1,
    Register::Status2,
    Register::ChipId,
    Register::AdcChannelCtrl,
    Register::BatteryVoltageHigh,
    Register::BatteryVoltageLow,
    Register::TsPinCtrl,
    Register::DcdcEnable,
    Register::Dc3Voltage,
    Register::LdoEnable0,
    Register::Aldo3Voltage,
    Register::Bldo1Voltage,
    Register::Bldo2Voltage,
    Register::BatteryPercent,
];

/// Debug name of the register at `addr`, or `"?"`.
#[must_use]
pub fn register_name(addr: u8) -> String {
    NAMED_REGISTERS
        .iter()
        .find(|register| register.addr() == addr)
        .map_or_else(|| "?".to_owned(), |register| format!("{register:?}"))
}

/// Result of [`pmu_bring_up`].
#[derive(Clone, Debug)]
pub struct PmuBringUp {
    /// Writes made by the first `init_t_sim7080g_s3`, in order.
    pub writes: Vec<PmuWrite>,
    /// Writes made by a second, identical call (expected: none).
    pub rerun_writes: usize,
    /// Whether any write reached DC1 (expected: `false`).
    pub dc1_violated: bool,
    /// The DC1 voltage register (`0x82`) appears in the write log.
    pub dc1_voltage_written: bool,
    /// I2C transactions caused by a rejected BLDO1 disable (expected: 0).
    pub bldo1_disable_transactions: usize,
    /// Whether the BLDO1 disable was rejected.
    pub bldo1_disable_rejected: bool,
    /// Rail states after bring-up.
    pub rails: Vec<(ControllableRail, bool)>,
    /// Battery voltage, mV.
    pub battery_mv: Option<u16>,
    /// Battery and charger status.
    pub battery: BatteryStatus,
}

/// Runs the board bring-up on a fresh [`SimPmu`].
///
/// # Errors
///
/// A description of the first driver error.
pub fn pmu_bring_up() -> Result<PmuBringUp, String> {
    let mut pmu = Axp2101::new(SimPmu::new());
    block_on(pmu.init_t_sim7080g_s3()).map_err(|e| format!("init: {e}"))?;
    let mut bus = pmu.release();
    let writes = bus.writes().to_vec();
    let dc1_voltage_written = writes
        .iter()
        .any(|write| write.addr == axp2101::register::DC1_VOLTAGE_ADDR);

    bus.clear_log();
    let mut pmu = Axp2101::new(bus);
    block_on(pmu.init_t_sim7080g_s3()).map_err(|e| format!("re-init: {e}"))?;
    let mut bus = pmu.release();
    let rerun_writes = bus.write_count();

    bus.clear_log();
    let mut pmu = Axp2101::new(bus);
    let bldo1_disable_rejected = block_on(pmu.set_rail_enabled(ControllableRail::Bldo1, false))
        .is_err_and(|error| {
            matches!(
                error,
                axp2101::Error::Rail(axp2101::RailError::Protected(ControllableRail::Bldo1))
            )
        });
    let mut bus = pmu.release();
    let bldo1_disable_transactions = bus.transactions();
    let dc1_violated = bus.dc1_violated();

    bus.clear_log();
    let mut pmu = Axp2101::new(bus);
    let mut rails = Vec::new();
    for rail in ControllableRail::ALL {
        let on = block_on(pmu.rail_enabled(rail)).map_err(|e| format!("read {rail:?}: {e}"))?;
        rails.push((rail, on));
    }
    let battery_mv = block_on(pmu.battery_voltage_mv()).map_err(|e| format!("vbat: {e}"))?;
    let battery = block_on(pmu.battery_status()).map_err(|e| format!("status: {e}"))?;

    Ok(PmuBringUp {
        writes,
        rerun_writes,
        dc1_violated,
        dc1_voltage_written,
        bldo1_disable_transactions,
        bldo1_disable_rejected,
        rails,
        battery_mv,
        battery,
    })
}

/// Result of [`gnss_pipeline`].
#[derive(Clone, Debug)]
pub struct GnssPipeline {
    /// The raw `+CGNSINF` payload.
    pub line: String,
    /// The parsed report.
    pub sample: GnssSample,
    /// The fix accepted by [`GnssCriteria::DEFAULT`].
    pub fix: TelemetryFix,
    /// `POST /api/v1/telemetry` body for the fix.
    pub json: String,
    /// Verdict on a no-fix report.
    pub no_fix: Result<TelemetryFix, FixRejection>,
    /// `(bytes, fixes packed, fixes offered)` for a batch of identical fixes.
    pub batch: (usize, usize, usize),
}

/// Parses [`SAMPLE_CGNSINF`], gates it and encodes it.
///
/// # Errors
///
/// A description of the first failure.
pub fn gnss_pipeline() -> Result<GnssPipeline, String> {
    let line = format!("+CGNSINF: {SAMPLE_CGNSINF}");
    let sample = parse_cgnsinf(&line).map_err(|e| format!("parse: {e}"))?;
    let fix = GnssCriteria::DEFAULT
        .evaluate(&sample)
        .map_err(|e| format!("gate: {e}"))?;
    let mut out = [0_u8; MAX_HTTP_BODY_BYTES];
    let len = encode_telemetry_json(&DEMO_DEVICE_ID, &fix, &mut out)
        .map_err(|e| format!("encode: {e}"))?;
    let json = utf8(out.get(..len))?;

    let no_fix = parse_cgnsinf(&format!("+CGNSINF: {}", sim7080g::sim::NO_FIX_CGNSINF))
        .map_err(FixRejection::Parse)
        .and_then(|sample| GnssCriteria::DEFAULT.evaluate(&sample));

    let full = fix
        .with_battery(BatteryPercent::saturating(87))
        .with_signal_rssi_dbm(-73);
    let offered = [full; 8];
    let (bytes, packed) = encode_telemetry_batch_json(&DEMO_DEVICE_ID, &offered, &mut out)
        .map_err(|e| format!("batch: {e}"))?;

    Ok(GnssPipeline {
        line,
        sample,
        fix,
        json,
        no_fix,
        batch: (bytes, packed, offered.len()),
    })
}

/// Result of [`modem_duty_cycle`].
#[derive(Clone, Debug)]
pub struct DutyCycle {
    /// RF typestate after each transition, starting and ending powered off.
    pub states: [StateKind; 7],
    /// The fix acquired from the simulated receiver.
    pub fix: TelemetryFix,
    /// Network registration and signal at attach.
    pub attach: AttachInfo,
    /// The JSON body that was POSTed.
    pub body: String,
    /// The backend's reply.
    pub response: HttpResponse,
    /// The response body.
    pub response_body: String,
    /// Power-off outcome.
    pub shutdown: ShutdownReport,
    /// Simulator counters.
    pub stats: SimStats,
    /// Virtual time spent, milliseconds.
    pub virtual_ms: u64,
}

/// One complete simulated wake. See the module docs.
///
/// # Errors
///
/// The first failing step, described.
pub fn modem_duty_cycle() -> Result<DutyCycle, String> {
    // Battery reading as the wake controller would take it (read-only).
    let mut pmu = Axp2101::new(SimPmu::new());
    let battery = block_on(pmu.battery_status()).map_err(|e| format!("pmu: {e}"))?;

    let sim = SimModem::new(SimConfig::DEFAULT);
    let off = Modem::new(sim.uart(), sim.control());
    let s0 = off.state();

    let idle = block_on(off.power_on()).map_err(|e| format!("power_on: {}", e.error))?;
    let s1 = idle.state();

    let mut gnss = block_on(idle.start_gnss()).map_err(|e| format!("start_gnss: {}", e.error))?;
    let s2 = gnss.state();
    let fix = block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 30_000))
        .map_err(|e| format!("acquire_fix: {e}"))?;
    let mut idle = block_on(gnss.stop_gnss()).map_err(|e| format!("stop_gnss: {}", e.error))?;
    let s3 = idle.state();

    block_on(idle.provision_ca_cert(DEMO_CA_NAME, DEMO_CA_PEM))
        .map_err(|e| format!("provision_ca_cert: {e}"))?;

    let (mut cellular, attach) = block_on(idle.attach_cellular(&CellularConfig::new(DEMO_APN)))
        .map_err(|e| format!("attach_cellular: {}", e.error))?;
    let s4 = cellular.state();

    let mut fix = fix;
    if let Some(percent) = battery.percent {
        fix = fix.with_battery(BatteryPercent::saturating(percent));
    }
    if let Some(rssi) = attach.rssi_dbm {
        fix = fix.with_signal_rssi_dbm(rssi);
    }
    let mut body = [0_u8; MAX_HTTP_BODY_BYTES];
    let len = encode_telemetry_json(&DEMO_DEVICE_ID, &fix, &mut body)
        .map_err(|e| format!("encode: {e}"))?;
    let body = body.get(..len).ok_or("encoded length out of range")?;
    let mut reply = [0_u8; 128];
    let response =
        block_on(cellular.http_post_json(&DEMO_ENDPOINT, TELEMETRY_PATH, body, &mut reply))
            .map_err(|e| format!("http_post_json: {e}"))?;
    let response_body = utf8(reply.get(..response.body_len))?;

    let idle = block_on(cellular.detach_cellular())
        .map_err(|e| format!("detach_cellular: {}", e.error))?;
    let s5 = idle.state();
    let (off, shutdown) = block_on(idle.power_off());
    let s6 = off.state();

    Ok(DutyCycle {
        states: [s0, s1, s2, s3, s4, s5, s6],
        fix,
        attach,
        body: utf8(Some(body))?,
        response,
        response_body,
        shutdown,
        stats: sim.stats(),
        virtual_ms: sim.snapshot().now_ms,
    })
}

fn utf8(bytes: Option<&[u8]>) -> Result<String, String> {
    let bytes = bytes.ok_or("length out of range")?;
    String::from_utf8(bytes.to_vec()).map_err(|e| format!("not UTF-8: {e}"))
}
