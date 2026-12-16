//! A real, seeded, fault-injecting HTTP/1.1 reverse proxy.
//!
//! [`Proxy::start`] listens on `127.0.0.1:0` (a background thread, stopped
//! and joined on drop) and forwards to the upstream backend with
//! [`HttpClient`]. The collar's bridged uplink sends its real
//! `POST /api/v1/telemetry/batch` requests here; every other request is
//! passed through untouched.
//!
//! Each batch request gets one [`ProxyAction`], drawn from
//! `Rng::derive(seed, PROXY, request_seq)` under the fault regime of the
//! current wake ([`ProxyController::begin_wake`]). The collar blocks on its
//! request while the proxy handles it, and the harness only touches the
//! proxy between requests, so there is no race and no `sleep`: the same
//! seed yields the same actions in the same order.
//!
//! Collar requests keep their own `Authorization` (the collar's `ptk_`
//! token). The configuration `PATCH`es the proxy runs itself
//! ([`ProxyAction::PatchBeforeForward`]) carry the owner session given to
//! [`Proxy::start`] (`Authorization: Bearer pts_...`), which is never
//! logged, traced or forwarded on collar requests.
//!
//! The proxy keeps the commit log the oracle needs: every request that
//! reached the upstream (inline, or released later from
//! [`ProxyController::flush_due`]), its points, and the upstream's real
//! status and counts, in upstream order.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::Value;

use super::prng::Rng;
use super::workload::{ConfigPatch, PatchEvent, UplinkFaults, random_patch, stream};
use crate::backend_api::{SessionToken, parse_rfc3339, redact_tokens};
use crate::http_client::{HttpClient, HttpError, HttpResponse};

/// The batch upload path.
pub const BATCH_PATH: &str = "/api/v1/telemetry/batch";
/// Largest request accepted from the collar.
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
/// Body of the synthetic gateway timeout.
const GATEWAY_TIMEOUT_BODY: &[u8] = br#"{"error":"upstream request timeout"}"#;

/// What the proxy does with one batch request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyAction {
    /// Forward verbatim; return the upstream's answer verbatim.
    Forward,
    /// Close the connection without contacting the upstream.
    Drop,
    /// Forward (the upstream commits), discard its answer, return `504`.
    ResponseLost504,
    /// Answer `code` without contacting the upstream (`429` carries
    /// `Retry-After: 30`).
    InjectStatus(u16),
    /// Answer `504` now; forward the request at the start of
    /// `release_wake`.
    HoldForReorder {
        /// Wake whose start releases the request.
        release_wake: usize,
    },
    /// Answer a relay `201` now (a store-and-forward gateway that
    /// acknowledges before delivering); forward at the start of
    /// `release_wake`. Only for batches the relay can validate (no
    /// future-dated point); others are forwarded.
    StoreAndForward {
        /// Wake whose start releases the request.
        release_wake: usize,
    },
    /// Forward now, and forward a copy again at the start of
    /// `release_wake`.
    ForwardAndDuplicateLate {
        /// Wake whose start replays the copy.
        release_wake: usize,
    },
    /// `PATCH` the device configuration, then forward: the answer
    /// piggybacks the new version. On the second or later request of a wake
    /// this is a patch between batches.
    PatchBeforeForward {
        /// The patch body.
        patch: ConfigPatch,
    },
}

impl fmt::Display for ProxyAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Forward => f.write_str("forward"),
            Self::Drop => f.write_str("drop"),
            Self::ResponseLost504 => f.write_str("lost504"),
            Self::InjectStatus(code) => write!(f, "inject:{code}"),
            Self::HoldForReorder { release_wake } => write!(f, "hold504->w{release_wake}"),
            Self::StoreAndForward { release_wake } => write!(f, "relay201->w{release_wake}"),
            Self::ForwardAndDuplicateLate { release_wake } => {
                write!(f, "dup-late->w{release_wake}")
            }
            Self::PatchBeforeForward { .. } => f.write_str("patch+forward"),
        }
    }
}

