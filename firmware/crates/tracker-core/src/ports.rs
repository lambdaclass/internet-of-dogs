//! Hardware ports: the traits through which the firmware core reaches the
//! outside world.
//!
//! The board crate implements them on top of the SIM7080G and AXP2101
//! drivers; `tools/host-sim` implements them with in-memory fakes so the
//! same core logic runs end to end on the development host.
//!
//! The traits use `async fn` directly. The firmware runs on a single-core
//! Embassy executor, so the futures do not need to be `Send`.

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

/// Uplink that delivers telemetry batches to the backend.
#[allow(
    async_fn_in_trait,
    reason = "single-core Embassy executor: futures never cross threads, so no Send bound is needed"
)]
pub trait TelemetryUplink {
    /// Transport-specific failure.
    type Error;

    /// Uploads `batch` in order. On success every fix has been accepted.
    ///
    /// # Errors
    ///
    /// Returns the transport error; the caller keeps the batch queued.
    async fn upload(&mut self, batch: &[TelemetryFix]) -> Result<(), Self::Error>;
}

#[cfg(test)]
mod tests {
    use embassy_futures::block_on;

    use super::*;
    use crate::telemetry::{Coordinates, MicroDegrees, UnixTime};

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

        async fn upload(&mut self, batch: &[TelemetryFix]) -> Result<(), ()> {
            self.accepted += batch.len();
            Ok(())
        }
    }

    #[test]
    fn ports_compose_into_a_fix_and_upload_cycle() {
        let origin = Coordinates::new(MicroDegrees::new(0), MicroDegrees::new(0)).unwrap();
        let mut gnss = FixedPosition(TelemetryFix::new(origin, UnixTime::from_secs(1)));
        let mut uplink = CountingUplink::default();

        block_on(async {
            let fix = gnss.acquire_fix(30).await.unwrap();
            uplink.upload(&[fix, fix]).await.unwrap();
        });

        assert_eq!(uplink.accepted, 2);
    }
}
