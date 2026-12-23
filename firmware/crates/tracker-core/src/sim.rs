//! In-memory [ports](crate::ports) for the tests, the host simulator and the
//! board's on-target self-tests (feature `sim`).
//!
//! `no_std` and allocation-free like the rest of the crate. The GNSS and
//! uplink doubles are closures, so each test scripts exactly the behaviour it
//! needs; [`SimClock`] is the time they spend and the wake cycle reads:
//!
//! ```
//! use embassy_futures::block_on;
//! use tracker_core::sim::{FixedBattery, RamQueue, ScriptedGnss, ScriptedUplink, SimClock};
//! use tracker_core::ports::UplinkResponse;
//! use tracker_core::{
//!     BatteryPercent, DeviceConfig, RtcState, TelemetryFix, UploadOutcome, WakePorts,
//!     run_wake_cycle,
//! };
//!
//! let clock = SimClock::new();
//! let mut rtc = RtcState::DEFAULT;
//! let mut queue = RamQueue::<8>::new();
//! let summary = block_on(run_wake_cycle(
//!     &mut rtc,
//!     &DeviceConfig::DEFAULT,
//!     WakePorts {
//!         gnss: &mut ScriptedGnss::new(|_timeout_s| {
//!             clock.spend(12);
//!             Ok::<_, ()>(TelemetryFix::PLACEHOLDER)
//!         }),
//!         uplink: &mut ScriptedUplink::new(|_batch| {
//!             clock.spend(4);
//!             Ok::<_, ()>(UplinkResponse::new(UploadOutcome::Accepted))
//!         }),
//!         queue: &mut queue,
//!         battery: &mut FixedBattery::new(BatteryPercent::saturating(80), false),
//!         clock: &mut &clock,
//!     },
//! ));
//! assert_eq!(summary.flush.accepted, 1);
//! assert_eq!(clock.now_s(), 16);
//! assert!(queue.fixes().is_empty());
//! ```

use core::cell::Cell;

use crate::battery::{BatteryPercent, BatterySnapshot};
use crate::ports::{
    BatteryReader, PositionSource, QueuePushOutcome, TelemetryQueuePort, TelemetryUplink,
    UplinkResponse, WakeClock,
};
use crate::telemetry::TelemetryFix;

/// A scripted failure of [`RamQueue`] or [`FixedBattery`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimFault;

/// Seconds into the current wake. The other doubles spend them through a
/// shared reference, and `&SimClock` is the [`WakeClock`].
#[derive(Debug, Default)]
pub struct SimClock(Cell<u32>);

impl SimClock {
    /// A clock at 0.
    #[must_use]
    pub const fn new() -> Self {
        Self(Cell::new(0))
    }

    /// Advances the clock (saturating).
    pub fn spend(&self, seconds: u32) {
        self.0.set(self.0.get().saturating_add(seconds));
    }

    /// Seconds spent so far.
    #[must_use]
    pub const fn now_s(&self) -> u32 {
        self.0.get()
    }

    /// Back to 0, like the fresh boot of the next wake.
    pub fn restart(&self) {
        self.0.set(0);
    }
}

impl WakeClock for &SimClock {
    fn elapsed_s(&mut self) -> u32 {
        self.now_s()
    }
}

/// A battery that always gives the same answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedBattery {
    /// The answer.
    pub reading: Result<Option<BatterySnapshot>, SimFault>,
    /// Reads so far.
    pub reads: u32,
}

impl FixedBattery {
    /// A battery at `level`.
    #[must_use]
    pub const fn new(level: BatteryPercent, charging: bool) -> Self {
        Self {
            reading: Ok(Some(BatterySnapshot { level, charging })),
            reads: 0,
        }
    }
}

impl BatteryReader for FixedBattery {
    type Error = SimFault;

    async fn read_battery(&mut self) -> Result<Option<BatterySnapshot>, SimFault> {
        self.reads = self.reads.saturating_add(1);
        self.reading
    }
}

/// A GNSS receiver that answers each acquisition with a closure, which gets
/// the timeout in seconds.
#[derive(Clone, Copy, Debug)]
pub struct ScriptedGnss<F>(F);

impl<E, F: FnMut(u32) -> Result<TelemetryFix, E>> ScriptedGnss<F> {
    /// A receiver that answers with `acquire`.
    pub const fn new(acquire: F) -> Self {
        Self(acquire)
    }
}

impl<E, F: FnMut(u32) -> Result<TelemetryFix, E>> PositionSource for ScriptedGnss<F> {
    type Error = E;

    async fn acquire_fix(&mut self, timeout_s: u32) -> Result<TelemetryFix, E> {
        (self.0)(timeout_s)
    }
}

/// An uplink that answers each batch with a closure. `MAX` is its
/// [`TelemetryUplink::MAX_BATCH_FIXES`].
#[derive(Clone, Copy, Debug)]
pub struct ScriptedUplink<F, const MAX: usize>(F);

impl<E, F: FnMut(&[TelemetryFix]) -> Result<UplinkResponse, E>> ScriptedUplink<F, 4> {
    /// An uplink with the port's default batch limit that answers with
    /// `respond`.
    pub const fn new(respond: F) -> Self {
        Self(respond)
    }
}

impl<E, F: FnMut(&[TelemetryFix]) -> Result<UplinkResponse, E>, const MAX: usize>
    ScriptedUplink<F, MAX>
{
    /// An uplink offered at most `MAX` fixes that answers with `respond`.
    pub const fn with_batch_limit(respond: F) -> Self {
        Self(respond)
    }
}