/// Why a request is held for later delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldKind {
    /// [`ProxyAction::HoldForReorder`].
    Hold,
    /// [`ProxyAction::StoreAndForward`].
    Relay,
    /// [`ProxyAction::ForwardAndDuplicateLate`].
    DuplicateLate,
}

impl fmt::Display for HeldKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Hold => "hold",
            Self::Relay => "relay",
            Self::DuplicateLate => "dup-late",
        })
    }
}

/// One point of a batch body, as sent on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WirePoint {
    /// `recorded_at`, Unix seconds.
    pub recorded_at: u32,
    /// Latitude, microdegrees (rounded).
    pub lat_microdeg: i32,
    /// Longitude, microdegrees (rounded).
    pub lon_microdeg: i32,
    /// `battery_pct`.
    pub battery_pct: Option<u8>,
}

/// Degrees to microdegrees, rounded to the nearest.
#[must_use]
pub fn microdegrees(degrees: f64) -> i32 {
    // Saturating float-to-int conversion; coordinates are within +-180.
    (degrees * 1e6).round() as i32
}

/// The points of a `POST /api/v1/telemetry/batch` body, `None` if it is
/// not one.
#[must_use]
pub fn parse_batch_points(body: &[u8]) -> Option<Vec<WirePoint>> {
    let value: Value = serde_json::from_slice(body).ok()?;
    value
        .get("points")?
        .as_array()?
        .iter()
        .map(|point| {
            Some(WirePoint {
                recorded_at: point
                    .get("recorded_at")
                    .and_then(Value::as_str)
                    .and_then(parse_rfc3339)?,
                lat_microdeg: microdegrees(point.get("latitude")?.as_f64()?),
                lon_microdeg: microdegrees(point.get("longitude")?.as_f64()?),
                battery_pct: point
                    .get("battery_pct")
                    .and_then(Value::as_u64)
                    .and_then(|pct| u8::try_from(pct).ok()),
            })
        })
        .collect()
}

/// A batch request that reached the upstream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// Position in upstream order (1-based).
    pub upstream_seq: u64,
    /// The collar request it carries.
    pub origin_seq: u64,
    /// Wake during which it reached the upstream.
    pub wake: usize,
    /// Delivered late, from the held queue.
    pub released: bool,
    /// The points, in body order.
    pub points: Vec<WirePoint>,
    /// The upstream's status.
    pub status: u16,
    /// `accepted` of the upstream's answer.
    pub accepted: Option<u64>,
    /// `duplicates` of the upstream's answer.
    pub duplicates: Option<u64>,
}

/// One batch request of the collar, as handled by the proxy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyExchange {
    /// Request sequence number (1-based, over the whole run).
    pub seq: u64,
    /// Wake.
    pub wake: usize,
    /// 1-based position among the wake's batch requests.
    pub batch_in_wake: u32,
    /// Points in the body.
    pub points: usize,
    /// What the proxy did.
    pub action: ProxyAction,
    /// The upstream's status (`None`: not contacted).
    pub backend_status: Option<u16>,
    /// The status the collar got (`None`: connection dropped).
    pub collar_status: Option<u16>,
}

/// A held request delivered to the upstream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// Wake at whose start it was delivered.
    pub wake: usize,
    /// The collar request it carries.
    pub origin_seq: u64,
    /// Why it was held.
    pub kind: HeldKind,
    /// The wake it was scheduled for.
    pub release_wake: usize,
    /// Points in the body.
    pub points: usize,
    /// The upstream's status (`None`: transport failure).
    pub backend_status: Option<u16>,
}

/// The fault regime of one wake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WakeRegime {
    /// Wake number.
    pub wake: usize,
    /// Answer every batch request with this status.
    pub storm: Option<u16>,
    /// Per-request fault probabilities.
    pub faults: UplinkFaults,
}

