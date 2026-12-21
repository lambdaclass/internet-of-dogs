//! Typed calls to the internet-of-dogs backend REST API
//! (`backend/lib/internet_of_dogs_web/router.ex`) over [`HttpClient`].
//!
//! Every `/api/v1/devices/*` route needs an owner session. Owners sign in
//! with Google or Apple in production; host-sim uses the development
//! sign-in instead, `POST /api/v1/auth/dev-session`, which only exists
//! while the API runs with `DEV_AUTH_ENABLED=true` (refused with
//! `APP_ENV=production`). Sign in as a throwaway owner with
//! [`BackendApi::create_ephemeral_owner`] (or
//! [`BackendApi::create_dev_session`] and
//! [`BackendApi::with_session_token`]) and the client sends
//! `Authorization: Bearer pts_...` on those routes. The collar upload
//! ([`BackendApi::post_batch`]) is authenticated by the collar's own
//! [`DeviceToken`] instead, never by the owner session.
//!
//! Both tokens are secret: [`DeviceToken`] and [`SessionToken`] never print
//! them, and error bodies are redacted ([`redact_tokens`]).

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::http_client::{HttpClient, HttpError, HttpResponse};

/// A device bearer token (`ptk_` + 64 hex digits). `Debug` and `Display`
/// redact it.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceToken(String);

impl DeviceToken {
    /// Wraps a token.
    #[must_use]
    pub const fn new(token: String) -> Self {
        Self(token)
    }

    /// The secret, for the `Authorization` header only.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// `ptk_` followed by 64 lowercase hex digits.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        is_prefixed_hex64(&self.0, "ptk_")
    }
}

impl fmt::Debug for DeviceToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceToken(<redacted>)")
    }
}

impl fmt::Display for DeviceToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ptk_<redacted, {} chars>", self.0.len())
    }
}

/// An owner session token (`pts_` + 64 hex digits), from
/// `POST /api/v1/auth/dev-session` (or a Google or Apple sign-in, through
/// the `pt_session` cookie). `Debug` and `Display` redact it.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionToken(String);

impl SessionToken {
    /// Wraps a token.
    #[must_use]
    pub const fn new(token: String) -> Self {
        Self(token)
    }

    /// The secret, for the `Authorization` header only.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// `pts_` followed by 64 lowercase hex digits.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        is_prefixed_hex64(&self.0, "pts_")
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionToken(<redacted>)")
    }
}

impl fmt::Display for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "pts_<redacted, {} chars>", self.0.len())
    }
}

/// `token` is `prefix` followed by exactly 64 lowercase hex digits.
fn is_prefixed_hex64(token: &str, prefix: &str) -> bool {
    token.strip_prefix(prefix).is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// `text` with the secret part of every `pts_` / `ptk_` token replaced by
/// `<redacted>`, so a response body quoted in an error never leaks one.
#[must_use]
pub fn redact_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let next = ["pts_", "ptk_"]
            .iter()
            .filter_map(|prefix| rest.find(prefix).map(|at| at + prefix.len()))
            .min();
        let Some(end) = next else {
            out.push_str(rest);
            return out;
        };
        out.push_str(rest.get(..end).unwrap_or_default());
        let after = rest.get(end..).unwrap_or_default();
        let secret = after.bytes().take_while(u8::is_ascii_alphanumeric).count();
        if secret > 0 {
            out.push_str("<redacted>");
        }
        rest = after.get(secret..).unwrap_or_default();
    }
}

