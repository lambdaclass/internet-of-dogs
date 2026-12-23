//! Typed calls to the internet-of-dogs backend REST API
//! (`backend/lib/internet_of_dogs_web/router.ex`) over a plain-HTTP
//! [`ureq::Agent`].
//!
//! The agent opens one connection per request, follows no redirect, reads no
//! proxy setting from the environment and returns every status as a response,
//! so callers see exactly what the backend answered. Response bodies are
//! deserialized strictly: a missing or mistyped field is an
//! [`ApiError::Body`], never a default.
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
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use sim7080g::civil::days_from_civil;
use tracker_core::TrackingMode;
use ureq::http::{Request, Uri, header};

/// Wall clock, as the time since the Unix epoch.
pub(crate) fn unix_now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the wall clock is set after 1970")
}

/// Why a request got no HTTP status.
#[derive(Debug)]
pub enum HttpError {
    /// The base URL is not `http://host[:port]`.
    InvalidUrl(String),
    /// Connecting, writing or reading failed, or the response is not valid
    /// HTTP.
    Transport(ureq::Error),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(url) => {
                write!(f, "invalid base URL {url:?} (expected http://host[:port])")
            }
            Self::Transport(ureq::Error::Io(error)) => write!(f, "I/O error: {error}"),
            Self::Transport(error) => write!(f, "HTTP error: {error}"),
        }
    }
}

impl std::error::Error for HttpError {}

impl From<ureq::Error> for HttpError {
    fn from(error: ureq::Error) -> Self {
        Self::Transport(error)
    }
}

/// A complete response, whatever its status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    /// Status code.
    pub status: u16,
    /// The body.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The body as (lossy) UTF-8 text.
    #[must_use]
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The body as JSON; `call` names the request in the error.
    fn json<T: DeserializeOwned>(&self, call: &'static str) -> Result<T, ApiError> {
        serde_json::from_slice(&self.body).map_err(|error| ApiError::Body {
            call,
            detail: redact_tokens(&error.to_string()),
        })
    }
}

/// The agent every request goes through (see the module docs).
pub(crate) fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_idle_connections(0)
        // `HTTP_PROXY` and friends must not divert calls to localhost.
        .proxy(None)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_per_read(Some(Duration::from_secs(15)))
        .timeout_per_write(Some(Duration::from_secs(15)))
        .user_agent("internet-of-dogs-host-sim")
        .accept("application/json")
        .build()
        .into()
}

/// `http://host:port` for `http://host[:port][/]`, `None` for anything else.
fn normalize_base_url(base_url: &str) -> Option<String> {
    let uri: Uri = base_url.parse().ok()?;
    let host = uri.host().filter(|host| !host.is_empty())?;
    let authority = format!("{host}:{}", uri.port_u16().unwrap_or(80));
    // Rejects user info and ports that are not a `u16`.
    let given = uri.authority()?.as_str();
    let plain = uri.scheme_str() == Some("http")
        && uri.path() == "/"
        && uri.query().is_none()
        && (given == host || given == authority);
    plain.then(|| format!("http://{authority}"))
}

/// A device bearer token (`ptk_` + 64 hex digits). `Debug` and `Display`
/// redact it.
#[derive(Clone, PartialEq, Eq, Deserialize)]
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
#[derive(Clone, PartialEq, Eq, Deserialize)]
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
        let (seen, after) = rest.split_at(end);
        out.push_str(seen);
        let secret = after.bytes().take_while(u8::is_ascii_alphanumeric).count();
        if secret > 0 {
            out.push_str("<redacted>");
        }
        rest = &after[secret..];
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

/// The wire names of [`TrackingMode`], which has no `serde` support of its
/// own.
#[derive(Serialize, Deserialize)]
#[serde(remote = "TrackingMode", rename_all = "lowercase")]
pub(crate) enum TrackingModeName {
    Normal,
    Live,
    Eco,
}

/// A device configuration as the backend sends it, in its member order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteConfig {
    /// Device UUID.
    pub device_id: String,
    /// Raised by one on every `PATCH`.
    pub config_version: u32,
    /// Reporting mode.
    #[serde(with = "TrackingModeName")]
    pub tracking_mode: TrackingMode,
    /// Fix interval in Normal mode, seconds.
    pub normal_interval_s: u32,
    /// Fix interval in Live mode, seconds.
    pub live_interval_s: u32,
    /// Fix interval in Eco mode, seconds.
    pub eco_interval_s: u32,
    /// Longest interval while the pet does not move, seconds.
    pub stationary_max_interval_s: u32,
    /// Moves shorter than this count as standing still, metres.
    pub stationary_radius_m: u32,
    /// GNSS timeout after a recent fix, seconds.
    pub gnss_timeout_warm_s: u32,
    /// GNSS timeout without one, seconds.
    pub gnss_timeout_cold_s: u32,
    /// Most upload requests per wake.
    pub max_batches_per_wake: u32,
}

