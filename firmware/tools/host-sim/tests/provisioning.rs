//! Milestone 5 runtime provisioning, end to end on the host:
//!
//! - `host-sim provision` / `inspect-config` as a user runs them (the real
//!   binary), including every way of getting the arguments wrong;
//! - a collar booting from a provisioned `config` image: credentials from
//!   flash, the CA certificate synced to the (simulated) modem exactly once,
//!   then a real wake cycle authenticated with the flash token;
//! - a complete console session on a blank partition (the same input as
//!   the board's on-target `console_flow` self-test);
//! - every rendering of the credentials.
//!
//! Zero token leakage is asserted on every output: neither the token nor
//! its 64 hex digits (nor any 16-character piece of them) may appear.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use std::cell::RefCell;
use std::convert::Infallible;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use embassy_futures::block_on;
use host_sim::provision::{
    self, CONFIG_IMAGE_SIZE, CaSync, ConfigImage, ProvisionParams, TOKEN_ENV, build_image,
    parse_provision_args, provision_report, read_image, sync_ca_cert,
};
use sim7080g::sim::{SimConfig, SimModem};
use sim7080g::{
    CellularConfig, HttpEndpoint, Modem, ModemSession, ModemSlot, SessionSettings, TlsConfig,
};
use storage::console::{ConsoleAction, ProvisioningConsole};
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash};
use storage::{
    ConfigStore, MAX_STORED_CA_PEM_BYTES, ProvisioningData, ProvisioningError, ProvisioningField,
    StorageError, TelemetryQueue,
};
use tracker_core::cycle::FlushStatus;
use tracker_core::ports::{BatteryReader, WakeClock};
use tracker_core::{
    BatteryPercent, BatterySnapshot, RtcState, TrackingMode, WakePorts, run_wake_cycle,
};

/// The secret under test: a well-formed token that must never come back.
const RAW_TOKEN: &str = concat!(
    "ptk_",
    "0f1e2d3c4b5a6978",
    "8796a5b4c3d2e1f0",
    "1234567890abcdef",
    "fedcba0987654321"
);
const DEVICE: &str = "5e7a3c10-9b2d-4f61-8a07-c43e52d1960f";
const BACKEND: &str = "https://api.internet-of-dogs.example";
const PEM: &[u8] = b"-----BEGIN CERTIFICATE-----
MIIBszCCAVmgAwIBAgIUQ2EaZ2VudGx5LXRlc3RpbmctY2VydGlmaWNhdGUwCgYI
KoZIzj0EAwIwHzEdMBsGA1UEAwwUcGV0LXRyYWNrZXIgdGVzdCBDQTAeFw0yNjAx
MDEwMDAwMDBaFw0zNjAxMDEwMDAwMDBaMB8xHTAbBgNVBAMMFHBldC10cmFja2Vy
-----END CERTIFICATE-----
";

/// Fails if `text` holds the token, its hex part or any 16-character piece
/// of it.
fn assert_no_leak(label: &str, text: &str) {
    assert!(
        !text.contains(RAW_TOKEN),
        "{label}: the token leaked:\n{text}"
    );
    assert!(
        !text.contains(&RAW_TOKEN[4..]),
        "{label}: the token's hex digits leaked:\n{text}"
    );
    for piece in RAW_TOKEN.as_bytes().windows(16) {
        let piece = std::str::from_utf8(piece).unwrap();
        assert!(
            !text.contains(piece),
            "{label}: a piece of the token ({piece}) leaked:\n{text}"
        );
    }
}

/// A scratch directory, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("host-sim-m5-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, file: &str) -> PathBuf {
        self.0.join(file)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs the `host-sim` binary; `token_env` sets (or clears) the token
/// variable.
fn host_sim(args: &[&str], token_env: Option<&str>) -> (Output, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_host-sim"));
    command.args(args).env_remove(TOKEN_ENV);
    if let Some(token) = token_env {
        command.env(TOKEN_ENV, token);
    }
    let output = command.output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output, text)
}

