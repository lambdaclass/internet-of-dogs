//! Milestone 5 runtime provisioning on the host.
//!
//! - `host-sim provision ...` ([`parse_provision_args`], [`build_image`]):
//!   validates a collar's identity, backend, APN and optional CA
//!   certificate with exactly the rules the firmware applies
//!   (`storage::ProvisioningData`, `sim7080g::HttpEndpoint::validate` and
//!   the modem's APN quoting), writes them through the real
//!   `storage::ConfigStore` into a 64 KiB image of the board's `config`
//!   partition (size and offset taken from `partitions.csv`), reads the
//!   image back through a fresh store, and prints the `espflash write-bin`
//!   command that installs it.
//! - `host-sim inspect-config <image>` ([`inspect`]): what a `config`
//!   partition image (from `provision`, or read back with `espflash
//!   read-flash`) holds.
//! - [`sync_ca_cert`]: the board's CA sync step (`src/ca_sync.rs`) over any
//!   `ModemSession`, so the host tests exercise the flash-to-modem flow.
//!
//! # The token never comes back out
//!
//! The token can be given with `--token` or, better (it stays out of the
//! shell history), in `INTERNET_OF_DOGS_DEVICE_TOKEN`. Every report, error and
//! `Debug` rendering here prints it as `<redacted, 68 chars>`; rejected
//! arguments are named by option, never echoed.

use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};

use embassy_futures::block_on;
use sim7080g::{HttpEndpoint, ModemControl, ModemError, ModemSession, SessionError, TlsConfig};
use storage::provisioning::looks_like_token;
use storage::sim_flash::SimNorFlash;
use storage::{
    CaCertMeta, CaSyncState, CaSyncStatus, ConfigStore, MAX_STORED_CA_PEM_BYTES, ProvisioningData,
    Redacted, StorageError,
};
use tracker_core::{DeviceConfig, TrackingMode, format_uuid, parse_uuid};

use crate::partitions::{self, BOARD_PARTITIONS_CSV};

// The stored limits are the modem driver's, so every provisioning record can
// be handed to the modem. The two crates do not depend on each other; the board
// makes the same check, but CI only builds this one.
const _: () = {
    assert!(storage::MAX_BACKEND_URL_LEN == sim7080g::http::MAX_URL_LEN);
    assert!(storage::provisioning::MAX_APN_TEXT_LEN == sim7080g::cellular::MAX_APN_LEN);
    assert!(storage::MAX_CA_CERT_NAME_LEN == sim7080g::http::MAX_CERT_NAME_LEN);
};

/// Size of the board's `config` partition (checked against `partitions.csv`
/// by [`config_partition`]).
pub const CONFIG_IMAGE_SIZE: usize = 64 * 1024;

/// The `config` partition image: the board's flash geometry (4-byte reads
/// and writes, 4 KiB sectors), so `sequential-storage` lays it out exactly
/// as `FlashStorage` does on the ESP32-S3.
pub type ConfigImage = SimNorFlash<CONFIG_IMAGE_SIZE, 4>;

/// Environment variable `provision` reads the token from when `--token` is
/// not given.
pub const TOKEN_ENV: &str = "INTERNET_OF_DOGS_DEVICE_TOKEN";

/// `provision` usage.
pub const PROVISION_USAGE: &str = "host-sim provision --device-id <uuid> [--token <ptk_...> | env \
     INTERNET_OF_DOGS_DEVICE_TOKEN] --backend-url <url> [--apn <apn>] [--ca-cert-name <name>] \
     [--ca-pem <file>] [--mode normal|live|eco] --out <path>";

/// `inspect-config` usage.
pub const INSPECT_USAGE: &str = "host-sim inspect-config <path>";

