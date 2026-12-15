//! Hardware ports: the traits through which the firmware core reaches the
//! outside world.
//!
//! The board crate implements them on top of the SIM7080G and AXP2101
//! drivers and the `storage` crate; `tools/host-sim` and the tests implement
//! them with in-memory fakes, so the same wake cycle
//! ([`crate::cycle::run_wake_cycle`]) runs end to end on the development
//! host.
//!
//! The traits use `async fn` directly. The firmware runs on a single-core
//! Embassy executor, so the futures do not need to be `Send`.

use crate::backoff::UploadOutcome;
use crate::battery::BatterySnapshot;
use crate::config::DeviceConfig;
use crate::telemetry::TelemetryFix;

/// Source of GNSS position fixes.
#[allow(
    async_fn_in_trait,
    reason = "single-core Embassy executor: futures never cross threads, so no Send bound is needed"
)]
pub trait PositionSource {
    /// Driver-specific failure.
    type Error;

    /// Acquires one fix, giving up after `timeout_s` seconds.
    ///
    /// # Errors
    ///
    /// Returns the driver error when no valid fix is available in time.
    async fn acquire_fix(&mut self, timeout_s: u32) -> Result<TelemetryFix, Self::Error>;
}

/// The backend's answer to one upload request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UplinkResponse {
    /// What happened to the batch.
    pub outcome: UploadOutcome,
    /// A configuration piggybacked on the response. The wake cycle accepts
    /// it only if [`DeviceConfig::check_update`] passes, and hands it to the
    /// board for persisting (see [`crate::cycle::WakeSummary::config_update`]).
    pub config_update: Option<DeviceConfig>,
    /// How many of the offered fixes (the oldest ones) the request actually
    /// carried. `None` means all of them.
    ///
    /// An uplink whose body budget is bytes rather than fixes (the SIM7080G
    /// sends at most 960 B) packs as many fixes as fit and reports the count
    /// here; the wake cycle then pops, counts or isolates exactly that many,
    /// and the rest stays queued for the next request. `Some(0)` is treated
    /// as a transport failure (nothing was sent, nothing is popped).
    pub fixes_sent: Option<usize>,
}

impl UplinkResponse {
    /// A response without a configuration update, covering the whole batch.
    #[must_use]
    pub const fn new(outcome: UploadOutcome) -> Self {
        Self {
            outcome,
            config_update: None,
            fixes_sent: None,
        }
    }

    /// Attaches a configuration update.
    #[must_use]
    pub const fn with_config_update(mut self, config: DeviceConfig) -> Self {
        self.config_update = Some(config);
        self
    }

    /// Records that only the oldest `count` fixes of the batch were sent.
    #[must_use]
    pub const fn with_fixes_sent(mut self, count: usize) -> Self {
        self.fixes_sent = Some(count);
        self
    }
}

/// Uplink that delivers telemetry batches to the backend.
#[allow(
    async_fn_in_trait,
    reason = "single-core Embassy executor: futures never cross threads, so no Send bound is needed"
)]
pub trait TelemetryUplink {
    /// Transport failure: no HTTP status was obtained (network attach, PDP
    /// context, TCP/TLS, timeout).
    type Error;

    /// Most fixes one request may be offered. The default, 4, is the number
    /// of worst-case fixes that always fit the SIM7080G's 960-byte batch body
    /// (`sim7080g::json::GUARANTEED_BATCH_FIXES`), so an uplink that sends
    /// whole batches never needs [`UplinkResponse::fixes_sent`]. Uplinks that
    /// pack by bytes offer more and report how many they sent. The wake cycle
    /// caps it at [`crate::cycle::MAX_BATCH_FIXES`].
    const MAX_BATCH_FIXES: usize = 4;

    /// Uploads `batch` (oldest first, at most [`Self::MAX_BATCH_FIXES`]), or
    /// its oldest [`UplinkResponse::fixes_sent`] fixes.
    ///
    /// `Ok` carries the backend's verdict, including rejections; the wake
    /// cycle decides whether to pop, drop, or back off.
    ///
    /// # Errors
    ///
    /// The transport error; the batch stays queued and the cycle backs off.
    async fn upload(&mut self, batch: &[TelemetryFix]) -> Result<UplinkResponse, Self::Error>;
}