fn path_str(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn provision_cli_writes_a_flashable_image_and_never_prints_the_token() {
    let scratch = Scratch::new("cli");
    let pem = scratch.path("ca.pem");
    let image = scratch.path("config.bin");
    std::fs::write(&pem, PEM).unwrap();

    let args = [
        "provision",
        "--device-id",
        DEVICE,
        "--backend-url",
        BACKEND,
        "--apn",
        "iot.1nce.net",
        "--ca-cert-name",
        "ca.pem",
        "--ca-pem",
        path_str(&pem),
        "--mode",
        "live",
        "--out",
        path_str(&image),
    ];
    let (output, text) = host_sim(&args, Some(RAW_TOKEN));
    assert!(output.status.success(), "{text}");
    for needle in [
        "config partition image verified",
        DEVICE,
        "token:       <redacted, 68 chars>",
        "ca.pem (249 B in 1 chunk(s), sha256",
        "config:      Live",
        "65536 B = the `config` partition at 0x610000",
        &format!("espflash write-bin 0x610000 {}", image.display()),
    ] {
        assert!(text.contains(needle), "missing `{needle}`:\n{text}");
    }
    assert_no_leak("provision", &text);
    let bytes = std::fs::read(&image).unwrap();
    assert_eq!(bytes.len(), CONFIG_IMAGE_SIZE);

    let (output, text) = host_sim(&["inspect-config", path_str(&image)], None);
    assert!(output.status.success(), "{text}");
    for needle in [
        &format!("provisioning: device {DEVICE}, backend {BACKEND} (TLS 1.2, CA ca.pem)"),
        "APN iot.1nce.net, token <redacted, 68 chars>",
        "SHA-256 verified (not yet in the modem: synced on boot)",
        &format!("config:       v0 Live for device {DEVICE}"),
    ] {
        assert!(text.contains(needle), "missing `{needle}`:\n{text}");
    }
    assert_no_leak("inspect-config", &text);

    // `--token` works too (and is no more printed than the variable).
    let plain = scratch.path("plain.bin");
    let (output, text) = host_sim(
        &[
            "provision",
            "--device-id",
            DEVICE,
            "--token",
            RAW_TOKEN,
            "--backend-url",
            "http://10.0.2.2:8080",
            "--out",
            path_str(&plain),
        ],
        None,
    );
    assert!(output.status.success(), "{text}");
    assert!(text.contains("TLS:         none (plain HTTP: development only)"));
    assert!(text.contains("apn:         network-assigned"));
    assert!(text.contains("config:      defaults"));
    assert_no_leak("provision --token", &text);
    let contents = read_image(&std::fs::read(&plain).unwrap()).unwrap();
    assert_eq!(contents.provisioning.unwrap().device_token(), RAW_TOKEN);
    assert!(matches!(contents.ca, Ok(None)));
    assert_eq!(contents.config, None);
}

#[test]
fn provision_errors_name_the_problem_but_never_echo_the_token() {
    let scratch = Scratch::new("errors");
    let out = scratch.path("never-written.bin");
    let out = path_str(&out);
    let base = ["provision", "--device-id", DEVICE, "--backend-url", BACKEND];
    let token_url = format!("https://{RAW_TOKEN}");
    let dashed = format!("--{RAW_TOKEN}");
    let upper = RAW_TOKEN.to_uppercase();
    let cases: Vec<(Vec<&str>, Option<&str>, &str)> = vec![
        // The token pasted into the wrong field.
        (
            vec!["--apn", RAW_TOKEN, "--ca-cert-name", "ca.pem", "--out", out],
            Some(RAW_TOKEN),
            "apn looks like a device token",
        ),
        (
            vec!["--ca-cert-name", RAW_TOKEN, "--out", out],
            Some(RAW_TOKEN),
            "ca_cert_name",
        ),
        (
            vec!["--ca-cert-name", "ptk_ca.pem", "--out", out],
            Some(RAW_TOKEN),
            "ca_cert_name looks like a device token",
        ),
        // A stray token, as an argument or glued to dashes.
        (
            vec!["--ca-cert-name", "ca.pem", "--out", out, RAW_TOKEN],
            Some(RAW_TOKEN),
            "unexpected argument #9 (not echoed)",
        ),
        (
            vec![dashed.as_str(), "--ca-cert-name", "ca.pem", "--out", out],
            Some(RAW_TOKEN),
            "(not echoed)",
        ),
        // Malformed tokens.
        (
            vec![
                "--token",
                &RAW_TOKEN[..60],
                "--ca-cert-name",
                "ca.pem",
                "--out",
                out,
            ],
            None,
            "device_token must be `ptk_` + 64 lowercase hex digits",
        ),
        (
            vec!["--ca-cert-name", "ca.pem", "--out", out],
            Some(upper.as_str()),
            "device_token must be",
        ),
        // Missing pieces.
        (
            vec!["--ca-cert-name", "ca.pem", "--out", out],
            None,
            "the token is required: --token or INTERNET_OF_DOGS_DEVICE_TOKEN",
        ),
        (
            vec!["--out", out],
            Some(RAW_TOKEN),
            "ca_cert_name is required with an https:// backend_url",
        ),
        (
            vec![
                "--ca-cert-name",
                "ca.pem",
                "--ca-pem",
                "/nonexistent/ca.pem",
                "--out",
                out,
            ],
            Some(RAW_TOKEN),
            "cannot read --ca-pem",
        ),
        (
            vec!["--ca-cert-name", "ca.pem", "--mode", "turbo", "--out", out],
            Some(RAW_TOKEN),
            "--mode must be normal, live or eco",
        ),
        (
            vec!["--ca-cert-name", "ca.pem", "--out"],
            Some(RAW_TOKEN),
            "--out needs a value",
        ),
    ];
    for (extra, token_env, expected) in cases {
        let mut args = base.to_vec();
        args.extend(extra);
        let (output, text) = host_sim(&args, token_env);
        assert!(!output.status.success(), "{args:?} succeeded:\n{text}");
        assert!(text.contains(expected), "expected `{expected}`:\n{text}");
        assert_no_leak(expected, &text);
        assert!(!text.contains(&RAW_TOKEN[..60]));
        assert!(!text.contains(&upper[4..]));
    }
    // A bad URL is refused by the same rule the console and firmware use.
    let (output, text) = host_sim(
        &[
            "provision",
            "--device-id",
            DEVICE,
            "--backend-url",
            &token_url,
            "--out",
            out,
        ],
        Some(RAW_TOKEN),
    );
    assert!(!output.status.success());
    assert!(
        text.contains("backend_url looks like a device token"),
        "{text}"
    );
    assert_no_leak("token in the URL", &text);
    assert!(!Path::new(out).exists(), "nothing written on error");
}

#[test]
fn parsed_parameters_and_reports_redact_the_token() {
    let args = [
        "--device-id",
        DEVICE,
        "--backend-url",
        BACKEND,
        "--ca-cert-name",
        "ca.pem",
        "--out",
        "config.bin",
    ];
    let params = parse_provision_args(&args, Some(RAW_TOKEN.to_owned())).unwrap();
    assert_eq!(params.token, RAW_TOKEN);
    let debug = format!("{params:?}");
    assert!(debug.contains("token: <redacted, 68 chars>"), "{debug}");
    assert_no_leak("ProvisionParams::Debug", &debug);

    let built = build_image(&params, Some(PEM)).unwrap();
    let report = provision_report(&built, Path::new("config.bin"));
    assert_no_leak("provision_report", &report);
    // The image holds the token (it is the credential store), the report
    // does not.
    assert!(
        built
            .image
            .windows(RAW_TOKEN.len())
            .any(|window| window == RAW_TOKEN.as_bytes())
    );
}

/// Battery stand-in: 80 %, not charging.
struct Battery;

impl BatteryReader for Battery {
    type Error = Infallible;

    async fn read_battery(&mut self) -> Result<Option<BatterySnapshot>, Infallible> {
        Ok(Some(BatterySnapshot {
            level: BatteryPercent::saturating(80),
            charging: false,
        }))
    }
}

struct Clock;

impl WakeClock for Clock {
    fn elapsed_s(&mut self) -> u32 {
        0
    }
}

/// The endpoint the board builds from a flash record
/// (`RuntimeCredentials::endpoint`).
fn endpoint(data: &ProvisioningData) -> HttpEndpoint<'_> {
    HttpEndpoint {
        base_url: data.backend_url(),
        tls: TlsConfig::Tls12 {
            ca_cert_name: data.ca_cert_name(),
        },
        bearer_token: Some(data.device_token()),
    }
}

