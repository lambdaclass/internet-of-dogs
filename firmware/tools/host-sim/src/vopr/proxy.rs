//! A seeded, fault-injecting proxy between the collar and the backend.
//!
//! [`FaultProxy`] is the [`Carrier`] of a VOPR run: the simulated collar
//! hands it every `POST /api/v1/telemetry/batch` body in process, and it
//! forwards to the real backend over HTTP ([`BackendApi::post_batch`]).
//!
//! Each batch request gets one [`ProxyAction`], drawn from
//! `Rng::derive(seed, PROXY, request_seq)` under the fault regime of the
//! current wake ([`FaultProxy::begin_wake`]). Everything runs on the caller's
//! thread, one request at a time: the same seed yields the same actions in
//! the same order.
//!
//! Collar requests keep the collar's own `ptk_` token. The configuration
//! `PATCH`es the proxy runs itself ([`ProxyAction::PatchBeforeForward`])
//! carry the owner session of the client given to [`FaultProxy::new`], which
//! is never logged, traced or sent with collar requests.
//!
//! The proxy keeps the commit log the oracle needs: every request that
//! reached the backend (inline, or released later by
//! [`FaultProxy::flush_due`]), its points, and the backend's real status and
//! counts, in backend order. A failure of the hop to the backend, or of one
//! of the proxy's own `PATCH`es, is a harness error that aborts the run.

use std::fmt;

use serde::Deserialize;

use super::prng::Rng;
use super::workload::{ConfigPatch, PatchEvent, PatchTrigger, UplinkFaults, random_patch, stream};
use crate::backend_api::{BackendApi, BatchAnswer, DeviceToken, HistoryPoint, HttpResponse};
use crate::collar::{Carried, Carrier, CollarError};

/// Body of the synthetic gateway timeout.
const GATEWAY_TIMEOUT_BODY: &str = r#"{"error":"upstream request timeout"}"#;

/// What the proxy does with one batch request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyAction {
    /// Forward verbatim; return the backend's answer verbatim.
    Forward,
    /// Drop the connection without contacting the backend.
    Drop,
    /// Forward (the backend commits), discard its answer, return `504`.
    ResponseLost504,
    /// Answer `code` without contacting the backend.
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

/// The points of a `POST /api/v1/telemetry/batch` body.
///
/// # Errors
///
/// The body is not one.
pub fn parse_batch_points(body: &[u8]) -> Result<Vec<WirePoint>, CollarError> {
    #[derive(Deserialize)]
    struct Batch {
        points: Vec<HistoryPoint>,
    }
    let batch: Batch = serde_json::from_slice(body)
        .map_err(|error| CollarError(format!("not a telemetry batch: {error}")))?;
    Ok(batch
        .points
        .iter()
        .map(|point| WirePoint {
            recorded_at: point.recorded_at,
            lat_microdeg: microdegrees(point.latitude),
            lon_microdeg: microdegrees(point.longitude),
            battery_pct: point.battery_pct,
        })
        .collect())
}

/// A batch request that reached the backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// Position in backend order (1-based).
    pub upstream_seq: u64,
    /// The collar request it carries.
    pub origin_seq: u64,
    /// Wake during which it reached the backend.
    pub wake: usize,
    /// Delivered late, from the held queue.
    pub released: bool,
    /// The points, in body order.
    pub points: Vec<WirePoint>,
    /// The backend's status.
    pub status: u16,
    /// `accepted` of the backend's `201` or `409`.
    pub accepted: Option<u64>,
    /// `duplicates` of the backend's `201` or `409`.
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
    /// The backend's status (`None`: not contacted).
    pub backend_status: Option<u16>,
    /// The status the collar got (`None`: connection dropped).
    pub collar_status: Option<u16>,
}

/// A held request delivered to the backend.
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
    /// The backend's status.
    pub backend_status: u16,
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
    token: DeviceToken,
    body: Vec<u8>,
    points: Vec<WirePoint>,
}

/// The proxy (see the module docs).
pub struct FaultProxy {
    seed: u64,
    /// The backend, as the device's owner.
    backend: BackendApi,
    device_id: String,
    relay_horizon: u32,
    regime: WakeRegime,
    seq: u64,
    batch_in_wake: u32,
    upstream_seq: u64,
    held: Vec<Held>,
    commits: Vec<Commit>,
    patches: Vec<PatchEvent>,
    counts: ActionCounts,
}