/// Offset and size of the board's `config` partition.
///
/// # Errors
///
/// The partition table does not parse, has no `config` partition, or its
/// size is not [`CONFIG_IMAGE_SIZE`].
pub fn config_partition() -> Result<(u32, u32), String> {
    let table = partitions::parse(BOARD_PARTITIONS_CSV)?;
    let config = table
        .iter()
        .find(|partition| partition.name == storage::CONFIG_PARTITION_LABEL)
        .ok_or("partitions.csv has no `config` partition")?;
    if usize::try_from(config.size).ok() != Some(CONFIG_IMAGE_SIZE) {
        return Err(format!(
            "partitions.csv sizes `config` at {} B, host-sim builds {CONFIG_IMAGE_SIZE} B images",
            config.size
        ));
    }
    Ok((config.offset, config.size))
}

/// The parsed `provision` command line. `Debug` redacts the token.
#[derive(Clone, PartialEq, Eq)]
pub struct ProvisionParams {
    /// Device UUID text.
    pub device_id: String,
    /// The bearer token (a secret).
    pub token: String,
    /// Backend base URL.
    pub backend_url: String,
    /// APN; empty for network-assigned.
    pub apn: String,
    /// CA certificate file name in the modem; empty for plain HTTP.
    pub ca_cert_name: String,
    /// PEM file to store as the CA certificate.
    pub ca_pem: Option<PathBuf>,
    /// Initial tracking mode, stored as a `DeviceConfig` (none: defaults).
    pub mode: Option<TrackingMode>,
    /// Image to write.
    pub out: PathBuf,
}

impl fmt::Debug for ProvisionParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProvisionParams")
            .field("device_id", &self.device_id)
            .field("token", &Redacted(self.token.len()))
            .field("backend_url", &self.backend_url)
            .field("apn", &self.apn)
            .field("ca_cert_name", &self.ca_cert_name)
            .field("ca_pem", &self.ca_pem)
            .field("mode", &self.mode)
            .field("out", &self.out)
            .finish()
    }
}

/// Parses `provision`'s arguments (after the subcommand). `env_token` is
/// [`TOKEN_ENV`], used when `--token` is absent.
///
/// # Errors
///
/// A usage error. It names options, never values.
pub fn parse_provision_args(
    args: &[&str],
    env_token: Option<String>,
) -> Result<ProvisionParams, String> {
    let mut device_id = None;
    let mut token = None;
    let mut backend_url = None;
    let mut apn = None;
    let mut ca_cert_name = None;
    let mut ca_pem = None;
    let mut mode = None;
    let mut out = None;

    let mut rest = args.iter().copied().enumerate();
    while let Some((position, arg)) = rest.next() {
        let slot = match arg {
            "--device-id" => &mut device_id,
            "--token" => &mut token,
            "--backend-url" => &mut backend_url,
            "--apn" => &mut apn,
            "--ca-cert-name" => &mut ca_cert_name,
            "--ca-pem" => &mut ca_pem,
            "--mode" => &mut mode,
            "--out" => &mut out,
            other => return Err(unexpected(position, other)),
        };
        let Some((_, value)) = rest.next() else {
            return Err(format!("{arg} needs a value"));
        };
        if slot.replace(value.to_owned()).is_some() {
            return Err(format!("{arg} given twice"));
        }
    }

    let token = match (token, env_token.filter(|token| !token.is_empty())) {
        (Some(token), _) | (None, Some(token)) => token,
        (None, None) => return Err(format!("the token is required: --token or {TOKEN_ENV}")),
    };
    let mode = mode
        .map(|name| TrackingMode::from_name(&name).ok_or("--mode must be normal, live or eco"))
        .transpose()?;
    Ok(ProvisionParams {
        device_id: device_id.ok_or("--device-id is required")?,
        token,
        backend_url: backend_url.ok_or("--backend-url is required")?,
        apn: apn.unwrap_or_default(),
        ca_cert_name: ca_cert_name.unwrap_or_default(),
        ca_pem: ca_pem.map(PathBuf::from),
        mode,
        out: out.map(PathBuf::from).ok_or("--out is required")?,
    })
}

/// A usage error for an unknown argument: names an option, never a value
/// (which could be a token pasted in the wrong place).
fn unexpected(position: usize, arg: &str) -> String {
    let nameable = arg.starts_with("--")
        && arg.len() <= 32
        && !looks_like_token(arg)
        && arg.bytes().all(|byte| byte.is_ascii_graphic());
    if nameable {
        format!("unknown option {arg}")
    } else {
        format!(
            "unexpected argument #{} (not echoed)",
            position.saturating_add(1)
        )
    }
}