fn store_from(image: &[u8]) -> ConfigStore<ConfigImage> {
    let mut flash = ConfigImage::new();
    flash.image_mut().copy_from_slice(image);
    ConfigStore::new(flash, 0..CONFIG_IMAGE_SIZE as u32).unwrap()
}

#[test]
fn a_flash_provisioned_collar_syncs_its_ca_once_and_uploads_with_the_flash_token() {
    let params = ProvisionParams {
        device_id: DEVICE.to_owned(),
        token: RAW_TOKEN.to_owned(),
        backend_url: BACKEND.to_owned(),
        apn: "iot.1nce.net".to_owned(),
        ca_cert_name: "ca.pem".to_owned(),
        ca_pem: None,
        mode: Some(TrackingMode::Live),
        out: PathBuf::from("unused"),
    };
    let built = build_image(&params, Some(PEM)).unwrap();
    let mut store = store_from(&built.image);

    // Boot 1: everything from flash; the certificate is not in the modem yet.
    let data = block_on(store.load_provisioning()).unwrap().unwrap();
    let config = block_on(store.load()).unwrap().unwrap();
    assert_eq!(config.tracking_mode, TrackingMode::Live);
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())));
    let session = ModemSession::new(
        &slot,
        SessionSettings::new(
            data.device_id(),
            endpoint(&data),
            CellularConfig::new(data.apn()),
        ),
    );
    let synced = block_on(sync_ca_cert(&session, &mut store, data.ca_cert_name()));
    assert!(matches!(synced, CaSync::Synced(meta) if meta.total_len() == PEM.len()));
    assert_eq!(sim.stats().cert_bytes, PEM.len());
    assert!(sim.transcript_contains("AT+CFSWFILE=3,\"ca.pem\",0,249,10000"));

    // The wake cycle runs on the same, already powered modem, authenticated
    // with the token from flash, in Live mode (30 s on an 80 % battery).
    let range = 0..(4 * SECTOR_SIZE) as u32;
    let mut queue = TelemetryQueue::new(SimNorFlash::<{ 4 * SECTOR_SIZE }>::new(), range).unwrap();
    let mut rtc = RtcState::DEFAULT;
    let summary = block_on(run_wake_cycle(
        &mut rtc,
        &config,
        WakePorts {
            gnss: &mut session.position_source(),
            uplink: &mut session.uplink(),
            queue: &mut queue,
            battery: &mut Battery,
            clock: &mut Clock,
        },
    ));
    assert_eq!(summary.flush.status, FlushStatus::Drained);
    assert_eq!(summary.flush.accepted, 1);
    assert_eq!(summary.next_sleep_s, 30);
    assert!(sim.transcript_contains(&format!("Bearer {RAW_TOKEN}")));
    assert_eq!(
        session.stats().power_ons,
        1,
        "one power-on for sync and wake"
    );
    assert!(block_on(session.power_off()).unwrap().rails_off);
    let session_debug = format!("{session:?}");
    assert_no_leak("ModemSession::Debug", &session_debug);

    // Boot 2: the modem already holds this certificate: no AT traffic.
    let mut store = store_from(store.into_flash().image());
    let sim = SimModem::new(SimConfig::DEFAULT);
    let slot = RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())));
    let session = ModemSession::new(
        &slot,
        SessionSettings::new(
            data.device_id(),
            endpoint(&data),
            CellularConfig::new(data.apn()),
        ),
    );
    let again = block_on(sync_ca_cert(&session, &mut store, "ca.pem"));
    assert!(matches!(again, CaSync::AlreadySynced(_)), "{again:?}");
    assert_eq!(sim.stats().commands, 0);
    assert_eq!(sim.stats().boots, 0);

    // A rotated certificate is uploaded again, once.
    let rotated = [PEM, b"# rotated\n"].concat();
    block_on(store.save_ca_cert("ca.pem", &rotated)).unwrap();
    let synced = block_on(sync_ca_cert(&session, &mut store, "ca.pem"));
    assert!(matches!(synced, CaSync::Synced(meta) if meta.total_len() == rotated.len()));
    assert_eq!(sim.stats().cert_bytes, rotated.len());
    assert!(matches!(
        block_on(sync_ca_cert(&session, &mut store, "ca.pem")),
        CaSync::AlreadySynced(_)
    ));
    // The endpoint expects another name: nothing is sent.
    assert!(matches!(
        block_on(sync_ca_cert(&session, &mut store, "other.pem")),
        CaSync::OtherName(_)
    ));
    // inspect-config agrees.
    let report = {
        let scratch = Scratch::new("synced");
        let image = scratch.path("config.bin");
        std::fs::write(&image, store.into_flash().image()).unwrap();
        provision::inspect(&image).unwrap()
    };
    assert!(
        report.contains("SHA-256 verified (in the modem)"),
        "{report}"
    );
    assert_no_leak("inspect-config after sync", &report);
}

