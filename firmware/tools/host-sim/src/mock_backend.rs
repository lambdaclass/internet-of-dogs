//! An in-process model of the internet-of-dogs backend on `127.0.0.1:0`, so the
//! end-to-end flow ([`crate::e2e`]) and the VOPR ([`crate::vopr`]) run in
//! `cargo test` and `check-host.sh` without Docker.
//!
//! It implements the subset of `backend/` the collar flow touches, with the
//! same observable contract (status codes, JSON shapes and member order,
//! idempotency and alert rules):
//!
//! - `GET /health`
//! - `POST /api/v1/auth/dev-session`, the development sign-in (on unless
//!   [`MockBackend::set_dev_auth_enabled`] turns it off, like
//!   `DEV_AUTH_ENABLED`; off, it is `404 {"error":"Not found"}` before the
//!   body is read): a JSON object (`415` without a JSON content type) with
//!   a string `email` (trimmed, lowercased, `local@domain.tld`) and an
//!   optional, nullable string `display_name` (1..=60 characters after
//!   trimming), checked in that order, else `400` with the backend's
//!   message. Other keys (`password`, `role`) are ignored. The first
//!   sign-in of an email creates a passwordless `owner` (named after the
//!   email's local part when no display name is given); later ones keep
//!   that account as it is. Always `200` with
//!   `{"owner":{...},"session_token":"pts_..."}` and a new token. No
//!   cookie, origin check, logout or admin role.
//!   `/api/v1/auth/register` and `/api/v1/auth/login` no longer exist:
//!   `404`, like any unknown path.
//! - Every `/api/v1/devices/*` route requires `Authorization: Bearer
//!   pts_...` of a signed-in owner: missing, malformed or unknown tokens,
//!   and collar `ptk_` tokens, all get `401 {"error":"Authentication
//!   required"}`. Devices belong to the owner who created them; another
//!   owner's device answers `404`, like one that does not exist.
//! - `POST /api/v1/devices` (one-time `ptk_` token, config version 1)
//! - `POST /api/v1/devices/:id/safe-zones` (circles)
//! - `GET /api/v1/devices/:id/config`
//! - `PATCH /api/v1/devices/:id/config` (version + 1 on every PATCH)
//! - `POST /api/v1/devices/:id/rotate-token` (the old token fails at once)
//! - `POST /api/v1/telemetry/batch` (collar `ptk_` token, no owner
//!   session): body validated before the device and
//!   token (`400`), unknown device `404`, no token `401`, wrong token `403`;
//!   points deduplicated on `(device_id, recorded_at)`, `409` only when
//!   every point is a duplicate, both `201` and `409` carrying `"config"`;
//!   geofence transitions (no alert for the first state) and battery tiers
//!   (low <= 20, critical <= 10, re-arm at 25 / 15) evaluated per stored
//!   point in `recorded_at` order, older points ignored.
//! - `GET /api/v1/devices/:id/history` and `GET /api/v1/devices/:id/alerts`
//!
//! The live run against `backend/docker-compose.yml` is what proves the
//! model matches the real service; this mock keeps CI honest in between.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::{Serialize, Serializer};
use serde_json::{Map, Value};
use sim7080g::civil::CivilDateTime;
use tracker_core::{TrackingMode, UnixTime};

use crate::backend_api::{RemoteConfig, SessionToken, parse_rfc3339, unix_now};

/// Largest request accepted.
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
/// `recorded_at` may be at most this far in the future.
const MAX_CLOCK_SKEW_S: u64 = 300;
/// Longest accepted email, bytes (`InternetOfDogs.Domain.Owner`).
const MAX_EMAIL_BYTES: usize = 254;
/// Display name length rules, Unicode code points
/// (`InternetOfDogs.Domain.Owner`).
const DISPLAY_NAME_CHARS: RangeInclusive<usize> = 1..=60;
/// The display name of a new development owner whose email gives none.
const DEFAULT_DISPLAY_NAME: &str = "Dev User";

/// One request the mock answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoggedRequest {
    /// Method.
    pub method: String,
    /// Path, without the query.
    pub path: String,
    /// Status answered.
    pub status: u16,
}

/// The running mock. Stops (and joins its thread) when dropped.
#[derive(Debug)]
pub struct MockBackend {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
    thread: Option<JoinHandle<()>>,
}

impl MockBackend {
    /// Binds `127.0.0.1:0` and serves requests on a background thread.
    ///
    /// # Errors
    ///
    /// The socket could not be bound.
    pub fn start() -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(State::default()));
        let thread = {
            let stop = Arc::clone(&stop);
            let state = Arc::clone(&state);
            thread::Builder::new()
                .name("mock-backend".to_owned())
                .spawn(move || serve(&listener, &stop, &state))?
        };
        Ok(Self {
            addr,
            stop,
            state,
            thread: Some(thread),
        })
    }

    /// `http://127.0.0.1:<port>`.
    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Every request answered so far.
    #[must_use]
    pub fn requests(&self) -> Vec<LoggedRequest> {
        lock(&self.state).log.clone()
    }

    /// Turns the development sign-in (`POST /api/v1/auth/dev-session`) on
    /// (the default) or off, like the backend's `DEV_AUTH_ENABLED`.
    pub fn set_dev_auth_enabled(&self, enabled: bool) {
        lock(&self.state).dev_auth_disabled = !enabled;
    }
}

impl Drop for MockBackend {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Unblock `accept`.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().expect("the mock backend panicked")
}

fn serve(listener: &TcpListener, stop: &AtomicBool, state: &Mutex<State>) {
    for stream in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if let Ok(mut stream) = stream {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let response = match read_request(&mut stream) {
                Ok(request) => {
                    let mut state = lock(state);
                    let response = state.handle(&request);
                    state.log.push(LoggedRequest {
                        method: request.method.clone(),
                        path: request.path.clone(),
                        status: response.0,
                    });
                    response
                }
                Err(_) => (400, error_json("Bad request")),
            };
            let _ = write_response(&mut stream, response.0, &response.1);
        }
    }
}