impl FaultProxy {
    /// A proxy to `backend` for the collar of `device_id`. Batches holding a
    /// point recorded after `relay_horizon` are never relayed (a relay
    /// validates what it acknowledges). [`ProxyAction::PatchBeforeForward`]
    /// patches the device as `backend`'s owner (without an owner session the
    /// backend answers `401` and the patch is a harness error).
    #[must_use]
    pub fn new(backend: BackendApi, device_id: String, seed: u64, relay_horizon: u32) -> Self {
        Self {
            seed,
            backend,
            device_id,
            relay_horizon,
            regime: WakeRegime {
                wake: 0,
                storm: None,
                faults: UplinkFaults::NONE,
            },
            seq: 0,
            batch_in_wake: 0,
            upstream_seq: 0,
            held: Vec::new(),
            commits: Vec::new(),
            patches: Vec::new(),
            counts: ActionCounts::default(),
        }
    }

    /// Enters a wake: its fault regime applies to the following requests.
    pub const fn begin_wake(&mut self, regime: WakeRegime) {
        self.regime = regime;
        self.batch_in_wake = 0;
    }

    /// Backend commits since the last call, in backend order.
    #[must_use]
    pub fn take_commits(&mut self) -> Vec<Commit> {
        std::mem::take(&mut self.commits)
    }

    /// Configuration patches the proxy ran since the last call.
    #[must_use]
    pub fn take_patches(&mut self) -> Vec<PatchEvent> {
        std::mem::take(&mut self.patches)
    }

    /// Requests still held for later delivery.
    #[must_use]
    pub const fn held_len(&self) -> usize {
        self.held.len()
    }

    /// Action counters so far.
    #[must_use]
    pub const fn counts(&self) -> ActionCounts {
        self.counts
    }

    /// Delivers every held request due at `wake` (`release_wake <= wake`),
    /// in the order they were held.
    ///
    /// # Errors
    ///
    /// The backend did not answer.
    pub fn flush_due(&mut self, wake: usize) -> Result<Vec<Release>, CollarError> {
        self.release(wake, |held| held.release_wake <= wake)
    }

    /// Delivers every held request, due or not.
    ///
    /// # Errors
    ///
    /// The backend did not answer.
    pub fn flush_all(&mut self, wake: usize) -> Result<Vec<Release>, CollarError> {
        self.release(wake, |_| true)
    }

    fn release(
        &mut self,
        wake: usize,
        due: impl Fn(&Held) -> bool,
    ) -> Result<Vec<Release>, CollarError> {
        let (due, keep): (Vec<Held>, Vec<Held>) =
            std::mem::take(&mut self.held).into_iter().partition(due);
        self.held = keep;
        let mut releases = Vec::with_capacity(due.len());
        for held in due {
            let points = held.points.len();
            let response =
                self.forward(held.origin_seq, true, &held.token, &held.body, held.points)?;
            self.counts.released += 1;
            releases.push(Release {
                wake,
                origin_seq: held.origin_seq,
                kind: held.kind,
                release_wake: held.release_wake,
                points,
                backend_status: response.status,
            });
        }
        Ok(releases)
    }

    /// One real HTTP round trip to the backend, recorded in the commit log.
    fn forward(
        &mut self,
        origin_seq: u64,
        released: bool,
        token: &DeviceToken,
        body: &[u8],
        points: Vec<WirePoint>,
    ) -> Result<HttpResponse, CollarError> {
        let failed = |error: &dyn fmt::Display| {
            CollarError(format!("proxy: collar request {origin_seq}: {error}"))
        };
        let response = self
            .backend
            .post_batch(token, body)
            .map_err(|error| failed(&error))?;
        let answer = match response.status {
            201 | 409 => Some(BatchAnswer::parse(&response).map_err(|error| failed(&error))?),
            _ => None,
        };
        self.upstream_seq += 1;
        self.commits.push(Commit {
            upstream_seq: self.upstream_seq,
            origin_seq,
            wake: self.regime.wake,
            released,
            points,
            status: response.status,
            accepted: answer.as_ref().map(|answer| answer.accepted),
            duplicates: answer.as_ref().map(|answer| answer.duplicates),
        });
        Ok(response)
    }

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
                ProxyAction::InjectStatus(*rng.choose(&[500, 502, 503, 429]).expect("not empty"))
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
}

impl Carrier for FaultProxy {
    type Record = ProxyExchange;

    fn base_url(&self) -> &str {
        self.backend.base_url()
    }