/// The board's on-target `console_flow` self-test input
/// (`boards/lilygo-t-sim7080g-s3/src/self_test.rs`), with this test's token.
fn console_session() -> Vec<Vec<u8>> {
    let token = RAW_TOKEN.as_bytes().to_vec();
    let mut session: Vec<Vec<u8>> = [
        &b"help\r\n"[..],
        b"set-device 3f2a6c1e-9b4d-4f8a-a152-0e7c45d3906b\r\n",
        b"set-token ",
    ]
    .iter()
    .map(|input| input.to_vec())
    .collect();
    session.extend([
        token.clone(),
        b"\r\n".to_vec(),
        b"set-url https://api.internet-of-dogs.test\r\n".to_vec(),
        b"set-apn iot.example\r\n".to_vec(),
        b"set-ca-name ca.pem\r\n".to_vec(),
        b"begin-ca\r\n".to_vec(),
        PEM.to_vec(),
        b"save\r\n".to_vec(),
        b"status\r\n".to_vec(),
        b"set-apn ".to_vec(),
        token.clone(),
        b"\r\n".to_vec(),
        b"set-url https://".to_vec(),
        token.clone(),
        b"\r\n".to_vec(),
        token,
        b"\r\n".to_vec(),
        b"set-token ptk_not-a-token\r\n".to_vec(),
        b"wipe\r\n".to_vec(),
    ]);
    session
}