/// A device created by `POST /api/v1/devices`.
#[derive(Clone, Debug, Deserialize)]
pub struct CreatedDevice {
    /// Device UUID (lower case).
    pub id: String,
    /// One-time bearer token.
    #[serde(rename = "device_token")]
    pub token: DeviceToken,
    /// The device configuration the backend starts with.
    pub config: RemoteConfig,
}

/// One telemetry point: a stored row (`GET .../history`), or one of the
/// points of a batch body.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct HistoryPoint {
    /// `recorded_at`, Unix seconds.
    #[serde(deserialize_with = "unix_seconds")]
    pub recorded_at: u32,
    /// Latitude, degrees.
    pub latitude: f64,
    /// Longitude, degrees.
    pub longitude: f64,
    /// Battery percentage, if reported.
    pub battery_pct: Option<u8>,
}

/// One alert (`GET .../alerts`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct AlertRecord {
    /// `exited_safe_zone`, `entered_safe_zone`, `low_battery` or
    /// `critical_battery`.
    pub alert_type: String,
    /// `recorded_at` of the point that raised it, Unix seconds.
    #[serde(deserialize_with = "unix_seconds")]
    pub recorded_at: u32,
    /// Human-readable message.
    pub message: String,
}

/// The counts and configuration in a `201` or `409` answer to
/// [`BackendApi::post_batch`].
#[derive(Clone, Debug, Deserialize)]
pub struct BatchAnswer {
    /// Points stored now.
    pub accepted: u64,
    /// Points skipped because they were stored before.
    pub duplicates: u64,
    /// The piggybacked configuration.
    pub config: RemoteConfig,
}

impl BatchAnswer {
    /// Parses the body of a `201` or `409`.
    ///
    /// # Errors
    ///
    /// The body is not such an answer.
    pub fn parse(response: &HttpResponse) -> Result<Self, ApiError> {
        response.json("POST /api/v1/telemetry/batch")
    }
}