    fn carry(
        &mut self,
        token: &DeviceToken,
        body: &[u8],
    ) -> Result<Carried<ProxyExchange>, CollarError> {
        self.seq += 1;
        self.batch_in_wake += 1;
        let (seq, wake, batch_in_wake) = (self.seq, self.regime.wake, self.batch_in_wake);
        let points = parse_batch_points(body)?;
        let relayable = points
            .iter()
            .all(|point| point.recorded_at <= self.relay_horizon);
        let action = self.decide(seq, relayable);
        self.count(&action, batch_in_wake);

        if let ProxyAction::PatchBeforeForward { patch } = &action {
            let config = self
                .backend
                .patch_config(&self.device_id, patch)
                .map_err(|error| CollarError(format!("proxy: patch {patch}: {error}")))?;
            self.patches.push(PatchEvent {
                wake,
                trigger: PatchTrigger::BeforeForward {
                    seq,
                    batch: batch_in_wake,
                },
                version: config.config_version,
                patch: patch.clone(),
            });
        }
        let backend = match action {
            ProxyAction::Forward
            | ProxyAction::ResponseLost504
            | ProxyAction::ForwardAndDuplicateLate { .. }
            | ProxyAction::PatchBeforeForward { .. } => {
                Some(self.forward(seq, false, token, body, points.clone())?)
            }
            ProxyAction::Drop
            | ProxyAction::InjectStatus(_)
            | ProxyAction::HoldForReorder { .. }
            | ProxyAction::StoreAndForward { .. } => None,
        };
        let backend_status = backend.as_ref().map(|response| response.status);
        let held = match action {
            ProxyAction::HoldForReorder { release_wake } => Some((HeldKind::Hold, release_wake)),
            ProxyAction::StoreAndForward { release_wake } => Some((HeldKind::Relay, release_wake)),
            ProxyAction::ForwardAndDuplicateLate { release_wake } => {
                Some((HeldKind::DuplicateLate, release_wake))
            }
            _ => None,
        };
        let count = points.len();
        if let Some((kind, release_wake)) = held {
            self.held.push(Held {
                origin_seq: seq,
                release_wake,
                kind,
                token: token.clone(),
                body: body.to_vec(),
                points,
            });
        }

        // What the collar sees.
        let synthetic = |status, body: String| {
            Some(HttpResponse {
                status,
                body: body.into_bytes(),
            })
        };
        let answer = match action {
            ProxyAction::Drop => None,
            ProxyAction::InjectStatus(code) => {
                synthetic(code, format!(r#"{{"error":"injected {code}"}}"#))
            }
            ProxyAction::ResponseLost504 | ProxyAction::HoldForReorder { .. } => {
                synthetic(504, GATEWAY_TIMEOUT_BODY.to_owned())
            }
            ProxyAction::StoreAndForward { .. } => synthetic(
                201,
                format!(r#"{{"accepted":{count},"duplicates":0,"relayed":true}}"#),
            ),
            ProxyAction::Forward
            | ProxyAction::ForwardAndDuplicateLate { .. }
            | ProxyAction::PatchBeforeForward { .. } => backend,
        };
        Ok(Carried {
            record: ProxyExchange {
                seq,
                wake,
                batch_in_wake,
                points: count,
                action,
                backend_status,
                collar_status: answer.as_ref().map(|response| response.status),
            },
            answer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock_backend::MockBackend;

    const BATCH_AT: &str = "2026-04-01T00:00:00Z";

    /// The fault regime of `wake`.
    fn regime(wake: usize, storm: Option<u16>, faults: UplinkFaults) -> WakeRegime {
        WakeRegime {
            wake,
            storm,
            faults,
        }
    }

    /// A proxy in front of `mock` for a new device, its collar token and a
    /// one-point batch body. The proxy acts as the device's owner only with
    /// `owner_session`.
    fn proxy(mock: &MockBackend, owner_session: bool) -> (FaultProxy, DeviceToken, Vec<u8>) {
        let anonymous = BackendApi::new(&mock.base_url()).unwrap();
        let owner = anonymous.create_ephemeral_owner("proxy-test").unwrap();
        let device = owner.create_device("Rex", "hw-proxy").unwrap();
        let body = format!(
            r#"{{"device_id":"{}","points":[{{"recorded_at":"{BATCH_AT}","latitude":1.0,"longitude":2.0}}]}}"#,
            device.id
        );
        let backend = if owner_session { owner } else { anonymous };
        (
            FaultProxy::new(backend, device.id, 7, u32::MAX),
            device.token,
            body.into_bytes(),
        )
    }

    const PATCH_ALWAYS: UplinkFaults = UplinkFaults {
        patch_pct: 100,
        ..UplinkFaults::NONE
    };

    #[test]
    fn patch_before_forward_acts_as_the_owner() {
        let mock = MockBackend::start().unwrap();
        let (mut proxy, token, body) = proxy(&mock, true);
        proxy.begin_wake(regime(1, None, PATCH_ALWAYS));
        let carried = proxy.carry(&token, &body).unwrap();
        let patches = proxy.take_patches();
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].version, 2);
        assert_eq!(
            patches[0].trigger,
            PatchTrigger::BeforeForward { seq: 1, batch: 1 }
        );
        // The batch was forwarded with the collar token after the patch.
        let answer = carried.answer.unwrap();
        assert_eq!(answer.status, 201);
        assert_eq!(
            BatchAnswer::parse(&answer).unwrap().config.config_version,
            2
        );
        let commits = proxy.take_commits();
        assert_eq!(commits.len(), 1);
        assert_eq!((commits[0].status, commits[0].accepted), (201, Some(1)));
        assert_eq!(proxy.counts().patch_before, 1);
    }

    #[test]
    fn patch_before_forward_without_a_session_is_a_harness_error() {
        let mock = MockBackend::start().unwrap();
        let (mut proxy, token, body) = proxy(&mock, false);
        proxy.begin_wake(regime(1, None, PATCH_ALWAYS));
        let error = proxy.carry(&token, &body).unwrap_err().to_string();
        assert!(error.contains("HTTP 401"), "{error}");
        assert!(!error.contains("pts_"), "{error}");
        // Nothing was patched or committed.
        assert!(proxy.take_patches().is_empty());
        assert!(proxy.take_commits().is_empty());
        assert!(
            !mock
                .requests()
                .iter()
                .any(|request| request.path == "/api/v1/telemetry/batch")
        );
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
        // A body the proxy cannot read is an error, not an empty batch.
        for bad in [
            "{}",
            r#"{"points":[{"recorded_at":"yesterday","latitude":1.0,"longitude":2.0}]}"#,
            r#"{"points":[{"recorded_at":"2026-04-01T00:00:02Z","latitude":1.0,"longitude":2.0,"battery_pct":300}]}"#,
        ] {
            assert!(parse_batch_points(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn proxy_forwards_drops_injects_and_replays() {
        let mock = MockBackend::start().unwrap();
        let (mut proxy, token, body) = proxy(&mock, true);
        let batches = || {
            mock.requests()
                .iter()
                .filter(|request| request.path == "/api/v1/telemetry/batch")
                .count()
        };
        let status = |carried: &Carried<ProxyExchange>| {
            let status = carried.answer.as_ref().map(|answer| answer.status);
            assert_eq!(status, carried.record.collar_status);
            status
        };
        // A storm answers without the backend.
        proxy.begin_wake(regime(1, Some(503), UplinkFaults::NONE));
        let carried = proxy.carry(&token, &body).unwrap();
        assert_eq!(status(&carried), Some(503));
        assert_eq!(carried.record.action, ProxyAction::InjectStatus(503));
        assert_eq!(carried.record.backend_status, None);
        // So does a dropped connection, which has no answer at all.
        let drop_always = UplinkFaults {
            drop_pct: 100,
            ..UplinkFaults::NONE
        };
        proxy.begin_wake(regime(2, None, drop_always));
        assert_eq!(status(&proxy.carry(&token, &body).unwrap()), None);
        assert!(proxy.take_commits().is_empty());
        assert_eq!(batches(), 0);
        // A held request answers 504 and reaches the backend when released.
        let hold_always = UplinkFaults {
            hold_pct: 100,
            ..UplinkFaults::NONE
        };
        proxy.begin_wake(regime(3, None, hold_always));
        assert_eq!(status(&proxy.carry(&token, &body).unwrap()), Some(504));
        assert_eq!((proxy.held_len(), batches()), (1, 0));
        assert!(proxy.flush_due(3).unwrap().is_empty());
        let releases = proxy.flush_all(4).unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].backend_status, 201);
        assert_eq!((proxy.held_len(), batches()), (0, 1));
        // A clean wake forwards: the backend already has the point.
        proxy.begin_wake(regime(5, None, UplinkFaults::NONE));
        assert_eq!(status(&proxy.carry(&token, &body).unwrap()), Some(409));
        let commits = proxy.take_commits();
        assert_eq!(commits.len(), 2);
        assert!(commits[0].released && !commits[1].released);
        assert_eq!(
            (commits[1].accepted, commits[1].duplicates),
            (Some(0), Some(1))
        );
    }
}