/// Result of queuing a fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QueuePushOutcome {
    /// Stored; nothing was discarded.
    Stored,
    /// Stored after discarding the `evicted` oldest fixes to make room
    /// (ring-buffer semantics: an offline collar never wedges).
    StoredWithEviction {
        /// Fixes discarded.
        evicted: u32,
    },
}

impl QueuePushOutcome {
    /// Fixes discarded to make room.
    #[must_use]
    pub const fn evicted(self) -> u32 {
        match self {
            Self::Stored => 0,
            Self::StoredWithEviction { evicted } => evicted,
        }
    }
}

/// Durable FIFO of fixes awaiting upload (implemented over NOR flash by
/// `storage::TelemetryQueue`).
///
/// The wake cycle peeks a batch, uploads it, and pops it only once the
/// backend acknowledged it, so a reset at any point loses no fix that was
/// not acknowledged (at worst one is sent twice, which the backend answers
/// with `409`: see [`UploadOutcome::DuplicateAccepted`]).
#[allow(
    async_fn_in_trait,
    reason = "single-core Embassy executor: futures never cross threads, so no Send bound is needed"
)]
pub trait TelemetryQueuePort {
    /// Storage failure.
    type Error;

    /// Appends `fix`, evicting the oldest fixes if the queue is full.
    ///
    /// # Errors
    ///
    /// The storage error; the fix was not queued.
    async fn push(&mut self, fix: &TelemetryFix) -> Result<QueuePushOutcome, Self::Error>;

    /// The oldest fix, without removing it.
    ///
    /// # Errors
    ///
    /// The storage error.
    async fn peek(&mut self) -> Result<Option<TelemetryFix>, Self::Error>;

    /// Removes and returns the oldest fix.
    ///
    /// # Errors
    ///
    /// The storage error.
    async fn pop(&mut self) -> Result<Option<TelemetryFix>, Self::Error>;

    /// `true` if no fix is queued.
    ///
    /// # Errors
    ///
    /// The storage error.
    async fn is_empty(&mut self) -> Result<bool, Self::Error> {
        Ok(self.peek().await?.is_none())
    }

    /// Copies up to `out.len()` of the oldest fixes into `out`, oldest first,
    /// without removing them. Returns how many were copied.
    ///
    /// The default copies at most one fix; implementations should override
    /// it to fill the whole buffer.
    ///
    /// # Errors
    ///
    /// The storage error.
    async fn peek_batch(&mut self, out: &mut [TelemetryFix]) -> Result<usize, Self::Error> {
        let Some(slot) = out.first_mut() else {
            return Ok(0);
        };
        match self.peek().await? {
            Some(fix) => {
                *slot = fix;
                Ok(1)
            }
            None => Ok(0),
        }
    }

    /// Removes up to `count` of the oldest fixes. Returns how many were
    /// removed (fewer only if the queue ran empty).
    ///
    /// # Errors
    ///
    /// The storage error; fixes removed before it stay removed.
    async fn pop_batch(&mut self, count: usize) -> Result<usize, Self::Error> {
        let mut popped = 0;
        while popped < count {
            if self.pop().await?.is_none() {
                break;
            }
            popped += 1;
        }
        Ok(popped)
    }
}

/// Battery fuel gauge (the AXP2101 on the board).
#[allow(
    async_fn_in_trait,
    reason = "single-core Embassy executor: futures never cross threads, so no Send bound is needed"
)]
pub trait BatteryReader {
    /// Driver failure.
    type Error;

    /// Reads the battery. `Ok(None)` means no battery is present or the
    /// gauge has no estimate yet.
    ///
    /// # Errors
    ///
    /// The driver error.
    async fn read_battery(&mut self) -> Result<Option<BatterySnapshot>, Self::Error>;
}