/// A failed API call: transport, or an unexpected status or body.
#[derive(Debug)]
pub enum ApiError {
    /// No HTTP status.
    Http(HttpError),
    /// A status other than the expected one.
    Status {
        /// The call.
        call: &'static str,
        /// The status received.
        status: u16,
        /// The body received, tokens redacted ([`redact_tokens`]).
        body: String,
    },
    /// The body is not the expected JSON.
    Body {
        /// The call.
        call: &'static str,
        /// What is missing or wrong.
        detail: String,
    },
    /// `POST /api/v1/auth/dev-session` answered `404`: the backend runs
    /// without `DEV_AUTH_ENABLED=true` (or with `APP_ENV=production`), so
    /// development sign-in, and with it every owner route host-sim needs,
    /// is unavailable.
    DevAuthDisabled {
        /// The call.
        call: &'static str,
    },
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(error) => write!(f, "{error}"),
            Self::Status { call, status, body } => {
                write!(f, "{call}: unexpected HTTP {status}: {body}")
            }
            Self::Body { call, detail } => write!(f, "{call}: unexpected body: {detail}"),
            Self::DevAuthDisabled { call } => write!(
                f,
                "{call}: HTTP 404: development sign-in is disabled on this backend; \
                 start the API with DEV_AUTH_ENABLED=true (never with APP_ENV=production), \
                 e.g. `DEV_AUTH_ENABLED=true docker compose -f backend/docker-compose.yml up -d`"
            ),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<HttpError> for ApiError {
    fn from(error: HttpError) -> Self {
        Self::Http(error)
    }
}

/// A device created by `POST /api/v1/devices`.
#[derive(Clone, Debug)]
pub struct CreatedDevice {
    /// Device UUID (lower case).
    pub id: String,
    /// One-time bearer token.
    pub token: DeviceToken,
    /// The device configuration the backend starts with.
    pub config: Value,
}

/// One stored telemetry row (`GET .../history`).
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryPoint {
    /// `recorded_at`, Unix seconds.
    pub recorded_at: u32,
    /// Latitude, degrees.
    pub latitude: f64,
    /// Longitude, degrees.
    pub longitude: f64,
    /// Battery percentage, if reported.
    pub battery_pct: Option<u8>,
}

/// One alert (`GET .../alerts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlertRecord {
    /// `exited_safe_zone`, `entered_safe_zone`, `low_battery` or
    /// `critical_battery`.
    pub alert_type: String,
    /// `recorded_at` of the point that raised it, Unix seconds.
    pub recorded_at: u32,
    /// Human-readable message.
    pub message: String,
}

/// Which credential a call presents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Auth {
    /// None (`/health`, `/api/v1/auth/dev-session`).
    Public,
    /// The owner session, when the client has one (`/api/v1/devices/*`).
    Owner,
}

/// Process-wide serial of [`BackendApi::create_ephemeral_owner`] calls,
/// so two sign-ins in the same nanosecond still get distinct emails.
static EPHEMERAL_OWNERS: AtomicU64 = AtomicU64::new(0);

/// Longest label kept in an ephemeral owner's email and display name.
const MAX_OWNER_LABEL_CHARS: usize = 24;

/// The backend API, optionally acting as one owner (see the module docs).
#[derive(Clone, Debug)]
pub struct BackendApi {
    client: HttpClient,
    session_token: Option<SessionToken>,
}

impl BackendApi {
    /// An API client for `base_url` (`http://host[:port]`), without an
    /// owner session.
    ///
    /// # Errors
    ///
    /// [`HttpError::InvalidUrl`].
    pub fn new(base_url: &str) -> Result<Self, HttpError> {
        Ok(Self {
            client: HttpClient::new(base_url)?,
            session_token: None,
        })
    }

    /// The normalised base URL.
    #[must_use]
    pub fn base_url(&self) -> String {
        self.client.base_url()
    }

    /// The same client, acting as the owner of `token` on every
    /// `/api/v1/devices/*` call.
    #[must_use]
    pub fn with_session_token(&self, token: SessionToken) -> Self {
        Self {
            client: self.client.clone(),
            session_token: Some(token),
        }
    }

    /// The owner session this client presents, if any.
    #[must_use]
    pub const fn session_token(&self) -> Option<&SessionToken> {
        self.session_token.as_ref()
    }

    fn call(
        &self,
        call: &'static str,
        auth: Auth,
        method: &str,
        path: &str,
        body: Option<&Value>,
        expected: u16,
    ) -> Result<Value, ApiError> {
        let body = body.map(Value::to_string);
        let authorization = match (auth, &self.session_token) {
            (Auth::Owner, Some(token)) => Some(format!("Bearer {}", token.expose())),
            (Auth::Owner, None) | (Auth::Public, _) => None,
        };
        let headers: Vec<(&str, &str)> = authorization
            .as_deref()
            .map(|value| vec![("Authorization", value)])
            .unwrap_or_default();
        let response =
            self.client
                .request(method, path, &headers, body.as_deref().map(str::as_bytes))?;
        if response.status != expected {
            return Err(ApiError::Status {
                call,
                status: response.status,
                body: redact_tokens(&response.text()),
            });
        }
        serde_json::from_slice(&response.body).map_err(|error| ApiError::Body {
            call,
            detail: error.to_string(),
        })
    }

