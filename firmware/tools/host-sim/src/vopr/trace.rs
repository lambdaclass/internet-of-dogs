//! The canonical logical trace of one VOPR run and its SHA-256 hash.
//!
//! Every record is one ASCII line, written in the order the events
//! happened. Records carry only logical values: timestamps are offsets
//! from the run's fixed epoch (`t=<recorded_at - epoch>`), and nothing the
//! backend assigns per run (device and zone ids, alert ids, the device
//! token, the owner account and its `pts_` session token, `received_at`,
//! `created_at`) is ever recorded. Two runs of the
//! same seed therefore produce the same lines and the same
//! [`Trace::hash`], whichever backend instance they ran against and
//! whenever they ran.

use std::fmt;

use storage::ca_cert::Hex;
use storage::sha256::Sha256;
use tracker_core::UploadOutcome;
use tracker_core::cycle::{FlushStatus, GnssOutcome, QueueWrite, WakeSummary};

use super::proxy::{ProxyAction, Release};
use super::workload::{Gnss, PatchEvent, Profile};
use crate::collar::FlashCut;

/// The ordered trace lines of a run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    lines: Vec<String>,
}

impl Trace {
    /// An empty trace.
    #[must_use]
    pub const fn new() -> Self {
        Self { lines: Vec::new() }
    }

    /// Appends one record.
    pub fn record(&mut self, record: impl fmt::Display) {
        self.lines.push(record.to_string());
    }

    /// Every line, in order.
    #[must_use]
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// The last `count` lines.
    #[must_use]
    pub fn tail(&self, count: usize) -> &[String] {
        let start = self.lines.len().saturating_sub(count);
        &self.lines[start..]
    }

    /// SHA-256 of the lines, each terminated by `\n`: 64 lower-case hex
    /// digits.
    #[must_use]
    pub fn hash(&self) -> String {
        let mut hasher = Sha256::new();
        for line in &self.lines {
            hasher.update(line.as_bytes());
            hasher.update(b"\n");
        }
        Hex(&hasher.finalize()).to_string()
    }
}

/// Offset of `recorded_at` from the epoch, seconds (negative for backlog
/// fixes recorded before it).
#[must_use]
pub fn offset(recorded_at: u32, epoch: u32) -> i64 {
    i64::from(recorded_at) - i64::from(epoch)
}

/// Run header.
#[derive(Clone, Debug)]
pub struct Header {
    /// Seed.
    pub seed: u64,
    /// Fault profile.
    pub profile: Profile,
    /// Fault-phase wakes.
    pub wakes: usize,
    /// Telemetry partition size, 4 KiB sectors.
    pub queue_sectors: usize,
    /// Backlog fixes queued before the first wake.
    pub backlog: usize,
}

impl fmt::Display for Header {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "header seed=0x{:x} profile={} wakes={} epoch_offset=0 queue_sectors={} backlog={}",
            self.seed, self.profile, self.wakes, self.queue_sectors, self.backlog
        )
    }
}

/// The part of a run a wake belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The scheduled faults.
    Fault,
    /// The fault-free tail.
    Recovery,
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Fault => "fault",
            Self::Recovery => "recovery",
        })
    }
}

/// One wake.
#[derive(Clone, Debug)]
pub struct WakeRecord {
    /// 1-based wake number.
    pub wake: usize,
    /// The part of the run.
    pub phase: Phase,
    /// Wall-clock offset at the start of the wake.
    pub t_offset_s: i64,
    /// Battery reported by the PMU.
    pub battery_pct: u8,
    /// External power.
    pub charging: bool,
    /// The GNSS plan.
    pub gnss: Gnss,
    /// LTE coverage.
    pub coverage: bool,
    /// Injected storm status, if any.
    pub storm: Option<u16>,
    /// Planned flash power cut and whether it hit.
    pub cut: Option<(FlashCut, bool)>,
    /// The wake reached deep sleep.
    pub committed: bool,
    /// The controller's account.
    pub summary: WakeSummary,
    /// Fixes queued at the next boot.
    pub queued_after: usize,
    /// `config_version` in the config partition after the wake.
    pub stored_config_version: u32,
    /// `RtcState::dropped_queue_full` at the next boot.
    pub dropped_queue_full: u32,
    /// `RtcState::dropped_malformed` at the next boot.
    pub dropped_malformed: u32,
    /// `RtcState` consecutive upload failures at the next boot.
    pub consecutive_failures: u16,
}

impl fmt::Display for WakeRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let summary = &self.summary;
        write!(
            f,
            "wake {} phase={} t={} bat={}{} gnss_plan={} net={}",
            self.wake,
            self.phase,
            self.t_offset_s,
            self.battery_pct,
            if self.charging { "+" } else { "" },
            self.gnss,
            if self.coverage { "up" } else { "none" },
        )?;
        if let Some(status) = self.storm {
            write!(f, " storm={status}")?;
        }
        match &self.cut {
            Some((cut, hit)) => write!(f, " cut={cut},hit={}", u8::from(*hit))?,
            None => f.write_str(" cut=none")?,
        }
        let gnss = match summary.gnss {
            GnssOutcome::Fixed { .. } => "fix".to_owned(),
            GnssOutcome::Failed { .. } => "nofix".to_owned(),
            GnssOutcome::Skipped(reason) => format!("skip:{reason:?}"),
        };
        let queue = match summary.queue_write {
            QueueWrite::NoFix => "none".to_owned(),
            QueueWrite::Stored(outcome) => format!("stored:ev{}", outcome.evicted()),
            QueueWrite::Failed => "failed".to_owned(),
        };
        let flush = match summary.flush.status {
            FlushStatus::BackoffActive { remaining_s } => format!("backoff:{remaining_s}"),
            status => format!("{status:?}"),
        };
        write!(
            f,
            " committed={} tier={:?} mode={:?} gnss={gnss} queue={queue} flush={flush} req={} up={} dup={} mal={} cfg_update={} sleep={} queued={} stored_cfg={} rtc=dq{},dm{},cf{}",
            u8::from(self.committed),
            summary.tier,
            summary.mode,
            summary.flush.requests,
            summary.flush.accepted,
            summary.flush.duplicates,
            summary.flush.dropped_malformed,
            summary
                .config_update
                .map_or_else(|| "-".to_owned(), |c| c.config_version.to_string()),
            summary.next_sleep_s,
            self.queued_after,
            self.stored_config_version,
            self.dropped_queue_full,
            self.dropped_malformed,
            self.consecutive_failures,
        )
    }
}

