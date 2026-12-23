//! Collar provisioning: runtime credentials in flash first, build-time
//! credentials as a fallback.
//!
//! # Precedence
//!
//! 1. **Flash** ([`ProvisioningSource::Flash`]): the `ProvisioningData`
//!    record in the `config` partition, written by the USB-Serial console
//!    (`storage::console`) or by flashing a `host-sim provision` image. It
//!    is re-checked against the modem driver's own rules
//!    (`HttpEndpoint::validate`, the APN quoting) before use.
//! 2. **Build time** ([`ProvisioningSource::BuildTimeFallback`]): the
//!    `INTERNET_OF_DOGS_*` variables of the build environment (`option_env!`),
//!    used only when flash holds no record, the record cannot be read, or it
//!    is unusable. Every failure is logged; none panics.
//! 3. Neither: bench mode, the radio stays off.
//!
//! | Variable                        | Required     | Meaning                                                      |
//! |---------------------------------|--------------|--------------------------------------------------------------|
//! | `INTERNET_OF_DOGS_DEVICE_ID`    | yes          | Device UUID returned by `POST /api/v1/devices`               |
//! | `INTERNET_OF_DOGS_DEVICE_TOKEN` | yes          | Its one-time `ptk_` bearer token (`ptk_` + 64 lowercase hex) |
//! | `INTERNET_OF_DOGS_BACKEND_URL`  | yes          | `https://host[:port]`, or `http://...` for development only  |
//! | `INTERNET_OF_DOGS_CA_CERT_NAME` | with `https` | CA certificate file in the modem (`/customer/`)              |
//! | `INTERNET_OF_DOGS_APN`          | no           | Access point name; unset or empty: network-assigned          |
//!
//! Empty variables count as unset. With none of the three required
//! variables set, the build has no fallback; with only some, or with a
//! malformed value, the fallback is [`Provisioning::Invalid`] naming the
//! first offending variable (never its value). Build-time values go through
//! the very same `ProvisioningData` validation as the console's.
//!
//! The token is never logged: [`RuntimeCredentials`] prints it as
//! `<redacted, 68 chars>` and `HttpEndpoint`'s `Debug` redacts it too. A
//! build-time token is part of the flashed image, and a runtime one sits in
//! the `config` partition, so the production fleet needs flash encryption
//! either way (see the README).

use core::fmt;

use embedded_storage_async::nor_flash::NorFlash;
use log::{error, info, warn};
use sim7080g::cellular::MAX_APN_LEN as MODEM_MAX_APN_LEN;
use sim7080g::{HttpEndpoint, ModemError, TlsConfig};
use storage::{ConfigStore, ProvisioningData, ProvisioningField};
use tracker_core::parse_uuid;

/// The build environment, read once at compile time.
const DEVICE_ID: Option<&str> = option_env!("INTERNET_OF_DOGS_DEVICE_ID");
const DEVICE_TOKEN: Option<&str> = option_env!("INTERNET_OF_DOGS_DEVICE_TOKEN");
const BACKEND_URL: Option<&str> = option_env!("INTERNET_OF_DOGS_BACKEND_URL");
const CA_CERT_NAME: Option<&str> = option_env!("INTERNET_OF_DOGS_CA_CERT_NAME");
const APN: Option<&str> = option_env!("INTERNET_OF_DOGS_APN");

// The stored limits are the modem driver's, so every provisioning record can
// be handed to the modem (the two crates do not depend on each other).
const _: () = {
    assert!(storage::MAX_BACKEND_URL_LEN == sim7080g::http::MAX_URL_LEN);
    assert!(storage::provisioning::MAX_APN_TEXT_LEN == MODEM_MAX_APN_LEN);
    assert!(storage::MAX_CA_CERT_NAME_LEN == sim7080g::http::MAX_CERT_NAME_LEN);
};

/// Where the credentials in use came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProvisioningSource {
    /// The `ProvisioningData` record in the `config` partition.
    Flash,
    /// The `INTERNET_OF_DOGS_*` build environment (no usable record in flash).
    BuildTimeFallback,
}