    /// `GET /health`: `200 {"status":"ok",...}`.
    ///
    /// # Errors
    ///
    /// The backend is down or degraded.
    pub fn health(&self) -> Result<Value, ApiError> {
        let value = self.call("GET /health", Auth::Public, "GET", "/health", None, 200)?;
        if value.get("status").and_then(Value::as_str) == Some("ok") {
            Ok(value)
        } else {
            Err(ApiError::Body {
                call: "GET /health",
                detail: value.to_string(),
            })
        }
    }

    /// `POST /api/v1/auth/dev-session`: signs in as the owner with `email`
    /// and returns a fresh session token (the backend also sets it as a
    /// cookie, ignored here). The first sign-in creates a passwordless
    /// owner (with `display_name`, or the email's local part when `None`);
    /// later ones keep that account as it is and only start a new session.
    /// The backend never lets the caller choose a role.
    ///
    /// # Errors
    ///
    /// [`ApiError::DevAuthDisabled`] when the backend answers `404` (it
    /// runs without `DEV_AUTH_ENABLED=true`); anything else but `200` with
    /// a well-formed `session_token` (`400` for an invalid email or display
    /// name).
    pub fn create_dev_session(
        &self,
        email: &str,
        display_name: Option<&str>,
    ) -> Result<SessionToken, ApiError> {
        const CALL: &str = "POST /api/v1/auth/dev-session";
        let body = display_name.map_or_else(
            || json!({ "email": email }),
            |display_name| json!({ "email": email, "display_name": display_name }),
        );
        let value = self
            .call(
                CALL,
                Auth::Public,
                "POST",
                "/api/v1/auth/dev-session",
                Some(&body),
                200,
            )
            .map_err(|error| match error {
                ApiError::Status { status: 404, .. } => ApiError::DevAuthDisabled { call: CALL },
                other => other,
            })?;
        let token = value
            .get("session_token")
            .and_then(Value::as_str)
            .map(|token| SessionToken::new(token.to_owned()))
            .ok_or_else(|| ApiError::Body {
                call: CALL,
                detail: "missing `session_token`".to_owned(),
            })?;
        if token.is_well_formed() {
            Ok(token)
        } else {
            Err(ApiError::Body {
                call: CALL,
                detail: format!("session_token is not pts_ + 64 lowercase hex ({token})"),
            })
        }
    }

    /// Signs in as a new throwaway owner (unique `@example.test` email,
    /// display name `host-sim <label>`) with
    /// [`BackendApi::create_dev_session`] and returns this client acting as
    /// that owner. Emails combine the process id, the wall clock and a
    /// process-wide serial, so concurrent and back-to-back calls always
    /// create distinct accounts (never another run's existing one).
    ///
    /// # Errors
    ///
    /// See [`BackendApi::create_dev_session`].
    pub fn create_ephemeral_owner(&self, label: &str) -> Result<Self, ApiError> {
        let serial = EPHEMERAL_OWNERS.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let mut label: String = label
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .take(MAX_OWNER_LABEL_CHARS)
            .collect::<String>()
            .to_ascii_lowercase();
        if label.is_empty() {
            label.push_str("owner");
        }
        let email = format!(
            "host-sim-{label}-{}-{nanos:x}-{serial}@example.test",
            std::process::id()
        );
        let token = self.create_dev_session(&email, Some(&format!("host-sim {label}")))?;
        Ok(self.with_session_token(token))
    }

    /// This client if it already has an owner session, otherwise
    /// [`BackendApi::create_ephemeral_owner`] with `label`.
    ///
    /// # Errors
    ///
    /// See [`BackendApi::create_dev_session`].
    pub fn ensure_owner_session(&self, label: &str) -> Result<Self, ApiError> {
        if self.session_token.is_some() {
            Ok(self.clone())
        } else {
            self.create_ephemeral_owner(label)
        }
    }