struct Request {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn query(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn read_request(stream: &mut TcpStream) -> io::Result<Request> {
    let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_owned());
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    let head_end = loop {
        if let Some(end) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
        if buf.len() > MAX_REQUEST_BYTES {
            return Err(invalid("head too large"));
        }
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(invalid("closed in the head"));
        }
        buf.extend_from_slice(&chunk[..read]);
    };
    let head =
        String::from_utf8(buf[..head_end].to_vec()).map_err(|_| invalid("non-UTF-8 head"))?;
    let (request_line, header_lines) = head.split_once("\r\n").unwrap_or((&head, ""));
    let [method, target, _version] = request_line.split(' ').collect::<Vec<_>>()[..] else {
        return Err(invalid("bad request line"));
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let headers: Vec<(String, String)> = header_lines
        .split("\r\n")
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (name, value) = line
                .split_once(':')
                .ok_or_else(|| invalid("bad header line"))?;
            Ok((name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect::<std::io::Result<_>>()?;
    let length = match headers.iter().find(|(name, _)| name == "content-length") {
        Some((_, value)) => value
            .parse::<usize>()
            .map_err(|_| invalid("bad content-length"))?,
        None => 0,
    };
    if length > MAX_REQUEST_BYTES {
        return Err(invalid("body too large"));
    }
    let mut body = buf.split_off(head_end + 4);
    while body.len() < length {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(invalid("closed in the body"));
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    Ok(Request {
        method: method.to_owned(),
        path: path.to_owned(),
        query: query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect(),
        headers,
        body,
    })
}

fn write_response(stream: &mut TcpStream, status: u16, body: &str) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        415 => "Unsupported Media Type",
        _ => "Status",
    };
    let mut response = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json; charset=utf-8\r\n\
         content-length: {}\r\nconnection: close\r\n",
        body.len()
    );
    if status == 401 {
        response.push_str("www-authenticate: Bearer\r\n");
    }
    response.push_str("\r\n");
    response.push_str(body);
    stream.write_all(response.as_bytes())?;
    stream.flush()
}

/// `status` with `body` as JSON, members in declaration order.
fn json(status: u16, body: &impl Serialize) -> Response {
    let body = serde_json::to_string(body).expect("the mock's answers serialize");
    (status, body)
}

fn error_json(message: &str) -> String {
    serde_json::json!({ "error": message }).to_string()
}

/// `InternetOfDogs.Domain.Decode.describe/1` for a field of the wrong type.
fn invalid_field(key: &str, expected: &str, found: &Value) -> Response {
    let found = match found {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_f64() => "number",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    };
    (
        400,
        error_json(&format!(
            "Invalid field {key}: expected {expected}, got {found}"
        )),
    )
}

/// `Responses.unauthorized/1`: the answer to a device route without a valid
/// owner session.
fn unauthorized() -> Response {
    (401, error_json("Authentication required"))
}

/// The token of `Authorization: Bearer <token>` (scheme matched
/// case-insensitively, token trimmed), if any.
fn bearer_token(request: &Request) -> Option<&str> {
    request
        .header("authorization")
        .and_then(|value| {
            value
                .get(..7)
                .filter(|scheme| scheme.eq_ignore_ascii_case("bearer "))
                .and_then(|_| value.get(7..))
        })
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

/// `Owner.validate_email/1`: the normalised email, if it is
/// `local@domain.tld` without whitespace and at most 254 bytes.
fn normalize_email(raw: &str) -> Option<String> {
    let email = raw.trim().to_lowercase();
    let well_formed = email.len() <= MAX_EMAIL_BYTES
        && !email.chars().any(char::is_whitespace)
        && match email.split('@').collect::<Vec<_>>().as_slice() {
            [local, domain] => {
                !local.is_empty()
                    && domain.split('.').count() >= 2
                    && domain.split('.').all(|label| !label.is_empty())
            }
            _ => false,
        };
    well_formed.then_some(email)
}

fn now_s() -> u64 {
    unix_now().as_secs()
}

fn rfc3339(secs: u64) -> String {
    let secs = u32::try_from(secs).expect("timestamps before 2106");
    CivilDateTime::from_unix(UnixTime::from_secs(secs)).to_string()
}

/// `#[serde(serialize_with)]` form of [`rfc3339`].
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the signature serde calls"
)]
fn as_rfc3339<S: Serializer>(secs: &u64, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&rfc3339(*secs))
}

/// Great-circle distance on a sphere of the WGS84 mean radius, metres.
fn haversine_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (lat1, lon1) = (a.0.to_radians(), a.1.to_radians());
    let (lat2, lon2) = (b.0.to_radians(), b.1.to_radians());
    let h = ((lat2 - lat1) / 2.0).sin().powi(2)
        + lat1.cos() * lat2.cos() * ((lon2 - lon1) / 2.0).sin().powi(2);
    2.0 * 6_371_008.8 * h.sqrt().asin()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tier {
    Normal,
    Low,
    Critical,
}

/// `InternetOfDogs.Domain.Battery`.
const fn next_tier(current: Tier, pct: u8) -> Tier {
    match current {
        Tier::Normal if pct <= 10 => Tier::Critical,
        Tier::Normal if pct <= 20 => Tier::Low,
        Tier::Low if pct <= 10 => Tier::Critical,
        Tier::Low | Tier::Critical if pct >= 25 => Tier::Normal,
        Tier::Critical if pct >= 15 => Tier::Low,
        tier => tier,
    }
}

/// The configuration of a new device.
const fn default_config(device_id: String) -> RemoteConfig {
    RemoteConfig {
        device_id,
        config_version: 1,
        tracking_mode: TrackingMode::Normal,
        normal_interval_s: 300,
        live_interval_s: 30,
        eco_interval_s: 900,
        stationary_max_interval_s: 1800,
        stationary_radius_m: 25,
        gnss_timeout_warm_s: 75,
        gnss_timeout_cold_s: 90,
        max_batches_per_wake: 8,
    }
}

/// The integer field `name` of `config` and the values the backend accepts.
fn int_field<'a>(
    config: &'a mut RemoteConfig,
    name: &str,
) -> Option<(&'a mut u32, RangeInclusive<u32>)> {
    Some(match name {
        "normal_interval_s" => (&mut config.normal_interval_s, 60..=3600),
        "live_interval_s" => (&mut config.live_interval_s, 15..=300),
        "eco_interval_s" => (&mut config.eco_interval_s, 300..=7200),
        "stationary_max_interval_s" => (&mut config.stationary_max_interval_s, 60..=7200),
        "stationary_radius_m" => (&mut config.stationary_radius_m, 5..=500),
        "gnss_timeout_warm_s" => (&mut config.gnss_timeout_warm_s, 10..=300),
        "gnss_timeout_cold_s" => (&mut config.gnss_timeout_cold_s, 10..=300),
        "max_batches_per_wake" => (&mut config.max_batches_per_wake, 1..=32),
        _ => return None,
    })
}

const fn cross_field_ok(config: &RemoteConfig) -> bool {
    config.live_interval_s <= config.normal_interval_s
        && config.normal_interval_s <= config.eco_interval_s
        && config.normal_interval_s <= config.stationary_max_interval_s
        && config.gnss_timeout_warm_s <= config.gnss_timeout_cold_s
}