/// What [`build_image`] produced.
pub struct ProvisionedImage {
    /// The partition contents.
    pub image: Box<[u8]>,
    /// The stored provisioning.
    pub data: ProvisioningData,
    /// The stored CA certificate, if any.
    pub ca: Option<CaCertMeta>,
    /// The stored configuration, if any.
    pub config: Option<DeviceConfig>,
    /// Absolute flash offset of the `config` partition.
    pub offset: u32,
}

/// Validates `params`, builds the `config` partition image and verifies it
/// by reading everything back through a fresh [`ConfigStore`]. `pem` is
/// the `--ca-pem` file contents.
///
/// # Errors
///
/// The first validation, storage or read-back problem (never the token).
pub fn build_image(
    params: &ProvisionParams,
    pem: Option<&[u8]>,
) -> Result<ProvisionedImage, String> {
    let (offset, _) = config_partition()?;
    let device_id =
        parse_uuid(&params.device_id).ok_or("device_id must be a canonical, non-nil UUID")?;
    let data = ProvisioningData::new(
        device_id,
        &params.token,
        &params.backend_url,
        &params.apn,
        &params.ca_cert_name,
    )
    .map_err(|error| error.to_string())?;
    check_with_modem_rules(&data)?;
    if pem.is_some() && params.ca_cert_name.is_empty() {
        return Err("--ca-pem needs --ca-cert-name (the file name in the modem)".to_owned());
    }
    let config = params.mode.map(|tracking_mode| DeviceConfig {
        device_id,
        tracking_mode,
        ..DeviceConfig::DEFAULT
    });

    let mut store =
        ConfigStore::new(ConfigImage::new(), whole_image()).map_err(|error| error.to_string())?;
    let ca = block_on(async {
        store.save_provisioning(&data).await?;
        let ca = match pem {
            Some(pem) => Some(store.save_ca_cert(&params.ca_cert_name, pem).await?),
            None => None,
        };
        if let Some(config) = &config {
            store.save(config).await?;
        }
        Ok::<_, StorageError>(ca)
    })
    .map_err(|error| error.to_string())?;
    let image: Box<[u8]> = Box::from(store.into_flash().image().as_slice());

    // Read back through a fresh store, as the collar will.
    let contents = read_image(&image).map_err(|error| format!("read-back failed: {error}"))?;
    if contents.provisioning != Some(data) {
        return Err("read-back failed: provisioning differs".to_owned());
    }
    if contents.config != config {
        return Err("read-back failed: configuration differs".to_owned());
    }
    match (&contents.ca, pem) {
        (Ok(None), None) => {}
        (Ok(Some((meta, stored))), Some(pem)) if Some(*meta) == ca && stored.as_slice() == pem => {}
        _ => return Err("read-back failed: CA certificate differs".to_owned()),
    }
    Ok(ProvisionedImage {
        image,
        data,
        ca,
        config,
        offset,
    })
}

/// The `provision` subcommand: parses, builds, writes `--out` and returns
/// the report.
///
/// # Errors
///
/// A usage, validation, file or storage error (never the token).
pub fn provision(args: &[&str], env_token: Option<String>) -> Result<String, String> {
    let params = parse_provision_args(args, env_token)?;
    let pem = match &params.ca_pem {
        Some(path) => Some(
            std::fs::read(path)
                .map_err(|error| format!("cannot read --ca-pem {}: {error}", path.display()))?,
        ),
        None => None,
    };
    let built = build_image(&params, pem.as_deref())?;
    std::fs::write(&params.out, &built.image)
        .map_err(|error| format!("cannot write {}: {error}", params.out.display()))?;
    Ok(provision_report(&built, &params.out))
}