impl<E, F: FnMut(&[TelemetryFix]) -> Result<UplinkResponse, E>, const MAX: usize> TelemetryUplink
    for ScriptedUplink<F, MAX>
{
    type Error = E;
    const MAX_BATCH_FIXES: usize = MAX;

    async fn upload(&mut self, batch: &[TelemetryFix]) -> Result<UplinkResponse, E> {
        (self.0)(batch)
    }
}

/// A telemetry queue in RAM: FIFO, evicting the oldest fixes when full, like
/// `storage::TelemetryQueue`.
#[derive(Clone, Debug)]
pub struct RamQueue<const N: usize> {
    /// Oldest first; only the first `len` are queued.
    slots: [TelemetryFix; N],
    len: usize,
    capacity: usize,
    /// Fail every [`TelemetryQueuePort::push`].
    pub fail_push: bool,
    /// Fail every [`TelemetryQueuePort::peek_batch`].
    pub fail_peek: bool,
}

impl<const N: usize> Default for RamQueue<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> RamQueue<N> {
    /// An empty queue of `N` fixes.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_capacity(N)
    }

    /// An empty queue that evicts beyond `capacity` fixes (at most `N`).
    #[must_use]
    pub const fn with_capacity(capacity: usize) -> Self {
        Self {
            slots: [TelemetryFix::PLACEHOLDER; N],
            len: 0,
            capacity: if capacity < N { capacity } else { N },
            fail_push: false,
            fail_peek: false,
        }
    }

    /// The queued fixes, oldest first.
    #[must_use]
    pub fn fixes(&self) -> &[TelemetryFix] {
        self.slots.get(..self.len).unwrap_or_default()
    }

    /// Queues `fix` even with [`Self::fail_push`] set (to prepare a backlog).
    pub fn insert(&mut self, fix: TelemetryFix) -> QueuePushOutcome {
        let excess = (self.len + 1).saturating_sub(self.capacity);
        let evicted = self.discard(excess);
        if let Some(slot) = self.slots.get_mut(self.len) {
            *slot = fix;
            self.len += 1;
        }
        match u32::try_from(evicted) {
            Ok(0) => QueuePushOutcome::Stored,
            evicted => QueuePushOutcome::StoredWithEviction {
                evicted: evicted.unwrap_or(u32::MAX),
            },
        }
    }

    /// Drops up to `count` of the oldest fixes; returns how many.
    fn discard(&mut self, count: usize) -> usize {
        let count = count.min(self.len);
        if let Some(queued) = self.slots.get_mut(..self.len) {
            queued.rotate_left(count);
            self.len -= count;
        }
        count
    }
}

impl<const N: usize> TelemetryQueuePort for RamQueue<N> {
    type Error = SimFault;

    async fn push(&mut self, fix: &TelemetryFix) -> Result<QueuePushOutcome, SimFault> {
        if self.fail_push {
            return Err(SimFault);
        }
        Ok(self.insert(*fix))
    }

    async fn peek_batch(&mut self, out: &mut [TelemetryFix]) -> Result<usize, SimFault> {
        if self.fail_peek {
            return Err(SimFault);
        }
        let mut copied = 0;
        for (slot, fix) in out.iter_mut().zip(self.fixes()) {
            *slot = *fix;
            copied += 1;
        }
        Ok(copied)
    }

    async fn pop_batch(&mut self, count: usize) -> Result<usize, SimFault> {
        Ok(self.discard(count))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::vec::Vec;

    use embassy_futures::block_on;

    use super::*;
    use crate::telemetry::{Coordinates, UnixTime};

    fn fix(secs: u32) -> TelemetryFix {
        TelemetryFix::new(Coordinates::ORIGIN, UnixTime::from_secs(secs))
    }

    fn queued<const N: usize>(queue: &RamQueue<N>) -> Vec<u32> {
        let secs = |fix: &TelemetryFix| fix.recorded_at().as_secs();
        queue.fixes().iter().map(secs).collect()
    }

    #[test]
    fn ram_queue_is_a_fifo_that_evicts_the_oldest() {
        let mut queue = RamQueue::<3>::new();
        block_on(async {
            for secs in 1..=3 {
                assert_eq!(queue.push(&fix(secs)).await, Ok(QueuePushOutcome::Stored));
            }
            assert_eq!(
                queue.push(&fix(4)).await,
                Ok(QueuePushOutcome::StoredWithEviction { evicted: 1 })
            );
            assert_eq!(queued(&queue), [2, 3, 4]);

            let mut out = [TelemetryFix::PLACEHOLDER; 2];
            assert_eq!(queue.peek_batch(&mut out).await, Ok(2));
            assert_eq!(out, [fix(2), fix(3)]);
            assert_eq!(queue.pop_batch(2).await, Ok(2));
            assert_eq!(queued(&queue), [4]);
            assert_eq!(queue.peek_batch(&mut out).await, Ok(1));
            assert_eq!(queue.pop_batch(9).await, Ok(1), "only what is queued");
            assert_eq!(queue.pop_batch(1).await, Ok(0));
        });
    }

    #[test]
    fn ram_queue_faults_leave_the_queue_alone() {
        let mut queue = RamQueue::<4>::with_capacity(9);
        queue.fail_push = true;
        queue.fail_peek = true;
        queue.insert(fix(1));
        block_on(async {
            assert_eq!(queue.push(&fix(2)).await, Err(SimFault));
            let mut out = [TelemetryFix::PLACEHOLDER; 1];
            assert_eq!(queue.peek_batch(&mut out).await, Err(SimFault));
        });
        assert_eq!(queued(&queue), [1]);
    }
}