// The records below serialize as the backend's `to_json` functions do, in
// the same member order.

#[derive(Clone, Debug, Serialize)]
struct Zone {
    id: String,
    device_id: String,
    name: String,
    center_lat: f64,
    center_lng: f64,
    radius_m: f64,
    active: bool,
    #[serde(serialize_with = "as_rfc3339")]
    created_at: u64,
}

impl Zone {
    fn distance_m(&self, position: (f64, f64)) -> f64 {
        haversine_m(position, (self.center_lat, self.center_lng))
    }
}

#[derive(Clone, Debug, Serialize)]
struct Point {
    device_id: String,
    #[serde(serialize_with = "as_rfc3339")]
    recorded_at: u64,
    #[serde(serialize_with = "as_rfc3339")]
    received_at: u64,
    latitude: f64,
    longitude: f64,
    altitude_m: Option<f64>,
    accuracy_m: Option<f64>,
    speed_mps: Option<f64>,
    battery_pct: Option<u8>,
    signal_rssi: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
struct Alert {
    id: String,
    device_id: String,
    safe_zone_id: Option<String>,
    alert_type: &'static str,
    message: String,
    latitude: f64,
    longitude: f64,
    #[serde(serialize_with = "as_rfc3339")]
    recorded_at: u64,
    #[serde(serialize_with = "as_rfc3339")]
    created_at: u64,
    /// Always `null`: the mock has no acknowledgements.
    acknowledged_at: (),
}

#[derive(Clone, Debug)]
struct Device {
    /// Id of the owner who created it.
    owner_id: String,
    name: String,
    token: String,
    config: RemoteConfig,
    zones: Vec<Zone>,
    /// Per zone: (inside, `recorded_at` of the point that set it).
    zone_state: HashMap<String, (bool, u64)>,
    tier: Tier,
    tier_updated_at: Option<u64>,
    points: BTreeMap<u64, Point>,
    alerts: Vec<Alert>,
}

/// An owner account (`Owner.to_json/1`).
#[derive(Clone, Debug, Serialize)]
struct Owner {
    id: String,
    email: String,
    display_name: String,
    /// Always `null`: the mock has no community handles.
    community_handle: (),
    /// Always `owner`: the mock has no admins.
    role: &'static str,
    #[serde(serialize_with = "as_rfc3339")]
    created_at: u64,
}

/// The display name of a new development owner without one: the email's
/// local part, at most 60 code points, or [`DEFAULT_DISPLAY_NAME`].
fn default_display_name(email: &str) -> String {
    let local: String = email
        .split('@')
        .next()
        .unwrap_or_default()
        .chars()
        .take(*DISPLAY_NAME_CHARS.end())
        .collect();
    match local.trim() {
        "" => DEFAULT_DISPLAY_NAME.to_owned(),
        name => name.to_owned(),
    }
}

#[derive(Debug, Default)]
struct State {
    /// Owner accounts by normalised email.
    owners: BTreeMap<String, Owner>,
    /// Live sessions: `pts_` token -> owner id.
    sessions: HashMap<String, String>,
    devices: BTreeMap<String, Device>,
    hardware_ids: Vec<String>,
    ids: Ids,
    log: Vec<LoggedRequest>,
    /// `DEV_AUTH_ENABLED=false`: `POST /api/v1/auth/dev-session` is `404`.
    dev_auth_disabled: bool,
}

type Response = (u16, String);

/// Generator of ids and secrets, distinct within a mock.
#[derive(Debug, Default)]
struct Ids {
    counter: u64,
}

impl Ids {
    fn next_id(&mut self) -> String {
        self.counter += 1;
        format!(
            "{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}",
            unix_now().subsec_nanos(),
            self.counter & 0xffff,
            (self.counter >> 16) & 0xfff,
            self.counter & 0xfff,
            self.counter
        )
    }

    /// `prefix` followed by 64 lowercase hex digits.
    fn next_secret(&mut self, prefix: &str) -> String {
        let mut token = String::from(prefix);
        for _ in 0..4 {
            let id = self.next_id().replace('-', "");
            token.push_str(&id[..16]);
        }
        token
    }
}

impl State {
    fn handle(&mut self, request: &Request) -> Response {
        let segments: Vec<&str> = request.path.trim_matches('/').split('/').collect();
        let method = request.method.as_str();
        match (method, segments.as_slice()) {
            ("GET", ["health"]) => {
                #[derive(Serialize)]
                struct Answer {
                    status: &'static str,
                    database: &'static str,
                }
                return json(
                    200,
                    &Answer {
                        status: "ok",
                        database: "connected",
                    },
                );
            }
            ("POST", ["api", "v1", "auth", "dev-session"]) => return self.dev_session(request),
            ("POST", ["api", "v1", "telemetry", "batch"]) => return self.batch(request),
            _ => {}
        }
        let ["api", "v1", "devices", route @ ..] = segments.as_slice() else {
            return (404, error_json("Not found"));
        };
        // Like `InternetOfDogsWeb.Auth.require_owner/1`: the session is checked before anything
        // else on every device route.
        let owner = match self.authenticate(request) {
            Ok(owner) => owner,
            Err(response) => return response,
        };
        match (method, route) {
            ("POST", []) => self.create_device(&owner, request),
            ("POST", [id, "safe-zones"]) => self.create_zone(&owner, id, request),
            ("GET", [id, "config"]) => self.show_config(&owner, id),
            ("PATCH", [id, "config"]) => self.patch_config(&owner, id, request),
            ("POST", [id, "rotate-token"]) => self.rotate_token(&owner, id),
            ("GET", [id, "history"]) => self.history(&owner, id, request),
            ("GET", [id, "alerts"]) => self.alerts(&owner, id),
            _ => (404, error_json("Not found")),
        }
    }

    /// The owner id of the request's `Authorization: Bearer pts_...`
    /// session (`InternetOfDogsWeb.Auth.authenticate/2`). Only well-formed `pts_` tokens are
    /// looked up, so a collar `ptk_` token never authenticates an owner.
    fn authenticate(&self, request: &Request) -> Result<String, Response> {
        bearer_token(request)
            .filter(|token| SessionToken::new((*token).to_owned()).is_well_formed())
            .and_then(|token| self.sessions.get(token))
            .cloned()
            .ok_or_else(unauthorized)
    }

    /// `id`, if it exists and belongs to `owner`.
    fn owned(&self, owner: &str, id: &str) -> Option<&Device> {
        self.devices
            .get(id)
            .filter(|device| device.owner_id == owner)
    }

    /// `id`, if it exists and belongs to `owner`, for writing.
    fn owned_mut(&mut self, owner: &str, id: &str) -> Option<&mut Device> {
        self.devices
            .get_mut(id)
            .filter(|device| device.owner_id == owner)
    }