/// Human-readable summary of a built image (token redacted).
#[must_use]
pub fn provision_report(built: &ProvisionedImage, out: &Path) -> String {
    let mut report = String::new();
    let data = &built.data;
    let _ = writeln!(report, "[provision] config partition image verified");
    let _ = writeln!(report, "  device:      {}", format_uuid(&data.device_id()));
    let _ = writeln!(report, "  backend:     {}", data.backend_url());
    let _ = writeln!(report, "  token:       {}", data.redacted_token());
    let _ = writeln!(
        report,
        "  apn:         {}",
        if data.apn().is_empty() {
            "network-assigned"
        } else {
            data.apn()
        }
    );
    match (data.is_https(), &built.ca) {
        (true, Some(meta)) => {
            let _ = writeln!(
                report,
                "  CA cert:     {meta} (synced to the modem on boot)"
            );
        }
        (true, None) => {
            let _ = writeln!(
                report,
                "  CA cert:     `{}` expected in the modem (no --ca-pem: not stored)",
                data.ca_cert_name()
            );
        }
        (false, _) => {
            let _ = writeln!(report, "  TLS:         none (plain HTTP: development only)");
        }
    }
    match &built.config {
        Some(config) => {
            let _ = writeln!(
                report,
                "  config:      {:?} (v{})",
                config.tracking_mode, config.config_version
            );
        }
        None => {
            let _ = writeln!(
                report,
                "  config:      defaults (the backend's config takes over)"
            );
        }
    }
    let _ = writeln!(
        report,
        "  image:       {} ({} B = the `config` partition at {:#x})",
        out.display(),
        built.image.len(),
        built.offset
    );
    let _ = writeln!(report, "flash it (the collar boots provisioned):");
    let _ = writeln!(
        report,
        "  espflash write-bin {:#x} {}",
        built.offset,
        out.display()
    );
    report
}

/// Re-checks provisioning against the modem driver's own rules, as the
/// board does before using it.
fn check_with_modem_rules(data: &ProvisioningData) -> Result<(), String> {
    let endpoint = HttpEndpoint {
        base_url: data.backend_url(),
        tls: if data.is_https() {
            TlsConfig::Tls12 {
                ca_cert_name: data.ca_cert_name(),
            }
        } else {
            TlsConfig::PlainHttp
        },
        bearer_token: Some(data.device_token()),
    };
    endpoint.validate().map_err(|error| match error {
        ModemError::InvalidArgument(field) => format!("the modem driver refuses the {field}"),
        _ => "the modem driver refuses the endpoint".to_owned(),
    })?;
    sim7080g::check_quoted_arg("apn", data.apn(), sim7080g::cellular::MAX_APN_LEN)
        .map_err(|_| "the modem driver refuses the apn".to_owned())
}

fn whole_image() -> std::ops::Range<u32> {
    0..u32::try_from(CONFIG_IMAGE_SIZE).unwrap_or(u32::MAX)
}

/// Everything a `config` partition image holds.
pub struct ImageContents {
    /// The runtime provisioning.
    pub provisioning: Option<ProvisioningData>,
    /// The CA certificate and its PEM, or why it cannot be read.
    pub ca: Result<Option<(CaCertMeta, Vec<u8>)>, StorageError>,
    /// The modem sync record.
    pub sync: Option<CaSyncState>,
    /// The stored configuration.
    pub config: Option<DeviceConfig>,
}

/// Reads an image through a fresh [`ConfigStore`].
///
/// # Errors
///
/// The image is not [`CONFIG_IMAGE_SIZE`] bytes, or a record other than
/// the certificate cannot be read.
pub fn read_image(image: &[u8]) -> Result<ImageContents, String> {
    if image.len() != CONFIG_IMAGE_SIZE {
        return Err(format!(
            "a config image is {CONFIG_IMAGE_SIZE} B, this one is {} B",
            image.len()
        ));
    }
    let mut flash = ConfigImage::new();
    flash.image_mut().copy_from_slice(image);
    let mut store = ConfigStore::new(flash, whole_image()).map_err(|error| error.to_string())?;
    block_on(async {
        let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
        let ca = store.load_ca_cert(&mut pem).await.map(|found| {
            found.map(|(meta, len)| (meta, pem.get(..len).unwrap_or_default().to_vec()))
        });
        Ok(ImageContents {
            provisioning: store.load_provisioning().await?,
            ca,
            sync: store.load_ca_sync().await?,
            config: store.load().await?,
        })
    })
    .map_err(|error: StorageError| error.to_string())
}