/// One upload request of the collar.
#[derive(Clone, Debug)]
pub struct ExchangeRecord {
    /// Wake.
    pub wake: usize,
    /// Proxy request sequence number (`-` without coverage).
    pub seq: Option<u64>,
    /// Fixes read from the queue for this request.
    pub peeked: usize,
    /// Fixes the request carried.
    pub sent: usize,
    /// What the proxy did.
    pub action: Option<ProxyAction>,
    /// Status of the real upstream (`None`: not contacted).
    pub backend_status: Option<u16>,
    /// Status the collar saw (`None`: transport error).
    pub collar_status: Option<u16>,
    /// The collar's classification (`None`: transport error).
    pub outcome: Option<UploadOutcome>,
    /// `config_version` of the piggybacked configuration, if parsed.
    pub config_version: Option<u32>,
}

/// Short name of an outcome.
#[must_use]
pub fn outcome_name(outcome: Option<UploadOutcome>) -> &'static str {
    match outcome {
        Some(UploadOutcome::Accepted) => "ack",
        Some(UploadOutcome::DuplicateAccepted) => "dup-ack",
        Some(UploadOutcome::MalformedRejected) => "malformed",
        Some(UploadOutcome::AuthOrDeviceRejected) => "auth",
        Some(UploadOutcome::TransientFailure) => "retry",
        None => "transport-error",
    }
}

fn opt<T: fmt::Display>(value: Option<T>) -> String {
    value.map_or_else(|| "-".to_owned(), |value| value.to_string())
}

impl fmt::Display for ExchangeRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "xchg wake={} seq={} peeked={} sent={} action={} backend={} collar={} outcome={} cfg={}",
            self.wake,
            opt(self.seq),
            self.peeked,
            self.sent,
            self.action
                .as_ref()
                .map_or_else(|| "no-coverage".to_owned(), ToString::to_string),
            opt(self.backend_status),
            opt(self.collar_status),
            outcome_name(self.outcome),
            opt(self.config_version),
        )
    }
}

/// A `PATCH /api/v1/devices/:id/config` that ran.
#[derive(Clone, Debug)]
pub struct PatchRecord<'a>(pub &'a PatchEvent);

impl fmt::Display for PatchRecord<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let event = self.0;
        write!(
            f,
            "patch wake={} trigger={} version={} fields={}",
            event.wake, event.trigger, event.version, event.patch
        )
    }
}

/// A delayed delivery the proxy released to the upstream.
#[derive(Clone, Debug)]
pub struct ReleaseRecord<'a>(pub &'a Release);

impl fmt::Display for ReleaseRecord<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let release = self.0;
        write!(
            f,
            "release wake={} origin_seq={} kind={} release_wake={} points={} backend={}",
            release.wake,
            release.origin_seq,
            release.kind,
            release.release_wake,
            release.points,
            release.backend_status,
        )
    }
}

/// One row of the reconciled `telemetry` view.
#[derive(Clone, Copy, Debug)]
pub struct DbPoint {
    /// `recorded_at - epoch`.
    pub t_offset_s: i64,
    /// Latitude, microdegrees.
    pub lat_microdeg: i32,
    /// Longitude, microdegrees.
    pub lon_microdeg: i32,
    /// Battery percentage.
    pub battery_pct: Option<u8>,
}

impl fmt::Display for DbPoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "db point t={} lat={} lon={} bat={}",
            self.t_offset_s,
            self.lat_microdeg,
            self.lon_microdeg,
            opt(self.battery_pct)
        )
    }
}

/// One row of the reconciled `alerts` view.
#[derive(Clone, Debug)]
pub struct DbAlert {
    /// `alert_type`.
    pub alert_type: String,
    /// `recorded_at - epoch` of the point that raised it.
    pub t_offset_s: i64,
}

impl fmt::Display for DbAlert {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "db alert type={} t={}", self.alert_type, self.t_offset_s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_64_hex_digits_and_order_sensitive() {
        let mut a = Trace::new();
        a.record("one");
        a.record("two");
        let mut b = Trace::new();
        b.record("two");
        b.record("one");
        assert_eq!(a.hash().len(), 64);
        assert!(a.hash().bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(a.hash(), b.hash());
        assert_eq!(a.tail(1), ["two".to_owned()]);
        assert_eq!(a.tail(9).len(), 2);
        // Lines are framed: "ab"+"c" differs from "a"+"bc".
        let mut c = Trace::new();
        c.record("ab");
        c.record("c");
        let mut d = Trace::new();
        d.record("a");
        d.record("bc");
        assert_ne!(c.hash(), d.hash());
    }
}