    /// `POST /api/v1/auth/dev-session` (`AuthController.dev_session/2`):
    /// decoded and validated in the backend's order (email, then display
    /// name), then a find-or-create of the owner and a new session.
    fn dev_session(&mut self, request: &Request) -> Response {
        if self.dev_auth_disabled {
            return (404, error_json("Not found"));
        }
        let body = match Self::json_body(request) {
            Ok(body) => body,
            Err(response) => return response,
        };
        let email = match body.get("email") {
            Some(Value::String(text)) => text.as_str(),
            Some(other) => return invalid_field("email", "string", other),
            None => return (400, error_json("Missing required field: email")),
        };
        let display_name = match body.get("display_name") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.as_str()),
            Some(other) => return invalid_field("display_name", "string", other),
        };
        let Some(email) = normalize_email(email) else {
            return (400, error_json("email must be a valid email address"));
        };
        let display_name = match display_name.map(str::trim) {
            Some(name) if DISPLAY_NAME_CHARS.contains(&name.chars().count()) => name.to_owned(),
            Some(_) => {
                return (
                    400,
                    error_json("display_name must be between 1 and 60 characters long"),
                );
            }
            None => default_display_name(&email),
        };
        // An existing account is kept as it is (its display name included).
        let owner = if let Some(owner) = self.owners.get(&email) {
            owner.clone()
        } else {
            let owner = Owner {
                id: self.ids.next_id(),
                email: email.clone(),
                display_name,
                community_handle: (),
                role: "owner",
                created_at: now_s(),
            };
            self.owners.insert(email, owner.clone());
            owner
        };
        #[derive(Serialize)]
        struct Answer<'a> {
            owner: &'a Owner,
            session_token: &'a str,
        }
        let token = self.ids.next_secret("pts_");
        let answer = json(
            200,
            &Answer {
                owner: &owner,
                session_token: &token,
            },
        );
        self.sessions.insert(token, owner.id);
        answer
    }

    fn json_body(request: &Request) -> Result<Map<String, Value>, Response> {
        let content_type = request.header("content-type").unwrap_or_default();
        if content_type.split(';').next().map(str::trim) != Some("application/json") {
            return Err((415, error_json("Unsupported media type")));
        }
        match serde_json::from_slice::<Value>(&request.body) {
            Ok(Value::Object(object)) => Ok(object),
            Ok(_) => Err((400, error_json("Request body must be a JSON object"))),
            Err(_) => Err((400, error_json("Request body must be valid JSON"))),
        }
    }

    fn create_device(&mut self, owner: &str, request: &Request) -> Response {
        let body = match Self::json_body(request) {
            Ok(body) => body,
            Err(response) => return response,
        };
        let text = |key: &str| {
            body.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        let (Some(name), Some(hardware_id)) = (text("name"), text("hardware_id")) else {
            return (400, error_json("name and hardware_id must not be empty"));
        };
        if self.hardware_ids.contains(&hardware_id) {
            return (
                409,
                error_json("A device with this hardware_id already exists"),
            );
        }
        #[derive(Serialize)]
        struct Answer<'a> {
            device_token: &'a str,
            id: &'a str,
            name: &'a str,
            hardware_id: &'a str,
            #[serde(serialize_with = "as_rfc3339")]
            created_at: u64,
            has_token: bool,
            battery_tier: &'static str,
            config: &'a RemoteConfig,
        }
        let id = self.ids.next_id();
        let token = self.ids.next_secret("ptk_");
        let config = default_config(id.clone());
        let answer = json(
            201,
            &Answer {
                device_token: &token,
                id: &id,
                name: &name,
                hardware_id: &hardware_id,
                created_at: now_s(),
                has_token: true,
                battery_tier: "normal",
                config: &config,
            },
        );
        self.hardware_ids.push(hardware_id);
        self.devices.insert(
            id,
            Device {
                owner_id: owner.to_owned(),
                name,
                token,
                config,
                zones: Vec::new(),
                zone_state: HashMap::new(),
                tier: Tier::Normal,
                tier_updated_at: None,
                points: BTreeMap::new(),
                alerts: Vec::new(),
            },
        );
        answer
    }

    fn create_zone(&mut self, owner: &str, id: &str, request: &Request) -> Response {
        let body = match Self::json_body(request) {
            Ok(body) => body,
            Err(response) => return response,
        };
        let number = |key: &str| body.get(key).and_then(Value::as_f64);
        let name = body.get("name").and_then(Value::as_str).unwrap_or_default();
        let (Some(lat), Some(lng), Some(radius)) = (
            number("center_lat"),
            number("center_lng"),
            number("radius_m"),
        ) else {
            return (400, error_json("Missing required field"));
        };
        if name.trim().is_empty() || radius <= 0.0 || radius > 100_000.0 {
            return (400, error_json("Invalid safe zone"));
        }
        let zone_id = self.ids.next_id();
        let Some(device) = self.owned_mut(owner, id) else {
            return (404, error_json("Device not found"));
        };
        let zone = Zone {
            id: zone_id,
            device_id: id.to_owned(),
            name: name.to_owned(),
            center_lat: lat,
            center_lng: lng,
            radius_m: radius,
            active: true,
            created_at: now_s(),
        };
        let answer = json(201, &zone);
        device.zones.push(zone);
        answer
    }

    fn show_config(&self, owner: &str, id: &str) -> Response {
        match self.owned(owner, id) {
            Some(device) => json(200, &device.config),
            None => (404, error_json("Device not found")),
        }
    }

    fn patch_config(&mut self, owner: &str, id: &str, request: &Request) -> Response {
        let body = match Self::json_body(request) {
            Ok(body) => body,
            Err(response) => return response,
        };
        let Some(device) = self.owned_mut(owner, id) else {
            return (404, error_json("Device not found"));
        };
        let mut config = device.config.clone();
        let mut changed = false;
        for (key, value) in &body {
            match key.as_str() {
                "device_id" | "config_version" => {}
                "tracking_mode" => {
                    config.tracking_mode = match value.as_str() {
                        Some("normal") => TrackingMode::Normal,
                        Some("live") => TrackingMode::Live,
                        Some("eco") => TrackingMode::Eco,
                        _ => {
                            return (
                                400,
                                error_json("tracking_mode must be one of: normal, live, eco"),
                            );
                        }
                    };
                    changed = true;
                }
                name => {
                    let Some((slot, range)) = int_field(&mut config, name) else {
                        return (400, error_json(&format!("Unknown field: {name}")));
                    };
                    let number = value.as_u64().and_then(|n| u32::try_from(n).ok());
                    let Some(number) = number.filter(|n| range.contains(n)) else {
                        return (400, error_json(&format!("Invalid field {name}")));
                    };
                    *slot = number;
                    changed = true;
                }
            }
        }
        if !changed {
            return (
                400,
                error_json("Request body must include at least one field"),
            );
        }
        if !cross_field_ok(&config) {
            return (400, error_json("cross-field constraint violated"));
        }
        config.config_version += 1;
        device.config = config;
        json(200, &device.config)
    }

    fn rotate_token(&mut self, owner: &str, id: &str) -> Response {
        #[derive(Serialize)]
        struct Answer<'a> {
            device_id: &'a str,
            device_token: &'a str,
        }
        let token = self.ids.next_secret("ptk_");
        let Some(device) = self.owned_mut(owner, id) else {
            return (404, error_json("Device not found"));
        };
        device.token.clone_from(&token);
        json(
            200,
            &Answer {
                device_id: id,
                device_token: &token,
            },
        )
    }

    fn history(&self, owner: &str, id: &str, request: &Request) -> Response {
        let Some(device) = self.owned(owner, id) else {
            return (404, error_json("Device not found"));
        };
        #[derive(Serialize)]
        struct Answer<'a> {
            device_id: &'a str,
            count: usize,
            points: Vec<&'a Point>,
        }
        let limit = match request.query("limit").map(str::parse) {
            None => 500,
            Some(Ok(limit @ 1..=5000)) => limit,
            Some(_) => {
                return (
                    400,
                    error_json("limit must be an integer between 1 and 5000"),
                );
            }
        };
        let points: Vec<&Point> = device.points.values().take(limit).collect();
        json(
            200,
            &Answer {
                device_id: id,
                count: points.len(),
                points,
            },
        )
    }

    fn alerts(&self, owner: &str, id: &str) -> Response {
        let Some(device) = self.owned(owner, id) else {
            return (404, error_json("Device not found"));
        };
        #[derive(Serialize)]
        struct Answer<'a> {
            device_id: &'a str,
            alerts: Vec<&'a Alert>,
        }
        let mut alerts: Vec<&Alert> = device.alerts.iter().collect();
        alerts.sort_by_key(|alert| std::cmp::Reverse(alert.recorded_at));
        json(
            200,
            &Answer {
                device_id: id,
                alerts,
            },
        )
    }

    fn batch(&mut self, request: &Request) -> Response {
        let body = match Self::json_body(request) {
            Ok(body) => body,
            Err(response) => return response,
        };
        let Some(device_id) = body.get("device_id").and_then(Value::as_str) else {
            return (400, error_json("Missing required field: device_id"));
        };
        let device_id = device_id.to_ascii_lowercase();
        let points = match body.get("points").and_then(Value::as_array) {
            Some(points) if (1..=100).contains(&points.len()) => points,
            _ => {
                return (
                    400,
                    error_json("points must contain between 1 and 100 items"),
                );
            }
        };
        let now = now_s();
        let mut parsed = Vec::with_capacity(points.len());
        for (index, point) in points.iter().enumerate() {
            match parse_point(&device_id, point, now) {
                Ok(point) => parsed.push(point),
                Err(message) => return (400, error_json(&format!("points[{index}]: {message}"))),
            }
        }
        let Some(device) = self.devices.get_mut(&device_id) else {
            return (404, error_json("Device not found"));
        };
        match bearer_token(request) {
            None => return (401, error_json("Missing device token")),
            Some(token) if token != device.token => {
                return (403, error_json("Invalid device token"));
            }
            Some(_) => {}
        }

        parsed.sort_by_key(|point| point.recorded_at);
        let mut accepted = Vec::new();
        let mut duplicates = 0_usize;
        for point in parsed {
            if device.points.contains_key(&point.recorded_at) {
                duplicates += 1;
                continue;
            }
            device.points.insert(point.recorded_at, point.clone());
            accepted.push(point);
        }
        if accepted.is_empty() {
            #[derive(Serialize)]
            struct Answer<'a> {
                error: &'static str,
                accepted: usize,
                duplicates: usize,
                config: &'a RemoteConfig,
            }
            return json(
                409,
                &Answer {
                    error: "All telemetry points in batch have already been received",
                    accepted: 0,
                    duplicates,
                    config: &device.config,
                },
            );
        }

        let mut triggered = Vec::new();
        for point in &accepted {
            let position = (point.latitude, point.longitude);
            for zone in &device.zones {
                let distance_m = zone.distance_m(position);
                let inside = distance_m <= zone.radius_m;
                let entry = device.zone_state.get(&zone.id).copied();
                let transition = match entry {
                    None => {
                        device
                            .zone_state
                            .insert(zone.id.clone(), (inside, point.recorded_at));
                        None
                    }
                    Some((was_inside, updated_at)) if point.recorded_at >= updated_at => {
                        device
                            .zone_state
                            .insert(zone.id.clone(), (inside, point.recorded_at));
                        match (was_inside, inside) {
                            (true, false) => Some(("exited_safe_zone", "left")),
                            (false, true) => Some(("entered_safe_zone", "entered")),
                            _ => None,
                        }
                    }
                    Some(_) => None,
                };
                if let Some((alert_type, verb)) = transition {
                    triggered.push(Alert {
                        id: self.ids.next_id(),
                        device_id: device_id.clone(),
                        safe_zone_id: Some(zone.id.clone()),
                        alert_type,
                        message: format!(
                            "{} {verb} safe zone '{}' ({distance_m:.1} m from center)",
                            device.name, zone.name
                        ),
                        latitude: point.latitude,
                        longitude: point.longitude,
                        recorded_at: point.recorded_at,
                        created_at: now,
                        acknowledged_at: (),
                    });
                }
            }
            if let Some(pct) = point.battery_pct
                && device
                    .tier_updated_at
                    .is_none_or(|updated| point.recorded_at >= updated)
            {
                let next = next_tier(device.tier, pct);
                let alert = match (device.tier, next) {
                    (Tier::Normal, Tier::Low) => Some(("low_battery", "low")),
                    (Tier::Normal | Tier::Low, Tier::Critical) => {
                        Some(("critical_battery", "critical"))
                    }
                    _ => None,
                };
                device.tier = next;
                device.tier_updated_at = Some(point.recorded_at);
                if let Some((alert_type, word)) = alert {
                    triggered.push(Alert {
                        id: self.ids.next_id(),
                        device_id: device_id.clone(),
                        safe_zone_id: None,
                        alert_type,
                        message: format!("{} battery is {word} ({pct}%)", device.name),
                        latitude: point.latitude,
                        longitude: point.longitude,
                        recorded_at: point.recorded_at,
                        created_at: now,
                        acknowledged_at: (),
                    });
                }
            }
        }
        device.alerts.extend(triggered.iter().cloned());

        #[derive(Serialize)]
        struct GeofenceStatus<'a> {
            safe_zone_id: &'a str,
            name: &'a str,
            inside: bool,
            distance_m: f64,
        }
        #[derive(Serialize)]
        struct Answer<'a> {
            accepted: usize,
            duplicates: usize,
            telemetry: &'a [Point],
            geofence_status: Vec<GeofenceStatus<'a>>,
            alerts_triggered: &'a [Alert],
            config: &'a RemoteConfig,
        }
        // `accepted` is in `recorded_at` order.
        let newest = accepted.last().expect("at least one point was accepted");
        let geofence_status = device
            .zones
            .iter()
            .map(|zone| {
                let distance = zone.distance_m((newest.latitude, newest.longitude));
                GeofenceStatus {
                    safe_zone_id: &zone.id,
                    name: &zone.name,
                    inside: distance <= zone.radius_m,
                    distance_m: (distance * 100.0).round() / 100.0,
                }
            })
            .collect();
        json(
            201,
            &Answer {
                accepted: accepted.len(),
                duplicates,
                telemetry: &accepted,
                geofence_status,
                alerts_triggered: &triggered,
                config: &device.config,
            },
        )
    }
}