impl fmt::Display for ProvisioningSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Flash => "flash",
            Self::BuildTimeFallback => "build-time fallback",
        })
    }
}

/// What the collar runs with.
#[allow(
    clippy::large_enum_variant,
    reason = "one value per boot, and there is no heap to box the credentials into"
)]
pub enum Provisioning {
    /// No credentials anywhere: bench mode.
    Unprovisioned,
    /// No usable flash record, and the build-time credentials are incomplete
    /// or malformed: bench mode.
    Invalid(ProvisioningError),
    /// A complete, well-formed identity.
    Provisioned(RuntimeCredentials),
}

impl Provisioning {
    /// The credentials, if provisioned.
    pub const fn credentials(&self) -> Option<&RuntimeCredentials> {
        match self {
            Self::Provisioned(credentials) => Some(credentials),
            Self::Unprovisioned | Self::Invalid(_) => None,
        }
    }
}

/// A provisioning problem. Names the variable or field, never its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProvisioningError {
    /// A required build-time variable is unset.
    Missing(&'static str),
    /// A build-time variable breaks the `ProvisioningData` rules.
    Variable(&'static str, storage::ProvisioningError),
    /// The modem driver refuses the endpoint or APN (field name).
    Modem(&'static str),
}

impl fmt::Display for ProvisioningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(name) => write!(f, "{name} is not set"),
            Self::Variable(name, reason) => write!(f, "{name}: {reason}"),
            Self::Modem(field) => write!(f, "the modem driver refuses the {field}"),
        }
    }
}

/// A validated collar identity and backend, and where it came from.
///
/// Wraps the same [`ProvisioningData`] the console stores, so both sources
/// obey identical rules.
#[derive(Clone, Copy)]
pub struct RuntimeCredentials {
    data: ProvisioningData,
    source: ProvisioningSource,
}

impl RuntimeCredentials {
    /// Accepts `data` from `source` if the modem driver accepts its
    /// endpoint and APN too.
    ///
    /// # Errors
    ///
    /// [`ProvisioningError::Modem`] naming the refused field.
    pub fn new(
        data: ProvisioningData,
        source: ProvisioningSource,
    ) -> Result<Self, ProvisioningError> {
        let credentials = Self { data, source };
        credentials
            .endpoint()
            .validate()
            .map_err(|error| match error {
                ModemError::InvalidArgument(field) => ProvisioningError::Modem(field),
                _ => ProvisioningError::Modem("endpoint"),
            })?;
        let apn = credentials.apn();
        if apn.len() > MODEM_MAX_APN_LEN || !apn.bytes().all(is_apn_byte) {
            return Err(ProvisioningError::Modem("apn"));
        }
        Ok(credentials)
    }

    /// The device UUID (RFC 9562 byte order).
    pub const fn device_id(&self) -> [u8; 16] {
        self.data.device_id()
    }

    /// The access point name; empty means network-assigned.
    pub fn apn(&self) -> &str {
        self.data.apn()
    }

    /// Where the credentials came from (`bench-modem-test` logs it next to
    /// the APN it uses).
    #[cfg(feature = "bench-modem-test")]
    pub const fn source(&self) -> ProvisioningSource {
        self.source
    }

    /// The CA certificate file name the modem verifies the backend with
    /// (`None` for a plain `http://` development backend).
    pub fn ca_cert_name(&self) -> Option<&str> {
        Some(self.data.ca_cert_name()).filter(|_| self.data.is_https())
    }

    /// The backend URL, TLS settings and bearer token, borrowed from the
    /// record.
    pub fn endpoint(&self) -> HttpEndpoint<'_> {
        HttpEndpoint {
            base_url: self.data.backend_url(),
            tls: match self.ca_cert_name() {
                Some(ca_cert_name) => TlsConfig::Tls12 { ca_cert_name },
                None => TlsConfig::PlainHttp,
            },
            bearer_token: Some(self.data.device_token()),
        }
    }
}