/// The `inspect-config` subcommand: the report for the image at `path`.
///
/// # Errors
///
/// The file cannot be read, or is not a readable `config` image.
pub fn inspect(path: &Path) -> Result<String, String> {
    let image =
        std::fs::read(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let contents = read_image(&image)?;
    let mut report = String::new();
    let _ = writeln!(
        report,
        "[inspect-config] {} ({} B)",
        path.display(),
        image.len()
    );
    match &contents.provisioning {
        Some(data) => {
            let _ = writeln!(report, "  provisioning: {data}");
        }
        None => {
            let _ = writeln!(
                report,
                "  provisioning: none (build-time fallback or bench mode)"
            );
        }
    }
    match &contents.ca {
        Ok(Some((meta, _))) => {
            let sync = match contents.sync {
                Some(sync) if sync.matches(meta) => "in the modem".to_owned(),
                Some(sync) => format!("modem holds {sync}: re-synced on boot"),
                None => "not yet in the modem: synced on boot".to_owned(),
            };
            let _ = writeln!(report, "  CA cert:      {meta}, SHA-256 verified ({sync})");
        }
        Ok(None) => {
            let _ = writeln!(report, "  CA cert:      none");
        }
        Err(error) => {
            let _ = writeln!(report, "  CA cert:      UNREADABLE ({error})");
        }
    }
    match &contents.config {
        Some(config) => {
            let _ = writeln!(
                report,
                "  config:       v{} {:?} for device {}",
                config.config_version,
                config.tracking_mode,
                config.device_uuid()
            );
        }
        None => {
            let _ = writeln!(report, "  config:       none (defaults)");
        }
    }
    Ok(report)
}

/// What [`sync_ca_cert`] did (mirrors the board's `ca_sync::CaSync`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaSync {
    /// Uploaded and recorded.
    Synced(CaCertMeta),
    /// The modem already holds it: no AT traffic.
    AlreadySynced(CaCertMeta),
    /// Nothing stored under that name.
    MissingInFlash,
    /// Stored under another name.
    OtherName(CaCertMeta),
    /// Unreadable in flash.
    Storage(StorageError),
    /// The upload failed.
    Modem(CaCertMeta, SessionError),
}

/// The board's pre-wake CA sync (`boards/.../src/ca_sync.rs`) on a
/// [`ConfigImage`]: uploads the stored certificate named `name` if the
/// modem does not hold this version, then records it.
pub async fn sync_ca_cert<T, C>(
    session: &ModemSession<'_, T, C>,
    store: &mut ConfigStore<ConfigImage>,
    name: &str,
) -> CaSync
where
    T: sim7080g::Transport,
    C: ModemControl,
{
    match store.ca_sync_status(name).await {
        Ok(CaSyncStatus::NeedsSync(_)) => {}
        Ok(CaSyncStatus::Synced(meta)) => return CaSync::AlreadySynced(meta),
        Ok(CaSyncStatus::NotStored) => return CaSync::MissingInFlash,
        Ok(CaSyncStatus::OtherName(meta)) => return CaSync::OtherName(meta),
        Err(error) => return CaSync::Storage(error),
    }
    let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
    let (meta, len) = match store.load_ca_cert(&mut pem).await {
        Ok(Some(found)) => found,
        Ok(None) => return CaSync::MissingInFlash,
        Err(error) => return CaSync::Storage(error),
    };
    let Some(pem) = pem.get(..len) else {
        return CaSync::Storage(StorageError::Internal);
    };
    if let Err(error) = session.provision_ca_cert(meta.name(), pem).await {
        return CaSync::Modem(meta, error);
    }
    match store.save_ca_sync(&CaSyncState::from_meta(&meta)).await {
        Ok(()) => CaSync::Synced(meta),
        Err(error) => CaSync::Storage(error),
    }
}