/// Time elapsed within the current wake.
///
/// On the board every deep-sleep wake is a fresh boot, so this is simply the
/// uptime (`embassy_time::Instant::now()`). The wake cycle adds it to
/// [`crate::rtc_state::RtcState::monotonic_secs`] to obtain monotonic time.
pub trait WakeClock {
    /// Whole seconds since this wake started. Must not decrease within a wake.
    fn elapsed_s(&mut self) -> u32;
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::collections::VecDeque;

    use embassy_futures::block_on;

    use super::*;
    use crate::telemetry::{Coordinates, MicroDegrees, UnixTime};

    fn fix(secs: u32) -> TelemetryFix {
        TelemetryFix::new(Coordinates::ORIGIN, UnixTime::from_secs(secs))
    }

    /// Implements only the required methods, to exercise the defaults.
    #[derive(Default)]
    struct MinimalQueue(VecDeque<TelemetryFix>);

    impl TelemetryQueuePort for MinimalQueue {
        type Error = ();

        async fn push(&mut self, fix: &TelemetryFix) -> Result<QueuePushOutcome, ()> {
            self.0.push_back(*fix);
            Ok(QueuePushOutcome::Stored)
        }

        async fn peek(&mut self) -> Result<Option<TelemetryFix>, ()> {
            Ok(self.0.front().copied())
        }

        async fn pop(&mut self) -> Result<Option<TelemetryFix>, ()> {
            Ok(self.0.pop_front())
        }
    }

    #[test]
    fn default_queue_methods_are_correct() {
        let mut queue = MinimalQueue::default();
        block_on(async {
            assert!(queue.is_empty().await.unwrap());
            let mut out = [fix(0); 4];
            assert_eq!(queue.peek_batch(&mut out).await.unwrap(), 0);
            for secs in 1..=3 {
                queue.push(&fix(secs)).await.unwrap();
            }
            assert!(!queue.is_empty().await.unwrap());
            assert_eq!(queue.peek_batch(&mut out).await.unwrap(), 1);
            assert_eq!(out[0], fix(1));
            assert_eq!(queue.peek_batch(&mut []).await.unwrap(), 0);
            assert_eq!(queue.pop_batch(2).await.unwrap(), 2);
            assert_eq!(queue.pop_batch(5).await.unwrap(), 1);
            assert!(queue.is_empty().await.unwrap());
        });
    }

    struct FixedPosition(TelemetryFix);

    impl PositionSource for FixedPosition {
        type Error = ();

        async fn acquire_fix(&mut self, _timeout_s: u32) -> Result<TelemetryFix, ()> {
            Ok(self.0)
        }
    }

    #[derive(Default)]
    struct CountingUplink {
        accepted: usize,
    }

    impl TelemetryUplink for CountingUplink {
        type Error = ();

        async fn upload(&mut self, batch: &[TelemetryFix]) -> Result<UplinkResponse, ()> {
            self.accepted += batch.len();
            Ok(UplinkResponse::new(UploadOutcome::Accepted))
        }
    }

    #[test]
    fn ports_compose_into_a_fix_and_upload_cycle() {
        let origin = Coordinates::new(MicroDegrees::new(0), MicroDegrees::new(0)).unwrap();
        let mut gnss = FixedPosition(TelemetryFix::new(origin, UnixTime::from_secs(1)));
        let mut uplink = CountingUplink::default();

        block_on(async {
            let fix = gnss.acquire_fix(30).await.unwrap();
            let response = uplink.upload(&[fix, fix]).await.unwrap();
            assert!(response.outcome.is_ack());
            assert_eq!(response.config_update, None);
        });

        assert_eq!(uplink.accepted, 2);
        assert_eq!(CountingUplink::MAX_BATCH_FIXES, 4);
    }

    #[test]
    fn push_outcome_reports_evictions() {
        assert_eq!(QueuePushOutcome::Stored.evicted(), 0);
        assert_eq!(
            QueuePushOutcome::StoredWithEviction { evicted: 9 }.evicted(),
            9
        );
    }
}