/// How many times each action ran.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActionCounts {
    /// Batch requests handled.
    pub requests: u64,
    /// [`ProxyAction::Forward`].
    pub forward: u64,
    /// [`ProxyAction::Drop`].
    pub drop: u64,
    /// [`ProxyAction::ResponseLost504`].
    pub lost504: u64,
    /// [`ProxyAction::InjectStatus`] (storms included).
    pub injected: u64,
    /// [`ProxyAction::HoldForReorder`].
    pub hold: u64,
    /// [`ProxyAction::StoreAndForward`].
    pub relay: u64,
    /// [`ProxyAction::ForwardAndDuplicateLate`].
    pub dup_late: u64,
    /// [`ProxyAction::PatchBeforeForward`].
    pub patch_before: u64,
    /// ... of which on the second or later request of a wake.
    pub patch_between_batches: u64,
    /// Held requests delivered late.
    pub released: u64,
}

impl ActionCounts {
    /// Adds `other`.
    pub fn add(&mut self, other: &Self) {
        self.requests += other.requests;
        self.forward += other.forward;
        self.drop += other.drop;
        self.lost504 += other.lost504;
        self.injected += other.injected;
        self.hold += other.hold;
        self.relay += other.relay;
        self.dup_late += other.dup_late;
        self.patch_before += other.patch_before;
        self.patch_between_batches += other.patch_between_batches;
        self.released += other.released;
    }
}

struct Held {
    origin_seq: u64,
    release_wake: usize,
    kind: HeldKind,
    authorization: Option<String>,
    body: Vec<u8>,
    points: usize,
}

struct ProxyState {
    seed: u64,
    upstream: HttpClient,
    /// Presented on the proxy's own `PATCH .../config` calls.
    owner_session: Option<SessionToken>,
    relay_horizon: u32,
    device_id: Option<String>,
    regime: WakeRegime,
    seq: u64,
    batch_in_wake: u32,
    upstream_seq: u64,
    exchanges: Vec<ProxyExchange>,
    held: Vec<Held>,
    commits: Vec<Commit>,
    patches: Vec<PatchEvent>,
    errors: Vec<String>,
    counts: ActionCounts,
}

impl ProxyState {
    fn decide(&self, seq: u64, relayable: bool) -> ProxyAction {
        if let Some(status) = self.regime.storm {
            return ProxyAction::InjectStatus(status);
        }
        let mut rng = Rng::derive(self.seed, stream::PROXY, seq);
        let roll = rng.gen_range_u32(0..=99);
        let faults = self.regime.faults;
        let wake = self.regime.wake;
        let order = [
            faults.status_pct,
            faults.drop_pct,
            faults.lost_pct,
            faults.hold_pct,
            faults.relay_pct,
            faults.dup_late_pct,
            faults.patch_pct,
        ];
        let mut edge = 0_u32;
        let mut picked = None;
        for (index, pct) in order.into_iter().enumerate() {
            edge += u32::from(pct);
            if roll < edge {
                picked = Some(index);
                break;
            }
        }
        let later = |rng: &mut Rng| wake + rng.gen_range_usize(1..=4);
        match picked {
            Some(0) => {
                ProxyAction::InjectStatus(rng.choose(&[500, 502, 503, 429]).copied().unwrap_or(503))
            }
            Some(1) => ProxyAction::Drop,
            Some(2) => ProxyAction::ResponseLost504,
            Some(3) => ProxyAction::HoldForReorder {
                release_wake: later(&mut rng),
            },
            Some(4) if relayable => ProxyAction::StoreAndForward {
                release_wake: later(&mut rng),
            },
            Some(5) => ProxyAction::ForwardAndDuplicateLate {
                release_wake: later(&mut rng),
            },
            Some(6) => ProxyAction::PatchBeforeForward {
                patch: random_patch(&mut rng),
            },
            _ => ProxyAction::Forward,
        }
    }

    fn count(&mut self, action: &ProxyAction, batch_in_wake: u32) {
        let counts = &mut self.counts;
        counts.requests += 1;
        match action {
            ProxyAction::Forward => counts.forward += 1,
            ProxyAction::Drop => counts.drop += 1,
            ProxyAction::ResponseLost504 => counts.lost504 += 1,
            ProxyAction::InjectStatus(_) => counts.injected += 1,
            ProxyAction::HoldForReorder { .. } => counts.hold += 1,
            ProxyAction::StoreAndForward { .. } => counts.relay += 1,
            ProxyAction::ForwardAndDuplicateLate { .. } => counts.dup_late += 1,
            ProxyAction::PatchBeforeForward { .. } => {
                counts.patch_before += 1;
                if batch_in_wake > 1 {
                    counts.patch_between_batches += 1;
                }
            }
        }
    }