/// Deserializes an RFC 3339 timestamp ([`parse_rfc3339`]).
fn unix_seconds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let text = String::deserialize(deserializer)?;
    parse_rfc3339(&text).ok_or_else(|| D::Error::custom(format!("bad RFC 3339 time {text:?}")))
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
    agent: ureq::Agent,
    base_url: String,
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
            agent: http_agent(),
            base_url: normalize_base_url(base_url)
                .ok_or_else(|| HttpError::InvalidUrl(base_url.to_owned()))?,
            session_token: None,
        })
    }

    /// The normalised base URL, `http://host:port`.
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// The same client, acting as the owner of `token` on every
    /// `/api/v1/devices/*` call.
    #[must_use]
    pub fn with_session_token(&self, token: SessionToken) -> Self {
        Self {
            session_token: Some(token),
            ..self.clone()
        }
    }

    /// The owner session this client presents, if any.
    #[must_use]
    pub const fn session_token(&self) -> Option<&SessionToken> {
        self.session_token.as_ref()
    }

    /// Sends one request. `body`, when given, is sent as
    /// `application/json`.
    fn send(
        &self,
        method: &str,
        path: &str,
        bearer: Option<&str>,
        body: Option<&[u8]>,
    ) -> Result<HttpResponse, HttpError> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base_url));
        if let Some(token) = bearer {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if body.is_some() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        let mut response = if method == "GET" {
            self.agent.run(request.body(()).map_err(ureq::Error::from)?)
        } else {
            // Without a body, an empty one: `Content-Length: 0`.
            let body = body.unwrap_or_default();
            self.agent
                .run(request.body(body).map_err(ureq::Error::from)?)
        }?;
        Ok(HttpResponse {
            status: response.status().as_u16(),
            body: response.body_mut().read_to_vec()?,
        })
    }

    fn call<T: DeserializeOwned>(
        &self,
        call: &'static str,
        auth: Auth,
        method: &str,
        path: &str,
        body: Option<&Value>,
        expected: u16,
    ) -> Result<T, ApiError> {
        let bearer = match auth {
            Auth::Owner => self.session_token.as_ref().map(SessionToken::expose),
            Auth::Public => None,
        };
        let body = body.map(Value::to_string);
        let response = self.send(method, path, bearer, body.as_deref().map(str::as_bytes))?;
        if response.status != expected {
            return Err(ApiError::Status {
                call,
                status: response.status,
                body: redact_tokens(&response.text()),
            });
        }
        response.json(call)
    }

    /// `GET /health`: `200 {"status":"ok",...}`.
    ///
    /// # Errors
    ///
    /// The backend is down or degraded.
    pub fn health(&self) -> Result<Value, ApiError> {
        let value: Value = self.call("GET /health", Auth::Public, "GET", "/health", None, 200)?;
        if value["status"] == "ok" {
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
        #[derive(Deserialize)]
        struct Answer {
            session_token: SessionToken,
        }
        let body = display_name.map_or_else(
            || json!({ "email": email }),
            |display_name| json!({ "email": email, "display_name": display_name }),
        );
        let Answer {
            session_token: token,
        } = self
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
        let nanos = unix_now().as_nanos();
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
    /// Anything but `201` with a well-formed device (`401` without an owner
    /// session).
    pub fn create_device(&self, name: &str, hardware_id: &str) -> Result<CreatedDevice, ApiError> {
        self.call(
            "POST /api/v1/devices",
            Auth::Owner,
            "POST",
            "/api/v1/devices",
            Some(&json!({ "name": name, "hardware_id": hardware_id })),
            201,
        )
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
    /// Anything but `200` with a well-formed configuration.
    pub fn patch_config(
        &self,
        device_id: &str,
        patch: &impl Serialize,
    ) -> Result<RemoteConfig, ApiError> {
        self.call(
            "PATCH /api/v1/devices/:id/config",
            Auth::Owner,
            "PATCH",
            &format!("/api/v1/devices/{device_id}/config"),
            Some(&json!(patch)),
            200,
        )
    }

    /// `GET /api/v1/devices/:id/config`: the current configuration.
    ///
    /// # Errors
    ///
    /// Anything but `200` with a well-formed configuration.
    pub fn get_config(&self, device_id: &str) -> Result<RemoteConfig, ApiError> {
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
        #[derive(Deserialize)]
        struct Answer {
            device_token: DeviceToken,
        }
        let answer: Answer = self.call(
            "POST /api/v1/devices/:id/rotate-token",
            Auth::Owner,
            "POST",
            &format!("/api/v1/devices/{device_id}/rotate-token"),
            None,
            200,
        )?;
        Ok(answer.device_token)
    }

    /// `POST /api/v1/telemetry/batch` with the collar's
    /// `Authorization: Bearer ptk_...` (never the owner session). Returns
    /// the raw response, whatever its status.
    ///
    /// # Errors
    ///
    /// No status was obtained.
    pub fn post_batch(&self, token: &DeviceToken, body: &[u8]) -> Result<HttpResponse, HttpError> {
        self.send(
            "POST",
            "/api/v1/telemetry/batch",
            Some(token.expose()),
            Some(body),
        )
    }

    /// `GET /api/v1/devices/:id/history?limit=5000`, oldest first.
    ///
    /// # Errors
    ///
    /// Anything but `200` with well-formed points.
    pub fn history(&self, device_id: &str) -> Result<Vec<HistoryPoint>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            points: Vec<HistoryPoint>,
        }
        let answer: Answer = self.call(
            "GET /api/v1/devices/:id/history",
            Auth::Owner,
            "GET",
            &format!("/api/v1/devices/{device_id}/history?limit=5000"),
            None,
            200,
        )?;
        Ok(answer.points)
    }

    /// `GET /api/v1/devices/:id/alerts?limit=500`.
    ///
    /// # Errors
    ///
    /// Anything but `200` with well-formed alerts.
    pub fn alerts(&self, device_id: &str) -> Result<Vec<AlertRecord>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            alerts: Vec<AlertRecord>,
        }
        let answer: Answer = self.call(
            "GET /api/v1/devices/:id/alerts",
            Auth::Owner,
            "GET",
            &format!("/api/v1/devices/{device_id}/alerts?limit=500"),
            None,
            200,
        )?;
        Ok(answer.alerts)
    }
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.fff]Z` (UTC) into Unix seconds; the
/// fraction is truncated.
#[must_use]
pub fn parse_rfc3339(text: &str) -> Option<u32> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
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

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    #[test]
    fn base_urls_are_validated_and_normalized() {
        for (url, normalized) in [
            ("http://localhost:8080", "http://localhost:8080"),
            ("http://localhost:8080/", "http://localhost:8080"),
            ("http://example.test", "http://example.test:80"),
            ("http://[::1]:9000", "http://[::1]:9000"),
        ] {
            assert_eq!(BackendApi::new(url).unwrap().base_url(), normalized);
        }
        for bad in [
            "",
            "https://localhost",
            "localhost:8080",
            "http://",
            "http://host:port",
            "http://host:99999",
            "http://host:",
            "http://host:8080/api",
            "http://host?x=1",
            "http://user@host",
        ] {
            let error = BackendApi::new(bad).unwrap_err();
            assert!(matches!(error, HttpError::InvalidUrl(_)), "{bad}: {error}");
        }
    }

    /// Answers one request per element of `answers`, each on its own
    /// connection and without closing it first, and returns the requests.
    fn serve(answers: &'static [&'static str]) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let mut requests = Vec::new();
            let mut open = Vec::new();
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut chunk = [0; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = stream.read(&mut chunk).unwrap();
                    request.extend_from_slice(&chunk[..read]);
                }
                stream.write_all(answer.as_bytes()).unwrap();
                requests.push(String::from_utf8(request).unwrap().to_lowercase());
                open.push(stream);
            }
            requests
        });
        (url, server)
    }

    #[test]
    fn every_status_is_an_answer_and_every_request_a_connection() {
        let (url, server) = serve(&[
            "HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 2\r\n\r\n{}",
            "HTTP/1.1 503 Busy\r\nRetry-After: 0\r\nContent-Length: 4\r\n\r\nbusy",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nbody\r\n0\r\n\r\n",
        ]);
        let api = BackendApi::new(&url).unwrap();
        let sent = [
            api.send("GET", "/a?x=1", None, None),
            api.send("POST", "/b", Some("secret"), Some(b"{}")),
            api.send("POST", "/c", None, None),
        ]
        .map(|response| {
            let response = response.unwrap();
            (response.status, response.text())
        });
        assert_eq!(
            sent,
            [
                (302, "{}".to_owned()),
                (503, "busy".to_owned()),
                (200, "body".to_owned())
            ]
        );
        let requests = server.join().unwrap();
        let host = url.strip_prefix("http://").unwrap();
        for (request, line) in requests.iter().zip(["get /a?x=1 ", "post /b ", "post /c "]) {
            assert!(request.starts_with(line), "{request}");
            for header in [
                &format!("host: {host}"),
                "user-agent: internet-of-dogs-host-sim",
                "accept: application/json",
            ] {
                assert!(request.contains(&format!("{header}\r\n")), "{request}");
            }
        }
        assert!(!requests[0].contains("content-"), "{}", requests[0]);
        assert!(requests[1].contains("authorization: bearer secret\r\n"));
        assert!(requests[1].contains("content-type: application/json\r\n"));
        assert!(requests[1].contains("content-length: 2\r\n"));
        assert!(requests[2].contains("content-length: 0\r\n"));
        assert!(!requests[2].contains("authorization"), "{}", requests[2]);
    }

    #[test]
    fn a_truncated_or_malformed_answer_is_an_error() {
        // The server hangs up in the middle of the body.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let api = BackendApi::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let server = thread::spawn(move || {
            for answer in [
                "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort",
                "SMTP 220 hi\r\n\r\n",
                "",
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 1024]).unwrap();
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        for _ in 0..3 {
            let error = api.send("GET", "/", None, None).unwrap_err();
            assert!(matches!(error, HttpError::Transport(_)), "{error}");
        }
        server.join().unwrap();
    }

    #[test]
    fn answers_with_missing_or_mistyped_fields_are_errors() {
        let parse = |body: &str| {
            HttpResponse {
                status: 200,
                body: body.as_bytes().to_vec(),
            }
            .json::<HistoryPoint>("GET x")
        };
        let row = |battery: &str| {
            format!(
                r#"{{"recorded_at":"2026-12-14T14:30:00Z","latitude":1.0,"longitude":2.0,"battery_pct":{battery}}}"#
            )
        };
        assert_eq!(parse(&row("82")).unwrap().battery_pct, Some(82));
        assert_eq!(parse(&row("null")).unwrap().battery_pct, None);
        for bad in [
            row("300"),
            row("\"82\""),
            row("82").replace("2026-12-14T", ""),
            row("82").replace("latitude", "lat"),
        ] {
            assert!(
                matches!(parse(&bad), Err(ApiError::Body { call: "GET x", .. })),
                "{bad}"
            );
        }
        // A quoted value never leaks a token.
        let error = parse(r#"{"recorded_at":"pts_0123abcd"}"#).unwrap_err();
        assert!(!error.to_string().contains("0123"), "{error}");
    }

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