#[test]
fn a_console_session_provisions_a_blank_partition_without_echoing_the_token() {
    let mut store = ConfigStore::new(ConfigImage::new(), 0..CONFIG_IMAGE_SIZE as u32).unwrap();
    let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
    let mut console = ProvisioningConsole::new(&mut pem);
    let mut out = String::new();
    console.greet(&mut out);
    for input in console_session() {
        let action = block_on(console.feed(&input, &mut store, &mut out));
        assert_eq!(action, ConsoleAction::Continue);
    }
    assert_eq!(
        block_on(console.feed(b"reboot\n", &mut store, &mut out)),
        ConsoleAction::Reboot
    );
    assert!(console.changed());
    assert_no_leak("console", &out);
    for needle in [
        "OK: token staged (<redacted, 68 chars>)",
        "OK: CA certificate saved (ca.pem (249 B in 1 chunk(s)",
        "OK: provisioning saved (device 3f2a6c1e-9b4d-4f8a-a152-0e7c45d3906b",
        "ERR: apn looks like a device token",
        "ERR: backend_url looks like a device token",
        "ERR: unknown command; type `help`",
        "OK: rebooting",
    ] {
        assert!(out.contains(needle), "missing `{needle}`:\n{out}");
    }
    // The board self-test collects the same session's replies in 4 KiB.
    eprintln!("console session: {} B of replies", out.len());
    assert!(out.len() < 4096, "{} B of replies", out.len());

    let stored = block_on(store.load_provisioning()).unwrap().unwrap();
    assert_eq!(stored.device_token(), RAW_TOKEN);
    assert_eq!(
        stored.apn(),
        "iot.example",
        "the token was not staged as APN"
    );
    let mut loaded = [0_u8; MAX_STORED_CA_PEM_BYTES];
    let (meta, len) = block_on(store.load_ca_cert(&mut loaded)).unwrap().unwrap();
    assert_eq!((meta.name(), &loaded[..len]), ("ca.pem", PEM));

    // The partition the console wrote is what `inspect-config` reads.
    let scratch = Scratch::new("console");
    let image = scratch.path("config.bin");
    std::fs::write(&image, store.into_flash().image()).unwrap();
    let (output, text) = host_sim(&["inspect-config", path_str(&image)], None);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("device 3f2a6c1e-9b4d-4f8a-a152-0e7c45d3906b"));
    assert_no_leak("inspect-config of a console image", &text);

    // `wipe confirm` leaves a blank partition.
    let mut store = store_from(&std::fs::read(&image).unwrap());
    let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
    let mut console = ProvisioningConsole::new(&mut pem);
    let mut out = String::new();
    block_on(console.feed(b"wipe confirm\n", &mut store, &mut out));
    assert_eq!(block_on(store.load_provisioning()), Ok(None));
    assert_eq!(block_on(store.load_ca_cert_meta()), Ok(None));
}