    /// `POST /api/v1/devices`, owned by this client's owner.
    ///
    /// # Errors
    ///
    /// Anything but `201` with an `id` and a `device_token` (`401` without
    /// an owner session).
    pub fn create_device(&self, name: &str, hardware_id: &str) -> Result<CreatedDevice, ApiError> {
        const CALL: &str = "POST /api/v1/devices";
        let value = self.call(
            CALL,
            Auth::Owner,
            "POST",
            "/api/v1/devices",
            Some(&json!({ "name": name, "hardware_id": hardware_id })),
            201,
        )?;
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| ApiError::Body {
                    call: CALL,
                    detail: format!("missing `{key}`"),
                })
        };
        Ok(CreatedDevice {
            id: text("id")?,
            token: DeviceToken::new(text("device_token")?),
            config: value.get("config").cloned().unwrap_or(Value::Null),
        })
    }

    /// `POST /api/v1/devices/:id/safe-zones` (a circle).
    ///
    /// # Errors
    ///
    /// Anything but `201`.
    pub fn create_safe_zone(
        &self,
        device_id: &str,
        name: &str,
        center: (f64, f64),
        radius_m: f64,
    ) -> Result<Value, ApiError> {
        self.call(
            "POST /api/v1/devices/:id/safe-zones",
            Auth::Owner,
            "POST",
            &format!("/api/v1/devices/{device_id}/safe-zones"),
            Some(&json!({
                "name": name,
                "center_lat": center.0,
                "center_lng": center.1,
                "radius_m": radius_m,
            })),
            201,
        )
    }

    /// `PATCH /api/v1/devices/:id/config`; returns the new configuration.
    ///
    /// # Errors
    ///
    /// Anything but `200`.
    pub fn patch_config(&self, device_id: &str, patch: &Value) -> Result<Value, ApiError> {
        self.call(
            "PATCH /api/v1/devices/:id/config",
            Auth::Owner,
            "PATCH",
            &format!("/api/v1/devices/{device_id}/config"),
            Some(patch),
            200,
        )
    }

    /// `GET /api/v1/devices/:id/config`: the current configuration.
    ///
    /// # Errors
    ///
    /// Anything but `200`.
    pub fn get_config(&self, device_id: &str) -> Result<Value, ApiError> {
        self.call(
            "GET /api/v1/devices/:id/config",
            Auth::Owner,
            "GET",
            &format!("/api/v1/devices/{device_id}/config"),
            None,
            200,
        )
    }

    /// `POST /api/v1/devices/:id/rotate-token`; returns the new token.
    ///
    /// # Errors
    ///
    /// Anything but `200` with a `device_token`.
    pub fn rotate_token(&self, device_id: &str) -> Result<DeviceToken, ApiError> {
        const CALL: &str = "POST /api/v1/devices/:id/rotate-token";
        let value = self.call(
            CALL,
            Auth::Owner,
            "POST",
            &format!("/api/v1/devices/{device_id}/rotate-token"),
            None,
            200,
        )?;
        value
            .get("device_token")
            .and_then(Value::as_str)
            .map(|token| DeviceToken::new(token.to_owned()))
            .ok_or_else(|| ApiError::Body {
                call: CALL,
                detail: "missing `device_token`".to_owned(),
            })
    }

    /// `POST /api/v1/telemetry/batch` with the collar's
    /// `Authorization: Bearer ptk_...` (never the owner session). Returns
    /// the raw response, whatever its status.
    ///
    /// # Errors
    ///
    /// No status was obtained.
    pub fn post_batch(&self, token: &DeviceToken, body: &[u8]) -> Result<HttpResponse, HttpError> {
        let authorization = format!("Bearer {}", token.expose());
        self.client.request(
            "POST",
            "/api/v1/telemetry/batch",
            &[("Authorization", &authorization)],
            Some(body),
        )
    }

    /// `GET /api/v1/devices/:id/history?limit=5000`, oldest first.
    ///
    /// # Errors
    ///
    /// Anything but `200` with well-formed points.
    pub fn history(&self, device_id: &str) -> Result<Vec<HistoryPoint>, ApiError> {
        const CALL: &str = "GET /api/v1/devices/:id/history";
        let value = self.call(
            CALL,
            Auth::Owner,
            "GET",
            &format!("/api/v1/devices/{device_id}/history?limit=5000"),
            None,
            200,
        )?;
        let bad = |detail: &str| ApiError::Body {
            call: CALL,
            detail: detail.to_owned(),
        };
        let points = value
            .get("points")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("missing `points`"))?;
        points
            .iter()
            .map(|point| {
                Ok(HistoryPoint {
                    recorded_at: point
                        .get("recorded_at")
                        .and_then(Value::as_str)
                        .and_then(parse_rfc3339)
                        .ok_or_else(|| bad("bad `recorded_at`"))?,
                    latitude: point
                        .get("latitude")
                        .and_then(Value::as_f64)
                        .ok_or_else(|| bad("bad `latitude`"))?,
                    longitude: point
                        .get("longitude")
                        .and_then(Value::as_f64)
                        .ok_or_else(|| bad("bad `longitude`"))?,
                    battery_pct: point
                        .get("battery_pct")
                        .and_then(Value::as_u64)
                        .and_then(|pct| u8::try_from(pct).ok()),
                })
            })
            .collect()
    }

    /// `GET /api/v1/devices/:id/alerts?limit=500`.
    ///
    /// # Errors
    ///
    /// Anything but `200` with well-formed alerts.
    pub fn alerts(&self, device_id: &str) -> Result<Vec<AlertRecord>, ApiError> {
        const CALL: &str = "GET /api/v1/devices/:id/alerts";
        let value = self.call(
            CALL,
            Auth::Owner,
            "GET",
            &format!("/api/v1/devices/{device_id}/alerts?limit=500"),
            None,
            200,
        )?;
        let bad = |detail: &str| ApiError::Body {
            call: CALL,
            detail: detail.to_owned(),
        };
        value
            .get("alerts")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("missing `alerts`"))?
            .iter()
            .map(|alert| {
                Ok(AlertRecord {
                    alert_type: alert
                        .get("alert_type")
                        .and_then(Value::as_str)
                        .ok_or_else(|| bad("missing `alert_type`"))?
                        .to_owned(),
                    recorded_at: alert
                        .get("recorded_at")
                        .and_then(Value::as_str)
                        .and_then(parse_rfc3339)
                        .ok_or_else(|| bad("bad `recorded_at`"))?,
                    message: alert
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                })
            })
            .collect()
    }
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.fff]Z` (UTC) into Unix seconds; the
/// fraction is truncated.
#[must_use]
pub fn parse_rfc3339(text: &str) -> Option<u32> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    let time = time.split('.').next()?;
    let mut time_parts = time.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts.next()?.parse().ok()?;
    if date_parts.next().is_some()
        || time_parts.next().is_some()
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    u32::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).ok()
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
#[must_use]
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_redacted() {
        let token = DeviceToken::new(format!("ptk_{}", "a1".repeat(32)));
        assert!(token.is_well_formed());
        let rendered = format!("{token} {token:?}");
        assert!(!rendered.contains("a1a1"), "{rendered}");
        assert!(!DeviceToken::new("ptk_xyz".to_owned()).is_well_formed());
    }

    #[test]
    fn session_tokens_are_redacted_and_validated() {
        let secret = "0123456789abcdef".repeat(4);
        let token = SessionToken::new(format!("pts_{secret}"));
        assert!(token.is_well_formed());
        assert_eq!(token.expose(), format!("pts_{secret}"));
        let rendered = format!("{token} {token:?}");
        assert!(!rendered.contains(&secret), "{rendered}");
        assert!(!rendered.contains("0123"), "{rendered}");
        assert_eq!(
            rendered,
            "pts_<redacted, 68 chars> SessionToken(<redacted>)"
        );
        // An API client carrying it does not print it either.
        let api = BackendApi::new("http://127.0.0.1:9")
            .unwrap()
            .with_session_token(token.clone());
        assert_eq!(api.session_token(), Some(&token));
        assert!(!format!("{api:?}").contains("0123"));
        for bad in [
            String::new(),
            "pts_".to_owned(),
            format!("ptk_{secret}"),
            format!("pts_{}", secret.to_uppercase()),
            format!("pts_{}", &secret[..63]),
            format!("pts_{secret}0"),
            format!("pts_{}g", &secret[..63]),
            format!(" pts_{secret}"),
        ] {
            assert!(!SessionToken::new(bad.clone()).is_well_formed(), "{bad:?}");
        }
    }

    #[test]
    fn error_bodies_redact_tokens() {
        let pts = format!("pts_{}", "ab".repeat(32));
        let ptk = format!("ptk_{}", "cd".repeat(32));
        let body = format!(r#"{{"session_token":"{pts}","device_token":"{ptk}","x":"pts_"}}"#);
        assert_eq!(
            redact_tokens(&body),
            r#"{"session_token":"pts_<redacted>","device_token":"ptk_<redacted>","x":"pts_"}"#
        );
        assert_eq!(redact_tokens("no tokens here"), "no tokens here");
        assert_eq!(
            redact_tokens("ptk_1 and pts_2"),
            "ptk_<redacted> and pts_<redacted>"
        );
    }

    #[test]
    fn rfc3339_parsing() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2026-12-14T14:30:00Z"), Some(1_797_258_600));
        assert_eq!(
            parse_rfc3339("2026-12-14T14:30:00.123456Z"),
            Some(1_797_258_600)
        );
        assert_eq!(parse_rfc3339("2000-02-29T12:00:00Z"), Some(951_825_600));
        for bad in [
            "",
            "2026-12-14",
            "2026-12-14T14:30:00",
            "2026-13-01T00:00:00Z",
            "x-1-1T0:0:0Z",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }
}
