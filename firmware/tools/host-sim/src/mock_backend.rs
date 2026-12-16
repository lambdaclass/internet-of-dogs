//! An in-process model of the pet-tracker backend on `127.0.0.1:0`, so the
//! end-to-end flow ([`crate::e2e`]) and its HTTP client run in `cargo test`
//! and `check-host.sh` without Docker.
//!
//! It implements the subset of `backend/` the collar flow touches, with the
//! same observable contract (status codes, JSON shapes and member order,
//! idempotency and alert rules):
//!
//! - `GET /health`
//! - `POST /api/v1/auth/register`: `email` (trimmed, lowercased,
//!   `local@domain.tld`), `password` (8..=128 bytes) and `display_name`
//!   (1..=60 characters after trimming), else `400`; `409` for a taken
//!   email; `201` with `{"owner":{...},"session_token":"pts_..."}`. No
//!   cookie, login or logout.
//! - Every `/api/v1/devices/*` route requires `Authorization: Bearer
//!   pts_...` of a registered owner: missing, malformed or unknown tokens,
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
use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use crate::backend_api::{SessionToken, parse_rfc3339};

/// Largest request accepted.
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
/// `recorded_at` may be at most this far in the future.
const MAX_CLOCK_SKEW_S: u64 = 300;
/// Longest accepted email, bytes (`owner.gleam`).
const MAX_EMAIL_BYTES: usize = 254;
/// Password length rules, bytes (`password.gleam`).
const PASSWORD_BYTES: std::ops::RangeInclusive<usize> = 8..=128;
/// Display name length rules, Unicode code points (`owner.gleam`).
const DISPLAY_NAME_CHARS: std::ops::RangeInclusive<usize> = 1..=60;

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
    state.lock().unwrap_or_else(PoisonError::into_inner)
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
        buf.extend_from_slice(chunk.get(..read).unwrap_or_default());
    };
    let head = String::from_utf8(buf.get(..head_end).unwrap_or_default().to_vec())
        .map_err(|_| invalid("non-UTF-8 head"))?;
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().unwrap_or_default().split(' ');
    let method = request_line.next().unwrap_or_default().to_owned();
    let target = request_line.next().unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    if length > MAX_REQUEST_BYTES {
        return Err(invalid("body too large"));
    }
    let mut body = buf.get(head_end + 4..).unwrap_or_default().to_vec();
    while body.len() < length {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(invalid("closed in the body"));
        }
        body.extend_from_slice(chunk.get(..read).unwrap_or_default());
    }
    body.truncate(length);
    Ok(Request {
        method,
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

fn error_json(message: &str) -> String {
    format!(r#"{{"error":{}}}"#, quote(message))
}

/// `web.unauthorized()`: the answer to a device route without a valid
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

/// `owner.validate_email`: the normalised email, if it is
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

fn quote(text: &str) -> String {
    Value::String(text.to_owned()).to_string()
}

fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn rfc3339(secs: u64) -> String {
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Inverse of [`crate::backend_api::days_from_civil`].
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = u32::try_from(day_of_year - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let month = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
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

/// `backend/src/pet_tracker/domain/battery.gleam`.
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

#[derive(Clone, Debug)]
struct Config {
    version: u64,
    ints: Vec<(&'static str, u64)>,
    mode: String,
}

const INT_FIELDS: [(&str, u64, u64, u64); 8] = [
    ("normal_interval_s", 300, 60, 3600),
    ("live_interval_s", 30, 15, 300),
    ("eco_interval_s", 900, 300, 7200),
    ("stationary_max_interval_s", 1800, 60, 7200),
    ("stationary_radius_m", 25, 5, 500),
    ("gnss_timeout_warm_s", 45, 10, 300),
    ("gnss_timeout_cold_s", 90, 10, 300),
    ("max_batches_per_wake", 8, 1, 32),
];

impl Config {
    fn new() -> Self {
        Self {
            version: 1,
            ints: INT_FIELDS
                .iter()
                .map(|(name, default, _, _)| (*name, *default))
                .collect(),
            mode: "normal".to_owned(),
        }
    }

    fn get(&self, name: &str) -> u64 {
        self.ints
            .iter()
            .find(|(key, _)| *key == name)
            .map_or(0, |(_, value)| *value)
    }

    fn cross_field_ok(&self) -> bool {
        self.get("live_interval_s") <= self.get("normal_interval_s")
            && self.get("normal_interval_s") <= self.get("eco_interval_s")
            && self.get("normal_interval_s") <= self.get("stationary_max_interval_s")
            && self.get("gnss_timeout_warm_s") <= self.get("gnss_timeout_cold_s")
    }

    /// `to_json` member order.
    fn to_json(&self, device_id: &str) -> String {
        let mut out = format!(
            r#"{{"device_id":"{device_id}","config_version":{},"tracking_mode":{}"#,
            self.version,
            quote(&self.mode)
        );
        for (name, value) in &self.ints {
            let _ = write!(out, r#","{name}":{value}"#);
        }
        out.push('}');
        out
    }
}

#[derive(Clone, Debug)]
struct Zone {
    id: String,
    name: String,
    center: (f64, f64),
    radius_m: f64,
}

#[derive(Clone, Debug)]
struct Point {
    recorded_at: u64,
    received_at: u64,
    latitude: f64,
    longitude: f64,
    altitude_m: Option<f64>,
    accuracy_m: Option<f64>,
    speed_mps: Option<f64>,
    battery_pct: Option<u8>,
    signal_rssi: Option<i64>,
}

fn opt<T: ToString>(value: Option<T>) -> String {
    value.map_or_else(|| "null".to_owned(), |value| value.to_string())
}

impl Point {
    fn to_json(&self, device_id: &str) -> String {
        format!(
            r#"{{"device_id":"{device_id}","recorded_at":"{}","received_at":"{}","latitude":{:?},"longitude":{:?},"altitude_m":{},"accuracy_m":{},"speed_mps":{},"battery_pct":{},"signal_rssi":{}}}"#,
            rfc3339(self.recorded_at),
            rfc3339(self.received_at),
            self.latitude,
            self.longitude,
            opt(self.altitude_m.map(|v| format!("{v:?}"))),
            opt(self.accuracy_m.map(|v| format!("{v:?}"))),
            opt(self.speed_mps.map(|v| format!("{v:?}"))),
            opt(self.battery_pct),
            opt(self.signal_rssi),
        )
    }
}

#[derive(Clone, Debug)]
struct Alert {
    id: String,
    zone_id: Option<String>,
    kind: &'static str,
    message: String,
    position: (f64, f64),
    recorded_at: u64,
    created_at: u64,
}

impl Alert {
    fn to_json(&self, device_id: &str) -> String {
        format!(
            r#"{{"id":"{}","device_id":"{device_id}","safe_zone_id":{},"alert_type":"{}","message":{},"latitude":{:?},"longitude":{:?},"recorded_at":"{}","created_at":"{}","acknowledged_at":null}}"#,
            self.id,
            opt(self.zone_id.as_deref().map(quote)),
            self.kind,
            quote(&self.message),
            self.position.0,
            self.position.1,
            rfc3339(self.recorded_at),
            rfc3339(self.created_at),
        )
    }
}

#[derive(Clone, Debug)]
struct Device {
    /// Id of the owner who created it.
    owner_id: String,
    name: String,
    token: String,
    config: Config,
    zones: Vec<Zone>,
    /// Per zone: (inside, `recorded_at` of the point that set it).
    zone_state: HashMap<String, (bool, u64)>,
    tier: Tier,
    tier_updated_at: Option<u64>,
    points: BTreeMap<u64, Point>,
    alerts: Vec<Alert>,
}

#[derive(Debug, Default)]
struct State {
    /// Registered owners: normalised email -> owner id.
    owners: BTreeMap<String, String>,
    /// Live sessions: `pts_` token -> owner id.
    sessions: HashMap<String, String>,
    devices: BTreeMap<String, Device>,
    hardware_ids: Vec<String>,
    counter: u64,
    log: Vec<LoggedRequest>,
}

type Response = (u16, String);

impl State {
    fn next_id(&mut self) -> String {
        self.counter += 1;
        let salt = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.subsec_nanos());
        format!(
            "{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}",
            salt,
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
            token.push_str(id.get(..16).unwrap_or("0000000000000000"));
        }
        token
    }

    fn handle(&mut self, request: &Request) -> Response {
        let segments: Vec<&str> = request.path.trim_matches('/').split('/').collect();
        let method = request.method.as_str();
        match (method, segments.as_slice()) {
            ("GET", ["health"]) => {
                return (200, r#"{"status":"ok","database":"connected"}"#.to_owned());
            }
            ("POST", ["api", "v1", "auth", "register"]) => return self.register(request),
            ("POST", ["api", "v1", "telemetry", "batch"]) => return self.batch(request),
            _ => {}
        }
        let ["api", "v1", "devices", route @ ..] = segments.as_slice() else {
            return (404, error_json("Not found"));
        };
        // Like `web.require_owner`: the session is checked before anything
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
    /// session (`web.authenticate`). Only well-formed `pts_` tokens are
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

    /// `POST /api/v1/auth/register` (`handlers/auth.gleam`): validated in
    /// the backend's order (email, display name, password).
    fn register(&mut self, request: &Request) -> Response {
        let body = match Self::json_body(request) {
            Ok(body) => body,
            Err(response) => return response,
        };
        let mut fields = Vec::with_capacity(3);
        for key in ["email", "password", "display_name"] {
            match body.get(key) {
                Some(Value::String(text)) => fields.push(text.as_str()),
                Some(_) => {
                    return (
                        400,
                        error_json(&format!("Invalid field {key}: expected String")),
                    );
                }
                None => return (400, error_json(&format!("Missing required field: {key}"))),
            }
        }
        let [email, password, display_name] = fields.as_slice() else {
            return (400, error_json("Invalid request body"));
        };
        let Some(email) = normalize_email(email) else {
            return (400, error_json("email must be a valid email address"));
        };
        let display_name = display_name.trim();
        if !DISPLAY_NAME_CHARS.contains(&display_name.chars().count()) {
            return (
                400,
                error_json("display_name must be between 1 and 60 characters long"),
            );
        }
        if !PASSWORD_BYTES.contains(&password.len()) {
            return (
                400,
                error_json("password must be between 8 and 128 bytes long"),
            );
        }
        if self.owners.contains_key(&email) {
            return (409, error_json("An account with this email already exists"));
        }
        let id = self.next_id();
        let token = self.next_secret("pts_");
        let body = format!(
            r#"{{"owner":{{"id":"{id}","email":{},"display_name":{},"created_at":"{}"}},"session_token":"{token}"}}"#,
            quote(&email),
            quote(display_name),
            rfc3339(now_s())
        );
        self.owners.insert(email, id.clone());
        self.sessions.insert(token, id);
        (201, body)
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
        self.hardware_ids.push(hardware_id.clone());
        let id = self.next_id();
        let token = self.next_secret("ptk_");
        let config = Config::new();
        let body = format!(
            r#"{{"device_token":"{token}","id":"{id}","name":{},"hardware_id":{},"created_at":"{}","has_token":true,"battery_tier":"normal","config":{}}}"#,
            quote(&name),
            quote(&hardware_id),
            rfc3339(now_s()),
            config.to_json(&id)
        );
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
        (201, body)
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
        let zone_id = self.next_id();
        let Some(device) = self.owned_mut(owner, id) else {
            return (404, error_json("Device not found"));
        };
        let zone = Zone {
            id: zone_id,
            name: name.to_owned(),
            center: (lat, lng),
            radius_m: radius,
        };
        let body = format!(
            r#"{{"id":"{}","device_id":"{id}","name":{},"center_lat":{lat:?},"center_lng":{lng:?},"radius_m":{radius:?},"active":true,"created_at":"{}"}}"#,
            zone.id,
            quote(&zone.name),
            rfc3339(now_s())
        );
        device.zones.push(zone);
        (201, body)
    }

    fn show_config(&self, owner: &str, id: &str) -> Response {
        match self.owned(owner, id) {
            Some(device) => (200, device.config.to_json(id)),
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
                "tracking_mode" => match value.as_str() {
                    Some(mode @ ("normal" | "live" | "eco")) => {
                        config.mode = mode.to_owned();
                        changed = true;
                    }
                    _ => {
                        return (
                            400,
                            error_json("tracking_mode must be one of: normal, live, eco"),
                        );
                    }
                },
                name => {
                    let Some((field, _, min, max)) =
                        INT_FIELDS.iter().find(|(field, ..)| *field == name)
                    else {
                        return (400, error_json(&format!("Unknown field: {name}")));
                    };
                    let Some(number) = value.as_u64().filter(|n| (*min..=*max).contains(n)) else {
                        return (400, error_json(&format!("Invalid field {name}")));
                    };
                    if let Some(slot) = config.ints.iter_mut().find(|(key, _)| key == field) {
                        slot.1 = number;
                    }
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
        if !config.cross_field_ok() {
            return (400, error_json("cross-field constraint violated"));
        }
        config.version += 1;
        device.config = config;
        (200, device.config.to_json(id))
    }

    fn rotate_token(&mut self, owner: &str, id: &str) -> Response {
        let token = self.next_secret("ptk_");
        let Some(device) = self.owned_mut(owner, id) else {
            return (404, error_json("Device not found"));
        };
        device.token.clone_from(&token);
        (
            200,
            format!(r#"{{"device_id":"{id}","device_token":"{token}"}}"#),
        )
    }

    fn history(&self, owner: &str, id: &str, request: &Request) -> Response {
        let Some(device) = self.owned(owner, id) else {
            return (404, error_json("Device not found"));
        };
        let limit = request
            .query("limit")
            .and_then(|limit| limit.parse::<usize>().ok())
            .unwrap_or(500);
        let points: Vec<String> = device
            .points
            .values()
            .take(limit)
            .map(|point| point.to_json(id))
            .collect();
        (
            200,
            format!(
                r#"{{"device_id":"{id}","count":{},"points":[{}]}}"#,
                points.len(),
                points.join(",")
            ),
        )
    }

    fn alerts(&self, owner: &str, id: &str) -> Response {
        let Some(device) = self.owned(owner, id) else {
            return (404, error_json("Device not found"));
        };
        let mut alerts: Vec<&Alert> = device.alerts.iter().collect();
        alerts.sort_by_key(|alert| std::cmp::Reverse(alert.recorded_at));
        let alerts: Vec<String> = alerts.iter().map(|alert| alert.to_json(id)).collect();
        (
            200,
            format!(r#"{{"device_id":"{id}","alerts":[{}]}}"#, alerts.join(",")),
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
            match parse_point(point, now) {
                Ok(point) => parsed.push(point),
                Err(message) => return (400, error_json(&format!("points[{index}]: {message}"))),
            }
        }
        let alert_ids: Vec<String> = (0..parsed.len() * 4).map(|_| self.next_id()).collect();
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
        for mut point in parsed {
            if device.points.contains_key(&point.recorded_at) {
                duplicates += 1;
                continue;
            }
            point.received_at = now;
            device.points.insert(point.recorded_at, point.clone());
            accepted.push(point);
        }
        let config = device.config.to_json(&device_id);
        if accepted.is_empty() {
            return (
                409,
                format!(
                    r#"{{"error":"All telemetry points in batch have already been received","accepted":0,"duplicates":{duplicates},"config":{config}}}"#
                ),
            );
        }

        let mut ids = alert_ids.into_iter();
        let mut triggered = Vec::new();
        for point in &accepted {
            let position = (point.latitude, point.longitude);
            for zone in &device.zones {
                let inside = haversine_m(position, zone.center) <= zone.radius_m;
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
                if let Some((kind, verb)) = transition {
                    triggered.push(Alert {
                        id: ids.next().unwrap_or_default(),
                        zone_id: Some(zone.id.clone()),
                        kind,
                        message: format!(
                            "{} {verb} safe zone '{}' ({:.1} m from center)",
                            device.name,
                            zone.name,
                            haversine_m(position, zone.center)
                        ),
                        position,
                        recorded_at: point.recorded_at,
                        created_at: now,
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
                if let Some((kind, word)) = alert {
                    triggered.push(Alert {
                        id: ids.next().unwrap_or_default(),
                        zone_id: None,
                        kind,
                        message: format!("{} battery is {word} ({pct}%)", device.name),
                        position,
                        recorded_at: point.recorded_at,
                        created_at: now,
                    });
                }
            }
        }
        device.alerts.extend(triggered.iter().cloned());

        let newest = accepted
            .iter()
            .max_by_key(|point| point.recorded_at)
            .map(|point| (point.latitude, point.longitude));
        let status: Vec<String> = newest
            .map(|position| {
                device
                    .zones
                    .iter()
                    .map(|zone| {
                        let distance = haversine_m(position, zone.center);
                        format!(
                            r#"{{"safe_zone_id":"{}","name":{},"inside":{},"distance_m":{:.2}}}"#,
                            zone.id,
                            quote(&zone.name),
                            distance <= zone.radius_m,
                            distance
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let rows: Vec<String> = accepted
            .iter()
            .map(|point| point.to_json(&device_id))
            .collect();
        let alerts: Vec<String> = triggered
            .iter()
            .map(|alert| alert.to_json(&device_id))
            .collect();
        (
            201,
            format!(
                r#"{{"accepted":{},"duplicates":{duplicates},"telemetry":[{}],"geofence_status":[{}],"alerts_triggered":[{}],"config":{config}}}"#,
                accepted.len(),
                rows.join(","),
                status.join(","),
                alerts.join(",")
            ),
        )
    }
}

fn parse_point(point: &Value, now: u64) -> Result<Point, String> {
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

    use super::*;
    use crate::backend_api::{ApiError, BackendApi, days_from_civil};
    use crate::http_client::HttpClient;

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
        let client = HttpClient::new(&mock.base_url()).unwrap();
        let post_device = |authorization: Option<&str>, hardware_id: &str| {
            let headers: Vec<(&str, &str)> = authorization
                .map(|value| vec![("Authorization", value)])
                .unwrap_or_default();
            let body = format!(r#"{{"name":"Rex","hardware_id":"{hardware_id}"}}"#);
            client
                .request("POST", "/api/v1/devices", &headers, Some(body.as_bytes()))
                .unwrap()
        };

        // No session at all.
        let response = post_device(None, "hw-1");
        assert_eq!(response.status, 401);
        assert_eq!(response.text(), r#"{"error":"Authentication required"}"#);
        assert_eq!(response.header("www-authenticate"), Some("Bearer"));
        let anonymous = BackendApi::new(&mock.base_url()).unwrap();
        assert_eq!(status_of(anonymous.create_device("Rex", "hw-1")), 401);

        // A registered owner creates the device.
        let alice = anonymous.register_ephemeral_owner("alice").unwrap();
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
        let patch = br#"{"tracking_mode":"live"}"#;
        for (method, path, body) in [
            ("GET", device("config"), None),
            ("PATCH", device("config"), Some(&patch[..])),
            ("GET", device("history"), None),
            ("GET", device("alerts"), None),
            ("POST", device("rotate-token"), None),
            (
                "POST",
                device("safe-zones"),
                Some(&br#"{"name":"Home","center_lat":1.0,"center_lng":2.0,"radius_m":150}"#[..]),
            ),
        ] {
            let response = client
                .request(method, &path, &[("Authorization", &collar)], body)
                .unwrap();
            assert_eq!(
                response.status, 401,
                "{method} {path} with the collar token"
            );
            let response = client.request(method, &path, &[], body).unwrap();
            assert_eq!(response.status, 401, "{method} {path} without a session");
        }

        // Another owner cannot see or touch it: 404, like a missing device.
        let bob = anonymous.register_ephemeral_owner("bob").unwrap();
        assert_ne!(bob.session_token(), alice.session_token());
        assert_eq!(status_of(bob.get_config(&created.id)), 404);
        assert_eq!(
            status_of(bob.patch_config(&created.id, &serde_json::json!({"tracking_mode": "eco"}))),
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
        assert_eq!(config["config_version"], 1);
        assert_eq!(config["tracking_mode"], "normal");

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

    #[test]
    fn registration_validates_and_rejects_duplicate_emails() {
        let mock = MockBackend::start().unwrap();
        let api = BackendApi::new(&mock.base_url()).unwrap();
        let client = HttpClient::new(&mock.base_url()).unwrap();

        // The response shape and member order of `session_response`.
        let response = client
            .request(
                "POST",
                "/api/v1/auth/register",
                &[],
                Some(br#"{"email":" Ana@Example.TEST ","password":"password1","display_name":" Ana "}"#),
            )
            .unwrap();
        assert_eq!(response.status, 201, "{}", response.text());
        let text = response.text();
        assert!(text.starts_with(r#"{"owner":{"id":""#), "{text}");
        assert!(
            text.contains(r#"","email":"ana@example.test","display_name":"Ana","created_at":""#),
            "{text}"
        );
        assert!(text.contains(r#"Z"},"session_token":"pts_"#), "{text}");
        let body: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(body["owner"]["email"], "ana@example.test");
        assert_eq!(body["owner"]["display_name"], "Ana");
        let token = SessionToken::new(body["session_token"].as_str().unwrap().to_owned());
        assert!(token.is_well_formed());

        // The same email, normalised, is taken.
        assert_eq!(
            status_of(api.register_owner("ana@example.test", "password2", "Ana 2")),
            409
        );
        // Length and shape rules.
        let long_password = "p".repeat(129);
        let long_name = "n".repeat(61);
        for (email, password, display_name) in [
            ("not-an-email", "password1", "X"),
            ("x@localhost", "password1", "X"),
            ("@example.test", "password1", "X"),
            ("a b@example.test", "password1", "X"),
            ("x@example.test", "short77", "X"),
            ("x@example.test", long_password.as_str(), "X"),
            ("x@example.test", "password1", "   "),
            ("x@example.test", "password1", long_name.as_str()),
        ] {
            assert_eq!(
                status_of(api.register_owner(email, password, display_name)),
                400,
                "{email:?} {password:?} {display_name:?}"
            );
        }
        for body in [
            &br#"{"email":"x@example.test","password":"password1"}"#[..],
            br#"{"email":"x@example.test","password":12345678,"display_name":"X"}"#,
        ] {
            let response = client
                .request("POST", "/api/v1/auth/register", &[], Some(body))
                .unwrap();
            assert_eq!(response.status, 400, "{}", response.text());
        }
        // The limits themselves pass; names count characters, not bytes.
        let max_password = "p".repeat(128);
        let max_name = "ñ".repeat(60);
        assert!(
            api.register_owner("min@example.test", "eight888", "M")
                .unwrap()
                .is_well_formed()
        );
        assert!(
            api.register_owner("max@example.test", &max_password, &max_name)
                .unwrap()
                .is_well_formed()
        );

        // Back-to-back ephemeral owners never collide.
        let first = api.register_ephemeral_owner("e2e").unwrap();
        let second = api.register_ephemeral_owner("e2e").unwrap();
        assert_ne!(first.session_token(), second.session_token());
        // An existing session is reused, not replaced.
        let reused = first.ensure_owner_session("e2e").unwrap();
        assert_eq!(reused.session_token(), first.session_token());
        let registers = mock
            .requests()
            .iter()
            .filter(|request| request.path == "/api/v1/auth/register" && request.status == 201)
            .count();
        assert_eq!(registers, 5);
    }

    #[test]
    fn civil_round_trip() {
        for days in [-1, 0, 1, 10_957, 19_723, 20_801, 60_000] {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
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