impl fmt::Display for RuntimeCredentials {
    /// `ProvisioningData`'s one-line summary (token redacted) and the
    /// source.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [from {}]", self.data, self.source)
    }
}

/// Resolves the collar's provisioning: the flash record first (if the
/// config store is mounted), then the build-time credentials. Logs which
/// source won and why the flash record was not used; never panics.
pub async fn resolve<F: NorFlash>(store: Option<&mut ConfigStore<F>>) -> Provisioning {
    match store {
        Some(store) => match store.load_provisioning().await {
            Ok(Some(data)) => match RuntimeCredentials::new(data, ProvisioningSource::Flash) {
                Ok(credentials) => return Provisioning::Provisioned(credentials),
                Err(problem) => {
                    error!("provisioning in flash is unusable ({problem}); trying build time");
                }
            },
            Ok(None) => info!("provisioning: no record in flash; trying build time"),
            Err(error) => {
                error!("provisioning record in flash unreadable ({error}); trying build time");
            }
        },
        None => warn!("provisioning: config store not mounted; trying build time"),
    }
    build_time()
}

/// The build-time credentials alone.
pub fn build_time() -> Provisioning {
    let (id, token, url) = (set(DEVICE_ID), set(DEVICE_TOKEN), set(BACKEND_URL));
    if id.is_none() && token.is_none() && url.is_none() {
        return Provisioning::Unprovisioned;
    }
    match build_time_credentials(id, token, url) {
        Ok(credentials) => Provisioning::Provisioned(credentials),
        Err(error) => Provisioning::Invalid(error),
    }
}

/// An empty variable counts as unset.
fn set(value: Option<&'static str>) -> Option<&'static str> {
    value.filter(|value| !value.is_empty())
}

fn build_time_credentials(
    id: Option<&'static str>,
    token: Option<&'static str>,
    url: Option<&'static str>,
) -> Result<RuntimeCredentials, ProvisioningError> {
    let id = id.ok_or(ProvisioningError::Missing("INTERNET_OF_DOGS_DEVICE_ID"))?;
    let token = token.ok_or(ProvisioningError::Missing("INTERNET_OF_DOGS_DEVICE_TOKEN"))?;
    let url = url.ok_or(ProvisioningError::Missing("INTERNET_OF_DOGS_BACKEND_URL"))?;
    let device_id = parse_uuid(id).unwrap_or([0; 16]);
    let ca_cert_name = set(CA_CERT_NAME).unwrap_or("");
    let data = ProvisioningData::new(device_id, token, url, APN.unwrap_or(""), ca_cert_name)
        .map_err(|reason| {
            let variable = match field(reason) {
                ProvisioningField::DeviceId => "INTERNET_OF_DOGS_DEVICE_ID",
                ProvisioningField::DeviceToken => "INTERNET_OF_DOGS_DEVICE_TOKEN",
                ProvisioningField::BackendUrl => "INTERNET_OF_DOGS_BACKEND_URL",
                ProvisioningField::Apn => "INTERNET_OF_DOGS_APN",
                ProvisioningField::CaCertName => "INTERNET_OF_DOGS_CA_CERT_NAME",
            };
            match reason {
                storage::ProvisioningError::Missing(_) => ProvisioningError::Missing(variable),
                _ => ProvisioningError::Variable(variable, reason),
            }
        })?;
    RuntimeCredentials::new(data, ProvisioningSource::BuildTimeFallback)
}

/// The field a [`storage::ProvisioningError`] is about.
const fn field(error: storage::ProvisioningError) -> ProvisioningField {
    match error {
        storage::ProvisioningError::Missing(field)
        | storage::ProvisioningError::Invalid(field)
        | storage::ProvisioningError::TokenLike(field) => field,
    }
}

/// Printable ASCII other than space, `"` and `\` (the modem's quoting).
const fn is_apn_byte(byte: u8) -> bool {
    byte.is_ascii_graphic() && byte != b'"' && byte != b'\\'
}