fn parse_point(device_id: &str, point: &Value, now: u64) -> Result<Point, String> {
    let number = |key: &str| -> Result<Option<f64>, String> {
        match point.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value
                .as_f64()
                .map(Some)
                .ok_or_else(|| format!("{key} must be a number")),
        }
    };
    let integer = |key: &str| -> Result<Option<i64>, String> {
        match point.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value
                .as_i64()
                .map(Some)
                .ok_or_else(|| format!("Invalid field {key}: expected integer")),
        }
    };
    let latitude = number("latitude")?
        .filter(|lat| (-90.0..=90.0).contains(lat))
        .ok_or("latitude must be between -90.0 and 90.0")?;
    let longitude = number("longitude")?
        .filter(|lon| (-180.0..=180.0).contains(lon))
        .ok_or("longitude must be between -180.0 and 180.0")?;
    let recorded_at = match point.get("recorded_at") {
        None | Some(Value::Null) => now,
        Some(value) => value
            .as_str()
            .and_then(parse_rfc3339)
            .map(u64::from)
            .ok_or("recorded_at must be an RFC 3339 timestamp")?,
    };
    if recorded_at > now + MAX_CLOCK_SKEW_S {
        return Err("recorded_at must not be in the future".to_owned());
    }
    let non_negative = |key: &str| -> Result<Option<f64>, String> {
        match number(key)? {
            Some(value) if value < 0.0 => Err(format!("{key} must be >= 0")),
            other => Ok(other),
        }
    };
    let battery_pct = match integer("battery_pct")? {
        None => None,
        Some(pct) => Some(
            u8::try_from(pct)
                .ok()
                .filter(|pct| *pct <= 100)
                .ok_or("battery_pct must be between 0 and 100")?,
        ),
    };
    Ok(Point {
        device_id: device_id.to_owned(),
        recorded_at,
        received_at: now,
        latitude,
        longitude,
        altitude_m: number("altitude_m")?,
        accuracy_m: non_negative("accuracy_m")?,
        speed_mps: non_negative("speed_mps")?,
        battery_pct,
        signal_rssi: integer("signal_rssi")?,
    })
}