    fn record_commit(
        &mut self,
        origin_seq: u64,
        released: bool,
        points: Vec<WirePoint>,
        response: &HttpResponse,
    ) {
        self.upstream_seq += 1;
        let (accepted, duplicates) = answer_counts(&response.body);
        self.commits.push(Commit {
            upstream_seq: self.upstream_seq,
            origin_seq,
            wake: self.regime.wake,
            released,
            points,
            status: response.status,
            accepted,
            duplicates,
        });
    }
}

fn answer_counts(body: &[u8]) -> (Option<u64>, Option<u64>) {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return (None, None);
    };
    (
        value.get("accepted").and_then(Value::as_u64),
        value.get("duplicates").and_then(Value::as_u64),
    )
}

fn lock(state: &Mutex<ProxyState>) -> MutexGuard<'_, ProxyState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shared handle on the proxy's state, used by the harness between
/// requests.
#[derive(Clone)]
pub struct ProxyController {
    state: Arc<Mutex<ProxyState>>,
}

impl fmt::Debug for ProxyController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ProxyController")
    }
}

impl ProxyController {
    /// The device whose configuration [`ProxyAction::PatchBeforeForward`]
    /// patches.
    pub fn set_device(&self, device_id: &str) {
        lock(&self.state).device_id = Some(device_id.to_owned());
    }

    /// Enters a wake: its fault regime applies to the following requests.
    pub fn begin_wake(&self, regime: WakeRegime) {
        let mut state = lock(&self.state);
        state.regime = regime;
        state.batch_in_wake = 0;
    }

    /// Exchanges handled since the last call.
    #[must_use]
    pub fn take_exchanges(&self) -> Vec<ProxyExchange> {
        std::mem::take(&mut lock(&self.state).exchanges)
    }

    /// Upstream commits since the last call, in upstream order.
    #[must_use]
    pub fn take_commits(&self) -> Vec<Commit> {
        std::mem::take(&mut lock(&self.state).commits)
    }

    /// Configuration patches the proxy ran since the last call.
    #[must_use]
    pub fn take_patches(&self) -> Vec<PatchEvent> {
        std::mem::take(&mut lock(&self.state).patches)
    }

    /// Harness failures (upstream unreachable, a patch rejected) since the
    /// last call. Any is fatal for the run.
    #[must_use]
    pub fn take_errors(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.state).errors)
    }

    /// Requests still held for later delivery.
    #[must_use]
    pub fn held_len(&self) -> usize {
        lock(&self.state).held.len()
    }

    /// Action counters so far.
    #[must_use]
    pub fn counts(&self) -> ActionCounts {
        lock(&self.state).counts
    }

    /// Delivers every held request due at `wake` (`release_wake <= wake`),
    /// in the order they were held.
    pub fn flush_due(&self, wake: usize) -> Vec<Release> {
        self.release(wake, false)
    }

    /// Delivers every held request, due or not.
    pub fn flush_all(&self, wake: usize) -> Vec<Release> {
        self.release(wake, true)
    }

    fn release(&self, wake: usize, all: bool) -> Vec<Release> {
        let (due, upstream) = {
            let mut state = lock(&self.state);
            let (due, keep): (Vec<Held>, Vec<Held>) = std::mem::take(&mut state.held)
                .into_iter()
                .partition(|held| all || held.release_wake <= wake);
            state.held = keep;
            (due, state.upstream.clone())
        };
        let mut releases = Vec::with_capacity(due.len());
        for held in due {
            let points = parse_batch_points(&held.body).unwrap_or_default();
            let result = forward_batch(&upstream, held.authorization.as_deref(), &held.body);
            let mut state = lock(&self.state);
            state.counts.released += 1;
            let backend_status = match result {
                Ok(response) => {
                    state.record_commit(held.origin_seq, true, points, &response);
                    Some(response.status)
                }
                Err(error) => {
                    state
                        .errors
                        .push(format!("releasing request {}: {error}", held.origin_seq));
                    None
                }
            };
            releases.push(Release {
                wake,
                origin_seq: held.origin_seq,
                kind: held.kind,
                release_wake: held.release_wake,
                points: held.points,
                backend_status,
            });
        }
        releases
    }
}