#[test]
fn every_rendering_of_the_credentials_redacts_the_token() {
    let data = ProvisioningData::new(
        tracker_core::parse_uuid(DEVICE).unwrap(),
        RAW_TOKEN,
        BACKEND,
        "iot.1nce.net",
        "ca.pem",
    )
    .unwrap();
    let endpoint = endpoint(&data);
    let settings =
        SessionSettings::new(data.device_id(), endpoint, CellularConfig::new(data.apn()));
    let mut rendered = String::new();
    write!(
        rendered,
        "{data}\n{data:?}\n{:?}\n{endpoint:?}\n{settings:?}\n",
        data.redacted_token()
    )
    .unwrap();
    for field in [
        ProvisioningField::DeviceId,
        ProvisioningField::DeviceToken,
        ProvisioningField::BackendUrl,
        ProvisioningField::Apn,
        ProvisioningField::CaCertName,
    ] {
        for error in [
            ProvisioningError::Missing(field),
            ProvisioningError::Invalid(field),
            ProvisioningError::TokenLike(field),
        ] {
            let storage_error = StorageError::InvalidProvisioning(error);
            writeln!(
                rendered,
                "{error} | {error:?} | {storage_error} | {storage_error:?}"
            )
            .unwrap();
        }
    }
    assert_no_leak("renderings", &rendered);
    assert_eq!(
        rendered.matches("<redacted, 68 chars>").count(),
        3,
        "{rendered}"
    );

    // Rejections of token-shaped input never carry it either.
    for (rejected, field) in [
        (
            ProvisioningData::new([1; 16], RAW_TOKEN, BACKEND, RAW_TOKEN, "ca.pem"),
            "apn",
        ),
        (
            ProvisioningData::new([1; 16], RAW_TOKEN, BACKEND, "iot", &RAW_TOKEN[..32]),
            "ca_cert_name",
        ),
        (
            ProvisioningData::new([1; 16], &RAW_TOKEN[..67], BACKEND, "iot", "ca.pem"),
            "device_token",
        ),
    ] {
        let error = rejected.unwrap_err();
        let text = format!("{error} {error:?}");
        assert!(text.contains(field) || text.contains("Apn") || text.contains("CaCertName"));
        assert_no_leak("rejection", &text);
    }
}