#[cfg(test)]
mod tests {
    use std::fmt;

    use serde_json::json;
    use ureq::http::{HeaderMap, Request};

    use super::*;
    use crate::backend_api::{ApiError, BackendApi, http_agent};

    /// A raw answer of the mock.
    struct Raw {
        status: u16,
        headers: HeaderMap,
        text: String,
    }

    /// One request with a JSON content type unless `headers` sets another.
    fn raw(
        mock: &MockBackend,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Raw {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{}{path}", mock.base_url()));
        if !headers.iter().any(|(name, _)| *name == "Content-Type") {
            request = request.header("Content-Type", "application/json");
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut response = http_agent().run(request.body(body).unwrap()).unwrap();
        Raw {
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            text: response.body_mut().read_to_string().unwrap(),
        }
    }

    /// The status of a call that must fail with an HTTP status.
    fn status_of<T: fmt::Debug>(result: Result<T, ApiError>) -> u16 {
        match result {
            Err(ApiError::Status { status, .. }) => status,
            other => panic!("expected an HTTP error status, got {other:?}"),
        }
    }

    #[test]
    fn device_routes_require_an_owner_session() {
        let mock = MockBackend::start().unwrap();
        let post_device = |authorization: Option<&str>, hardware_id: &str| {
            let headers: Vec<(&str, &str)> = authorization
                .map(|value| vec![("Authorization", value)])
                .unwrap_or_default();
            let body = format!(r#"{{"name":"Rex","hardware_id":"{hardware_id}"}}"#);
            raw(&mock, "POST", "/api/v1/devices", &headers, &body)
        };

        // No session at all.
        let response = post_device(None, "hw-1");
        assert_eq!(response.status, 401);
        assert_eq!(response.text, r#"{"error":"Authentication required"}"#);
        assert_eq!(response.headers["www-authenticate"], "Bearer");
        let anonymous = BackendApi::new(&mock.base_url()).unwrap();
        assert_eq!(status_of(anonymous.create_device("Rex", "hw-1")), 401);

        // A signed-in owner creates the device.
        let alice = anonymous.create_ephemeral_owner("alice").unwrap();
        let session = alice.session_token().unwrap().clone();
        assert!(session.is_well_formed());
        let created = alice.create_device("Rex", "hw-1").unwrap();
        assert!(created.token.is_well_formed());

        // Malformed, unknown and collar tokens are all 401, on every route.
        let unknown = format!("Bearer pts_{}", "0".repeat(64));
        let collar = format!("Bearer {}", created.token.expose());
        let lowercase_scheme = format!("bearer {}", session.expose());
        for (authorization, expected) in [
            ("Bearer pts_abc", 401),
            (unknown.as_str(), 401),
            (collar.as_str(), 401),
            ("Basic dXNlcjpwYXNz", 401),
            (lowercase_scheme.as_str(), 201),
        ] {
            let hardware_id = format!("hw-{authorization}").replace(' ', "-");
            assert_eq!(
                post_device(Some(authorization), &hardware_id).status,
                expected,
                "{authorization}"
            );
        }
        let device = |route: &str| format!("/api/v1/devices/{}/{route}", created.id);
        for (method, path, body) in [
            ("GET", device("config"), ""),
            ("PATCH", device("config"), r#"{"tracking_mode":"live"}"#),
            ("GET", device("history"), ""),
            ("GET", device("alerts"), ""),
            ("POST", device("rotate-token"), ""),
            (
                "POST",
                device("safe-zones"),
                r#"{"name":"Home","center_lat":1.0,"center_lng":2.0,"radius_m":150}"#,
            ),
        ] {
            let response = raw(&mock, method, &path, &[("Authorization", &collar)], body);
            assert_eq!(
                response.status, 401,
                "{method} {path} with the collar token"
            );
            let response = raw(&mock, method, &path, &[], body);
            assert_eq!(response.status, 401, "{method} {path} without a session");
        }

        // Another owner cannot see or touch it: 404, like a missing device.
        let bob = anonymous.create_ephemeral_owner("bob").unwrap();
        assert_ne!(bob.session_token(), alice.session_token());
        assert_eq!(status_of(bob.get_config(&created.id)), 404);
        assert_eq!(
            status_of(bob.patch_config(&created.id, &json!({"tracking_mode": "eco"}))),
            404
        );
        assert_eq!(status_of(bob.history(&created.id)), 404);
        assert_eq!(status_of(bob.alerts(&created.id)), 404);
        assert_eq!(status_of(bob.rotate_token(&created.id)), 404);
        assert_eq!(
            status_of(bob.create_safe_zone(&created.id, "Home", (1.0, 2.0), 150.0)),
            404
        );
        // Nothing bob tried changed alice's device.
        let config = alice.get_config(&created.id).unwrap();
        assert_eq!(config, default_config(created.id.clone()));

        // The collar upload still uses the collar token, not a session.
        let batch = format!(
            r#"{{"device_id":"{}","points":[{{"recorded_at":"2026-04-01T00:00:00Z","latitude":1.0,"longitude":2.0}}]}}"#,
            created.id
        );
        assert_eq!(
            alice
                .post_batch(&created.token, batch.as_bytes())
                .unwrap()
                .status,
            201
        );
        let session_as_collar = crate::backend_api::DeviceToken::new(session.expose().to_owned());
        assert_eq!(
            alice
                .post_batch(&session_as_collar, batch.as_bytes())
                .unwrap()
                .status,
            403
        );
        assert_eq!(alice.history(&created.id).unwrap().len(), 1);
    }

    /// `POST /api/v1/auth/dev-session` with a raw body: the status and
    /// the parsed JSON.
    fn dev_session(mock: &MockBackend, body: &str) -> (u16, Value) {
        let response = raw(mock, "POST", "/api/v1/auth/dev-session", &[], body);
        (
            response.status,
            serde_json::from_str(&response.text).unwrap(),
        )
    }

    #[test]
    fn dev_session_creates_a_passwordless_owner_then_signs_in_again() {
        let mock = MockBackend::start().unwrap();
        let api = BackendApi::new(&mock.base_url()).unwrap();

        // The response shape and member order of `session_response`. A
        // password and a role in the body are ignored.
        let Raw { status, text, .. } = raw(
            &mock,
            "POST",
            "/api/v1/auth/dev-session",
            &[],
            r#"{"email":" Ana@Example.TEST ","display_name":" Ana ","password":"x","role":"admin"}"#,
        );
        assert_eq!(status, 200, "{text}");
        assert!(text.starts_with(r#"{"owner":{"id":""#), "{text}");
        assert!(
            text.contains(
                r#"","email":"ana@example.test","display_name":"Ana","community_handle":null,"role":"owner","created_at":""#
            ),
            "{text}"
        );
        assert!(text.contains(r#"Z"},"session_token":"pts_"#), "{text}");
        let first: Value = serde_json::from_str(&text).unwrap();
        let first_token = SessionToken::new(first["session_token"].as_str().unwrap().to_owned());
        assert!(first_token.is_well_formed());

        // The same email, in any case, signs in to the same account, which
        // keeps its display name, with a new session token.
        let (status, again) = dev_session(
            &mock,
            r#"{"email":"ANA@example.test","display_name":"Someone Else"}"#,
        );
        assert_eq!(status, 200, "{again}");
        assert_eq!(again["owner"]["id"], first["owner"]["id"]);
        assert_eq!(again["owner"]["display_name"], "Ana");
        assert_eq!(again["owner"]["created_at"], first["owner"]["created_at"]);
        assert_ne!(again["session_token"], first["session_token"]);
        let third = api.create_dev_session("ana@example.test", None).unwrap();
        assert!(third.is_well_formed());
        assert_ne!(&third, &first_token);

        // Every session stays valid and acts as the one owner.
        let device = api
            .with_session_token(first_token)
            .create_device("Rex", "hw-ana")
            .unwrap();
        assert_eq!(
            api.with_session_token(third)
                .get_config(&device.id)
                .unwrap()
                .config_version,
            1
        );

        // Without a display name (absent or null), a new owner is named
        // after the email's local part, at most 60 code points.
        let long_local = "l".repeat(70);
        for (body, expected) in [
            (
                r#"{"email":"bruno.dev@example.test"}"#.to_owned(),
                "bruno.dev".to_owned(),
            ),
            (
                r#"{"email":"Carla@example.test","display_name":null}"#.to_owned(),
                "carla".to_owned(),
            ),
            (
                format!(r#"{{"email":"{long_local}@example.test"}}"#),
                "l".repeat(60),
            ),
        ] {
            let (status, json) = dev_session(&mock, &body);
            assert_eq!(status, 200, "{body}: {json}");
            assert_eq!(json["owner"]["display_name"], expected.as_str(), "{body}");
            assert_eq!(json["owner"]["role"], "owner", "{body}");
        }
        assert_eq!(default_display_name("@example.test"), DEFAULT_DISPLAY_NAME);
        // The limits themselves pass; names count characters, not bytes.
        let max_name = "ñ".repeat(60);
        let (status, json) = dev_session(
            &mock,
            &format!(r#"{{"email":"max@example.test","display_name":"{max_name}"}}"#),
        );
        assert_eq!(status, 200, "{json}");
        assert_eq!(json["owner"]["display_name"], max_name.as_str());

        // Five distinct accounts signed in seven times.
        let sessions = mock
            .requests()
            .iter()
            .filter(|request| request.path == "/api/v1/auth/dev-session" && request.status == 200)
            .count();
        assert_eq!(sessions, 7);
        assert_eq!(lock(&mock.state).owners.len(), 5);
    }

    #[test]
    fn dev_session_validates_the_body_before_any_account() {
        let mock = MockBackend::start().unwrap();
        let api = BackendApi::new(&mock.base_url()).unwrap();

        let invalid_email = "email must be a valid email address";
        let invalid_name = "display_name must be between 1 and 60 characters long";
        let long_name = "n".repeat(61);
        let long_name_body =
            format!(r#"{{"email":"x@example.test","display_name":"{long_name}"}}"#);
        for (body, message) in [
            (r#"{"email":"not-an-email"}"#, invalid_email),
            (r#"{"email":"x@localhost"}"#, invalid_email),
            (r#"{"email":"@example.test"}"#, invalid_email),
            (r#"{"email":"a b@example.test"}"#, invalid_email),
            (r#"{"email":""}"#, invalid_email),
            // The email is checked before the display name.
            (r#"{"email":"nope","display_name":"   "}"#, invalid_email),
            (
                r#"{"email":"x@example.test","display_name":"   "}"#,
                invalid_name,
            ),
            (
                r#"{"email":"x@example.test","display_name":""}"#,
                invalid_name,
            ),
            (long_name_body.as_str(), invalid_name),
            ("{}", "Missing required field: email"),
            (
                r#"{"display_name":"X","password":"x"}"#,
                "Missing required field: email",
            ),
            (
                r#"{"email":1}"#,
                "Invalid field email: expected string, got integer",
            ),
            (
                r#"{"email":null}"#,
                "Invalid field email: expected string, got null",
            ),
            (
                r#"{"email":"x@example.test","display_name":5}"#,
                "Invalid field display_name: expected string, got integer",
            ),
            (
                r#"{"email":"x@example.test","display_name":["X"]}"#,
                "Invalid field display_name: expected string, got array",
            ),
            ("[]", "Request body must be a JSON object"),
            ("{", "Request body must be valid JSON"),
        ] {
            let (status, json) = dev_session(&mock, body);
            assert_eq!(status, 400, "{body}");
            assert_eq!(json["error"], message, "{body}");
        }
        let response = raw(
            &mock,
            "POST",
            "/api/v1/auth/dev-session",
            &[("Content-Type", "text/plain")],
            r#"{"email":"x@example.test"}"#,
        );
        assert_eq!(response.status, 415, "{}", response.text);
        assert_eq!(response.text, r#"{"error":"Unsupported media type"}"#);
        assert_eq!(
            status_of(api.create_dev_session("x@example.test", Some(" "))),
            400
        );
        // Nothing was created.
        assert!(lock(&mock.state).owners.is_empty());
        assert!(lock(&mock.state).sessions.is_empty());

        // Password sign-in and registration are gone: 404, like any
        // unknown path.
        for path in ["/api/v1/auth/register", "/api/v1/auth/login"] {
            let response = raw(
                &mock,
                "POST",
                path,
                &[],
                r#"{"email":"x@example.test","password":"password1","display_name":"X"}"#,
            );
            assert_eq!(response.status, 404, "{path}");
            assert_eq!(response.text, r#"{"error":"Not found"}"#, "{path}");
        }
    }

    #[test]
    fn dev_session_is_404_with_a_hint_when_development_sign_in_is_off() {
        let mock = MockBackend::start().unwrap();
        mock.set_dev_auth_enabled(false);
        let api = BackendApi::new(&mock.base_url()).unwrap();

        // Before the body is even read.
        for body in [r#"{"email":"x@example.test"}"#, "{", "[]"] {
            let (status, json) = dev_session(&mock, body);
            assert_eq!(status, 404);
            assert_eq!(json, json!({"error": "Not found"}));
        }
        let error = api.create_ephemeral_owner("e2e").unwrap_err();
        assert!(
            matches!(error, ApiError::DevAuthDisabled { .. }),
            "{error:?}"
        );
        let message = error.to_string();
        assert!(
            message.starts_with("POST /api/v1/auth/dev-session: HTTP 404")
                && message.contains("DEV_AUTH_ENABLED=true"),
            "{message}"
        );
        assert!(lock(&mock.state).owners.is_empty());

        mock.set_dev_auth_enabled(true);
        assert!(api.create_ephemeral_owner("e2e").is_ok());
    }

    #[test]
    fn ephemeral_owners_never_collide_and_sessions_are_reused() {
        let mock = MockBackend::start().unwrap();
        let api = BackendApi::new(&mock.base_url()).unwrap();

        // Back-to-back ephemeral owners are distinct accounts.
        let first = api.create_ephemeral_owner("e2e").unwrap();
        let second = api.create_ephemeral_owner("e2e").unwrap();
        assert_ne!(first.session_token(), second.session_token());
        assert_eq!(lock(&mock.state).owners.len(), 2);
        assert!(
            lock(&mock.state)
                .owners
                .values()
                .all(|owner| owner.display_name == "host-sim e2e")
        );
        // A label is reduced to ASCII letters, digits and dashes.
        api.create_ephemeral_owner("Proxy Test!").unwrap();
        assert!(
            lock(&mock.state)
                .owners
                .keys()
                .any(|email| email.starts_with("host-sim-proxytest-"))
        );
        // An existing session is reused, not replaced.
        let reused = first.ensure_owner_session("e2e").unwrap();
        assert_eq!(reused.session_token(), first.session_token());
        let fresh = api.ensure_owner_session("e2e").unwrap();
        assert!(
            fresh
                .session_token()
                .is_some_and(SessionToken::is_well_formed)
        );
        let sessions = mock
            .requests()
            .iter()
            .filter(|request| request.path == "/api/v1/auth/dev-session" && request.status == 200)
            .count();
        assert_eq!(sessions, 4);
    }

    #[test]
    fn rfc3339_round_trip() {
        assert_eq!(rfc3339(1_797_258_600), "2026-12-14T14:30:00Z");
        assert_eq!(parse_rfc3339(&rfc3339(1_797_258_600)), Some(1_797_258_600));
    }

    #[test]
    fn battery_tiers_follow_the_backend() {
        assert_eq!(next_tier(Tier::Normal, 21), Tier::Normal);
        assert_eq!(next_tier(Tier::Normal, 20), Tier::Low);
        assert_eq!(next_tier(Tier::Normal, 10), Tier::Critical);
        assert_eq!(next_tier(Tier::Low, 24), Tier::Low);
        assert_eq!(next_tier(Tier::Low, 25), Tier::Normal);
        assert_eq!(next_tier(Tier::Critical, 14), Tier::Critical);
        assert_eq!(next_tier(Tier::Critical, 15), Tier::Low);
        assert_eq!(next_tier(Tier::Critical, 25), Tier::Normal);
    }

    #[test]
    fn distance_is_plausible() {
        let home = (-34.6037, -58.3816);
        let north = (-34.6037 + 0.0036, -58.3816);
        let d = haversine_m(home, north);
        assert!((d - 400.3).abs() < 1.0, "{d}");
    }
}