/// The running proxy. Stops (and joins its thread) when dropped.
#[derive(Debug)]
pub struct Proxy {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    controller: ProxyController,
    thread: Option<JoinHandle<()>>,
}

impl Proxy {
    /// Binds `127.0.0.1:0` and proxies to `upstream_url`. Batches holding a
    /// point recorded after `relay_horizon` are never relayed (a relay
    /// validates what it acknowledges). [`ProxyAction::PatchBeforeForward`]
    /// patches as the owner of `owner_session` (without one, the backend
    /// answers `401` and the patch is a harness error).
    ///
    /// # Errors
    ///
    /// The URL is invalid, or the socket could not be bound.
    pub fn start(
        upstream_url: &str,
        owner_session: Option<SessionToken>,
        seed: u64,
        relay_horizon: u32,
    ) -> io::Result<Self> {
        let upstream = HttpClient::new(upstream_url)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.to_string()))?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(ProxyState {
            seed,
            upstream,
            owner_session,
            relay_horizon,
            device_id: None,
            regime: WakeRegime {
                wake: 0,
                storm: None,
                faults: UplinkFaults::NONE,
            },
            seq: 0,
            batch_in_wake: 0,
            upstream_seq: 0,
            exchanges: Vec::new(),
            held: Vec::new(),
            commits: Vec::new(),
            patches: Vec::new(),
            errors: Vec::new(),
            counts: ActionCounts::default(),
        }));
        let thread = {
            let stop = Arc::clone(&stop);
            let state = Arc::clone(&state);
            thread::Builder::new()
                .name("vopr-proxy".to_owned())
                .spawn(move || serve(&listener, &stop, &state))?
        };
        Ok(Self {
            addr,
            stop,
            controller: ProxyController { state },
            thread: Some(thread),
        })
    }

    /// `http://127.0.0.1:<port>`.
    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// The control handle.
    #[must_use]
    pub fn controller(&self) -> ProxyController {
        self.controller.clone()
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Unblock `accept`.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(listener: &TcpListener, stop: &AtomicBool, state: &Mutex<ProxyState>) {
    for stream in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if let Ok(stream) = stream {
            handle_connection(stream, state);
        }
    }
}

struct Request {
    method: String,
    target: String,
    authorization: Option<String>,
    body: Vec<u8>,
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
    let target = request_line.next().unwrap_or_default().to_owned();
    let mut length = 0;
    let mut authorization = None;
    for (name, value) in lines.filter_map(|line| line.split_once(':')) {
        let (name, value) = (name.trim(), value.trim());
        if name.eq_ignore_ascii_case("content-length") {
            length = value
                .parse::<usize>()
                .map_err(|_| invalid("bad content-length"))?;
        } else if name.eq_ignore_ascii_case("authorization") {
            authorization = Some(value.to_owned());
        }
    }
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
        target,
        authorization,
        body,
    })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Status",
    }
}

