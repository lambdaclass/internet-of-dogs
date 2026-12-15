//! Build-time provisioning.
//!
//! The collar's identity and backend are baked in at compile time from the
//! **build environment** (`option_env!`), never from source. Nothing in the
//! repository holds a credential, and a build without these variables is a
//! safe, unprovisioned bench image.
//!
//! | Variable                   | Required     | Meaning                                                         |
//! |----------------------------|--------------|-----------------------------------------------------------------|
//! | `PET_TRACKER_DEVICE_ID`    | yes          | Device UUID returned by `POST /api/v1/devices`                  |
//! | `PET_TRACKER_DEVICE_TOKEN` | yes          | Its one-time `ptk_` bearer token (`ptk_` + 64 lowercase hex)    |
//! | `PET_TRACKER_BACKEND_URL`  | yes          | `https://host[:port]`, or `http://...` for development only    |
//! | `PET_TRACKER_CA_CERT_NAME` | with `https` | CA certificate file already stored in the modem (`/customer/`)  |
//! | `PET_TRACKER_APN`          | no           | Access point name; unset or empty: network-assigned             |
//!
//! Empty values count as unset. With none of the three required variables
//! set, [`load`] returns [`Provisioning::Unprovisioned`]; with only some,
//! or with a malformed value, [`Provisioning::Invalid`] naming the first
//! offending variable. Either way the firmware stays in bench mode and never
//! powers the radio.
//!
//! The token is never logged: [`Credentials`] prints it as
//! `<redacted, N chars>` and `HttpEndpoint`'s `Debug` redacts it too. It is,
//! however, part of the flashed image, so a provisioned image is a secret
//! and the production fleet needs flash encryption (see the README).

use core::fmt;

use sim7080g::cellular::MAX_APN_LEN;
use sim7080g::{HttpEndpoint, ModemError, TlsConfig};
use tracker_core::parse_uuid;

/// The build environment, read once at compile time.
const DEVICE_ID: Option<&str> = option_env!("PET_TRACKER_DEVICE_ID");
const DEVICE_TOKEN: Option<&str> = option_env!("PET_TRACKER_DEVICE_TOKEN");
const BACKEND_URL: Option<&str> = option_env!("PET_TRACKER_BACKEND_URL");
const CA_CERT_NAME: Option<&str> = option_env!("PET_TRACKER_CA_CERT_NAME");
const APN: Option<&str> = option_env!("PET_TRACKER_APN");

/// What the image was built with.
pub enum Provisioning {
    /// No credentials: bench mode.
    Unprovisioned,
    /// Credentials were given but are incomplete or malformed: bench mode.
    Invalid(ProvisioningError),
    /// A complete, well-formed identity.
    Provisioned(Credentials),
}

/// A provisioning problem. Names the variable, never its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProvisioningError {
    /// A required variable is unset.
    Missing(&'static str),
    /// `PET_TRACKER_DEVICE_ID` is not a canonical, non-nil UUID.
    DeviceId,
    /// `PET_TRACKER_DEVICE_TOKEN` is not `ptk_` + 64 lowercase hex.
    Token,
    /// `PET_TRACKER_APN` has spaces, quotes, non-ASCII or is too long.
    Apn,
    /// The endpoint failed `HttpEndpoint::validate` (field name).
    Endpoint(&'static str),
}

impl fmt::Display for ProvisioningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(name) => write!(f, "{name} is not set"),
            Self::DeviceId => f.write_str("PET_TRACKER_DEVICE_ID is not a canonical UUID"),
            Self::Token => f.write_str("PET_TRACKER_DEVICE_TOKEN is not `ptk_` + 64 hex digits"),
            Self::Apn => f.write_str("PET_TRACKER_APN is not a valid APN"),
            Self::Endpoint(field) => write!(f, "backend endpoint: invalid {field}"),
        }
    }
}

/// A provisioned collar's identity and backend.
pub struct Credentials {
    /// Device UUID (RFC 9562 byte order).
    pub device_id: [u8; 16],
    /// Backend URL, TLS settings and bearer token.
    pub endpoint: HttpEndpoint<'static>,
    /// Access point name (empty: network-assigned).
    pub apn: &'static str,
}

impl fmt::Display for Credentials {
    /// Never prints the bearer token.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "device {}, backend {} ",
            tracker_core::format_uuid(&self.device_id),
            self.endpoint.base_url
        )?;
        match self.endpoint.tls {
            TlsConfig::Tls12 { ca_cert_name } => write!(f, "(TLS 1.2, CA {ca_cert_name})")?,
            TlsConfig::PlainHttp => f.write_str("(plain HTTP: development only)")?,
        }
        if self.apn.is_empty() {
            f.write_str(", APN network-assigned")?;
        } else {
            write!(f, ", APN {}", self.apn)?;
        }
        write!(
            f,
            ", token <redacted, {} chars>",
            self.endpoint.bearer_token.map_or(0, str::len)
        )
    }
}

/// The image's provisioning.
pub fn load() -> Provisioning {
    let (id, token, url) = (set(DEVICE_ID), set(DEVICE_TOKEN), set(BACKEND_URL));
    if id.is_none() && token.is_none() && url.is_none() {
        return Provisioning::Unprovisioned;
    }
    match credentials(id, token, url) {
        Ok(credentials) => Provisioning::Provisioned(credentials),
        Err(error) => Provisioning::Invalid(error),
    }
}

/// An empty variable counts as unset.
fn set(value: Option<&'static str>) -> Option<&'static str> {
    value.filter(|value| !value.is_empty())
}

fn credentials(
    id: Option<&'static str>,
    token: Option<&'static str>,
    url: Option<&'static str>,
) -> Result<Credentials, ProvisioningError> {
    let id = id.ok_or(ProvisioningError::Missing("PET_TRACKER_DEVICE_ID"))?;
    let token = token.ok_or(ProvisioningError::Missing("PET_TRACKER_DEVICE_TOKEN"))?;
    let base_url = url.ok_or(ProvisioningError::Missing("PET_TRACKER_BACKEND_URL"))?;

    let device_id = parse_uuid(id)
        .filter(|uuid| *uuid != [0; 16])
        .ok_or(ProvisioningError::DeviceId)?;
    if !is_device_token(token) {
        return Err(ProvisioningError::Token);
    }
    let tls = if base_url.starts_with("https://") {
        TlsConfig::Tls12 {
            ca_cert_name: set(CA_CERT_NAME)
                .ok_or(ProvisioningError::Missing("PET_TRACKER_CA_CERT_NAME"))?,
        }
    } else {
        TlsConfig::PlainHttp
    };
    let endpoint = HttpEndpoint {
        base_url,
        tls,
        bearer_token: Some(token),
    };
    endpoint.validate().map_err(|error| match error {
        ModemError::InvalidArgument(field) => ProvisioningError::Endpoint(field),
        _ => ProvisioningError::Endpoint("endpoint"),
    })?;

    let apn = APN.unwrap_or("");
    if apn.len() > MAX_APN_LEN || !apn.bytes().all(is_apn_byte) {
        return Err(ProvisioningError::Apn);
    }
    Ok(Credentials {
        device_id,
        endpoint,
        apn,
    })
}

/// The backend's token format: `ptk_` + 64 lowercase hex digits.
fn is_device_token(token: &str) -> bool {
    token.strip_prefix("ptk_").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// Printable ASCII other than space, `"` and `\` (the modem's quoting).
const fn is_apn_byte(byte: u8) -> bool {
    byte.is_ascii_graphic() && byte != b'"' && byte != b'\\'
}