fn write_response(stream: &mut TcpStream, status: u16, body: &[u8]) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\ncontent-type: application/json; charset=utf-8\r\n\
         content-length: {}\r\nconnection: close\r\n",
        reason(status),
        body.len()
    );
    if status == 429 {
        head.push_str("retry-after: 30\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn forward_batch(
    upstream: &HttpClient,
    authorization: Option<&str>,
    body: &[u8],
) -> Result<HttpResponse, HttpError> {
    let headers: Vec<(&str, &str)> = authorization
        .map(|value| vec![("Authorization", value)])
        .unwrap_or_default();
    upstream.request("POST", BATCH_PATH, &headers, Some(body))
}

fn handle_connection(mut stream: TcpStream, state: &Mutex<ProxyState>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let request = match read_request(&mut stream) {
        Ok(request) => request,
        Err(_) => {
            let _ = write_response(&mut stream, 400, br#"{"error":"Bad request"}"#);
            return;
        }
    };
    if request.method == "POST" && request.target == BATCH_PATH {
        handle_batch(stream, &request, state);
    } else {
        passthrough(stream, &request, state);
    }
}

fn passthrough(mut stream: TcpStream, request: &Request, state: &Mutex<ProxyState>) {
    let upstream = lock(state).upstream.clone();
    let headers: Vec<(&str, &str)> = request
        .authorization
        .as_deref()
        .map(|value| vec![("Authorization", value)])
        .unwrap_or_default();
    let body = (!request.body.is_empty()).then_some(request.body.as_slice());
    match upstream.request(&request.method, &request.target, &headers, body) {
        Ok(response) => {
            let _ = write_response(&mut stream, response.status, &response.body);
        }
        Err(error) => {
            lock(state)
                .errors
                .push(format!("{} {}: {error}", request.method, request.target));
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

fn handle_batch(mut stream: TcpStream, request: &Request, state: &Mutex<ProxyState>) {
    let points = parse_batch_points(&request.body).unwrap_or_default();
    let (seq, wake, batch_in_wake, action, upstream, device_id, owner_session) = {
        let mut state = lock(state);
        state.seq += 1;
        state.batch_in_wake += 1;
        let seq = state.seq;
        let batch_in_wake = state.batch_in_wake;
        let horizon = state.relay_horizon;
        let relayable = points.iter().all(|point| point.recorded_at <= horizon);
        let action = state.decide(seq, relayable);
        state.count(&action, batch_in_wake);
        (
            seq,
            state.regime.wake,
            batch_in_wake,
            action,
            state.upstream.clone(),
            state.device_id.clone(),
            state.owner_session.clone(),
        )
    };
    let authorization = request.authorization.as_deref();
    let body = request.body.as_slice();

    // The upstream round trip(s), outside the lock.
    let mut backend: Option<HttpResponse> = None;
    let mut failure: Option<String> = None;
    let mut patch_event = None;
    let forwards = !matches!(
        action,
        ProxyAction::Drop
            | ProxyAction::InjectStatus(_)
            | ProxyAction::HoldForReorder { .. }
            | ProxyAction::StoreAndForward { .. }
    );
    if let ProxyAction::PatchBeforeForward { patch } = &action {
        match run_patch(
            &upstream,
            owner_session.as_ref(),
            device_id.as_deref(),
            patch,
        ) {
            Ok(version) => {
                patch_event = Some(PatchEvent {
                    wake,
                    trigger: format!("before-forward:seq={seq}:batch={batch_in_wake}"),
                    version,
                    patch: patch.clone(),
                });
            }
            Err(error) => failure = Some(error),
        }
    }
    if forwards && failure.is_none() {
        match forward_batch(&upstream, authorization, body) {
            Ok(response) => backend = Some(response),
            Err(error) => failure = Some(format!("POST {BATCH_PATH} (seq {seq}): {error}")),
        }
    }

    // What the collar sees.
    let reply: Option<(u16, Vec<u8>)> = if failure.is_some() {
        None
    } else {
        match &action {
            ProxyAction::Drop => None,
            ProxyAction::InjectStatus(code) => Some((
                *code,
                format!(r#"{{"error":"injected {code}"}}"#).into_bytes(),
            )),
            ProxyAction::ResponseLost504 | ProxyAction::HoldForReorder { .. } => {
                Some((504, GATEWAY_TIMEOUT_BODY.to_vec()))
            }
            ProxyAction::StoreAndForward { .. } => Some((
                201,
                format!(
                    r#"{{"accepted":{},"duplicates":0,"relayed":true}}"#,
                    points.len()
                )
                .into_bytes(),
            )),
            ProxyAction::Forward
            | ProxyAction::ForwardAndDuplicateLate { .. }
            | ProxyAction::PatchBeforeForward { .. } => backend
                .as_ref()
                .map(|response| (response.status, response.body.clone())),
        }
    };

    {
        let mut state = lock(state);
        if let Some(error) = failure {
            state.errors.push(error);
        }
        if let Some(event) = patch_event {
            state.patches.push(event);
        }
        if let Some(response) = &backend {
            state.record_commit(seq, false, points.clone(), response);
        }
        let held_kind = match &action {
            ProxyAction::HoldForReorder { release_wake } => Some((HeldKind::Hold, *release_wake)),
            ProxyAction::StoreAndForward { release_wake } => Some((HeldKind::Relay, *release_wake)),
            ProxyAction::ForwardAndDuplicateLate { release_wake } if backend.is_some() => {
                Some((HeldKind::DuplicateLate, *release_wake))
            }
            _ => None,
        };
        if let Some((kind, release_wake)) = held_kind {
            state.held.push(Held {
                origin_seq: seq,
                release_wake,
                kind,
                authorization: request.authorization.clone(),
                body: request.body.clone(),
                points: points.len(),
            });
        }
        // Recorded before the collar sees anything, so the harness always
        // finds it once its request returns.
        state.exchanges.push(ProxyExchange {
            seq,
            wake,
            batch_in_wake,
            points: points.len(),
            action,
            backend_status: backend.as_ref().map(|response| response.status),
            collar_status: reply.as_ref().map(|(status, _)| *status),
        });
    }

    match reply {
        Some((status, body)) => {
            let _ = write_response(&mut stream, status, &body);
        }
        None => {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

fn run_patch(
    upstream: &HttpClient,
    owner_session: Option<&SessionToken>,
    device_id: Option<&str>,
    patch: &ConfigPatch,
) -> Result<u32, String> {
    let device_id = device_id.ok_or("PATCH before forward: no device set")?;
    let path = format!("/api/v1/devices/{device_id}/config");
    let body = patch.to_json().to_string();
    let authorization = owner_session.map(|token| format!("Bearer {}", token.expose()));
    let headers: Vec<(&str, &str)> = authorization
        .as_deref()
        .map(|value| vec![("Authorization", value)])
        .unwrap_or_default();
    let response = upstream
        .request("PATCH", &path, &headers, Some(body.as_bytes()))
        .map_err(|error| format!("PATCH /api/v1/devices/:id/config: {error}"))?;
    if response.status != 200 {
        return Err(format!(
            "PATCH /api/v1/devices/:id/config {patch}: HTTP {} {}",
            response.status,
            redact_tokens(&response.text())
        ));
    }
    serde_json::from_slice::<Value>(&response.body)
        .ok()
        .and_then(|value| value.get("config_version").and_then(Value::as_u64))
        .and_then(|version| u32::try_from(version).ok())
        .ok_or_else(|| "PATCH answer without config_version".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend_api::BackendApi;
    use crate::mock_backend::MockBackend;

    /// One collar batch through a proxy whose every request is
    /// [`ProxyAction::PatchBeforeForward`]: the controller, the status the
    /// collar saw (`0`: none) and the device's `config_version` afterwards.
    fn patch_before_forward(owner_session: bool) -> (ProxyController, u16, String) {
        let mock = MockBackend::start().unwrap();
        let owner = BackendApi::new(&mock.base_url())
            .unwrap()
            .register_ephemeral_owner("proxy-test")
            .unwrap();
        let device = owner.create_device("Rex", "hw-proxy").unwrap();
        let session = owner_session.then(|| owner.session_token().unwrap().clone());
        let proxy = Proxy::start(&mock.base_url(), session, 7, u32::MAX).unwrap();
        let controller = proxy.controller();
        controller.set_device(&device.id);
        controller.begin_wake(WakeRegime {
            wake: 1,
            storm: None,
            faults: UplinkFaults {
                patch_pct: 100,
                ..UplinkFaults::NONE
            },
        });
        let body = format!(
            r#"{{"device_id":"{}","points":[{{"recorded_at":"2026-04-01T00:00:00Z","latitude":1.0,"longitude":2.0}}]}}"#,
            device.id
        );
        let collar = format!("Bearer {}", device.token.expose());
        let status = HttpClient::new(&proxy.base_url())
            .unwrap()
            .request(
                "POST",
                BATCH_PATH,
                &[("Authorization", &collar)],
                Some(body.as_bytes()),
            )
            .map_or(0, |response| response.status);
        let version = owner.get_config(&device.id).unwrap()["config_version"].to_string();
        // Keep the mock alive until the checks above ran.
        drop(proxy);
        drop(mock);
        (controller, status, version)
    }

    #[test]
    fn patch_before_forward_acts_as_the_owner() {
        let (controller, status, version) = patch_before_forward(true);
        assert!(controller.take_errors().is_empty());
        let patches = controller.take_patches();
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].version, 2);
        assert_eq!(version, "2");
        // The batch was forwarded with the collar token after the patch.
        assert_eq!(status, 201);
        let commits = controller.take_commits();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].status, 201);
        assert_eq!(controller.counts().patch_before, 1);
    }

    #[test]
    fn patch_before_forward_without_a_session_is_a_harness_error() {
        let (controller, status, version) = patch_before_forward(false);
        let errors = controller.take_errors();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("HTTP 401"), "{errors:?}");
        assert!(!errors[0].contains("pts_"), "{errors:?}");
        assert!(controller.take_patches().is_empty());
        assert_eq!(version, "1");
        // The collar saw a transport failure, and nothing was committed.
        assert_eq!(status, 0);
        assert!(controller.take_commits().is_empty());
    }

    #[test]
    fn batch_points_parse() {
        let body = br#"{"device_id":"x","points":[{"recorded_at":"2026-04-01T00:00:02Z","latitude":-34.6037,"longitude":-58.3816,"battery_pct":82},{"recorded_at":"2026-04-01T00:05:00Z","latitude":-34.6,"longitude":-58.38}]}"#;
        let points = parse_batch_points(body).unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].recorded_at, 1_775_001_602);
        assert_eq!(points[0].lat_microdeg, -34_603_700);
        assert_eq!(points[0].battery_pct, Some(82));
        assert_eq!(points[1].battery_pct, None);
        assert!(parse_batch_points(b"{}").is_none());
    }

    #[test]
    fn proxy_forwards_drops_and_injects() {
        let mock = MockBackend::start().unwrap();
        let proxy = Proxy::start(&mock.base_url(), None, 1, u32::MAX).unwrap();
        let client = HttpClient::new(&proxy.base_url()).unwrap();
        // Passthrough.
        let health = client.request("GET", "/health", &[], None).unwrap();
        assert_eq!(health.status, 200);
        // A storm answers without the upstream.
        let controller = proxy.controller();
        controller.begin_wake(WakeRegime {
            wake: 1,
            storm: Some(503),
            faults: UplinkFaults::NONE,
        });
        let body = br#"{"device_id":"00000000-0000-4000-8000-000000000000","points":[]}"#;
        let response = client
            .request("POST", BATCH_PATH, &[], Some(&body[..]))
            .unwrap();
        assert_eq!(response.status, 503);
        let exchanges = controller.take_exchanges();
        assert_eq!(exchanges.len(), 1);
        assert_eq!(exchanges[0].action, ProxyAction::InjectStatus(503));
        assert_eq!(exchanges[0].backend_status, None);
        // A clean wake forwards (the mock answers 400 for an empty batch).
        controller.begin_wake(WakeRegime {
            wake: 2,
            storm: None,
            faults: UplinkFaults::NONE,
        });
        let response = client
            .request("POST", BATCH_PATH, &[], Some(&body[..]))
            .unwrap();
        assert_eq!(response.status, 400);
        assert_eq!(controller.take_commits().len(), 1);
        // Dropping always: the client sees a transport error.
        controller.begin_wake(WakeRegime {
            wake: 3,
            storm: None,
            faults: UplinkFaults {
                drop_pct: 100,
                ..UplinkFaults::NONE
            },
        });
        assert!(
            client
                .request("POST", BATCH_PATH, &[], Some(&body[..]))
                .is_err()
        );
        assert_eq!(
            controller.take_exchanges().last().unwrap().collar_status,
            None
        );
        assert!(controller.take_errors().is_empty());
    }
}
