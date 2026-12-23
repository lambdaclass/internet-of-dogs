//! Upload outcomes and the retry backoff that protects the battery when the
//! backend or the cellular network is unavailable.
//!
//! All times are seconds on the monotonic wake clock
//! ([`crate::rtc_state::RtcState::monotonic_secs`]), which accumulates
//! active and deep-sleep time across wakes. Backoff therefore works before
//! GNSS has ever produced a UTC timestamp.
//!
//! Jitter is deterministic: a pure integer hash of a caller-provided seed
//! (the boot counter) and the failure count. No RNG peripheral is needed and
//! the behaviour is reproducible in tests, while a fleet of collars that lost
//! the network at the same moment still spreads its retries.

/// What the backend (or the network) made of one upload request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UploadOutcome {
    /// `2xx`: the batch was stored. Pop it and reset the backoff.
    Accepted,
    /// `409 Conflict`: the backend already holds these
    /// `(device_id, recorded_at)` rows (an earlier upload succeeded but its
    /// response was lost). An idempotent acknowledgement: pop, reset backoff.
    DuplicateAccepted,
    /// `400`/`413`/`415`/`422`: the request can never succeed as sent. The
    /// wake cycle isolates and drops the offending fix(es) instead of
    /// blocking the queue behind them; no backoff.
    MalformedRejected,
    /// `401`/`403`/`404`/`410`: credentials or device registration problem.
    /// Keep the data and retry only after a long backoff.
    AuthOrDeviceRejected,
    /// `5xx`, `408`, `429`, or any other status: retry with exponential
    /// backoff. Transport failures (timeouts, PDP attach) are reported as
    /// `Err` by [`crate::ports::TelemetryUplink`] and treated the same way.
    TransientFailure,
}

impl UploadOutcome {
    /// Maps an HTTP status code from the backend
    /// (`POST /api/v1/telemetry`: `201` stored, `400` validation, `404`
    /// unknown device, `409` conflict, `413` body too large, `415` media type).
    #[must_use]
    pub const fn from_http_status(status: u16) -> Self {
        match status {
            409 => Self::DuplicateAccepted,
            200..=299 => Self::Accepted,
            400 | 413 | 415 | 422 => Self::MalformedRejected,
            401 | 403 | 404 | 410 => Self::AuthOrDeviceRejected,
            _ => Self::TransientFailure,
        }
    }

    /// `true` when the backend holds the batch, so it may be popped.
    #[must_use]
    pub const fn is_ack(self) -> bool {
        matches!(self, Self::Accepted | Self::DuplicateAccepted)
    }
}

/// Backoff tuning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BackoffPolicy {
    /// Delay after the first transient failure, seconds.
    pub base_s: u32,
    /// Ceiling of the exponential delay (applied before jitter), seconds.
    pub cap_s: u32,
    /// Delay after an authentication/registration rejection, seconds.
    pub auth_failure_s: u32,
    /// Symmetric jitter, percent of the delay (clamped to 100).
    pub jitter_pct: u8,
}

impl BackoffPolicy {
    /// 120 s base, 30 min cap, 1 h after auth rejections, ±15 % jitter.
    pub const DEFAULT: Self = Self {
        base_s: 120,
        cap_s: 1800,
        auth_failure_s: 3600,
        jitter_pct: 15,
    };

    /// Un-jittered delay after the `failures`-th consecutive transient
    /// failure (`failures >= 1`): `base * 2^(failures - 1)`, capped.
    #[must_use]
    pub const fn nominal_transient_delay_s(&self, failures: u16) -> u32 {
        capped_doubling(self.base_s, failures.saturating_sub(1), self.cap_s)
    }

    /// Jittered delay after the `failures`-th consecutive transient failure.
    /// Never 0.
    #[must_use]
    pub const fn transient_delay_s(&self, failures: u16, seed: u32) -> u32 {
        jitter(
            self.nominal_transient_delay_s(failures),
            self.jitter_pct,
            entropy(seed, failures),
        )
    }

    /// Jittered delay after an authentication/registration rejection.
    /// Never 0.
    #[must_use]
    pub const fn auth_delay_s(&self, failures: u16, seed: u32) -> u32 {
        jitter(
            self.auth_failure_s,
            self.jitter_pct,
            entropy(seed ^ 0xA5A5_A5A5, failures),
        )
    }
}

impl Default for BackoffPolicy {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// `base * 2^doublings`, at most `cap`. Never overflows.
#[must_use]
pub(crate) const fn capped_doubling(base: u32, doublings: u16, cap: u32) -> u32 {
    // 32 doublings take any non-zero u32 past the largest cap, and keep the
    // shifted value within u64.
    let exponent = if doublings > 32 { 32 } else { doublings };
    let raw = (base as u64) << exponent;
    if raw > cap as u64 {
        cap
    } else {
        // Lossless: raw <= cap, a u32.
        raw as u32
    }
}

/// Spreads `delay_s` uniformly over `delay ± delay * pct / 100` using
/// `entropy`. The result is at least 1 s and saturates at `u32::MAX`.
#[must_use]
pub const fn jitter(delay_s: u32, pct: u8, entropy: u32) -> u32 {
    let pct = if pct > 100 { 100 } else { pct as u64 };
    let delay = delay_s as u64;
    let spread = delay * pct / 100;
    let low = delay - spread;
    // span >= 1, so the remainder is well defined.
    let span = 2 * spread + 1;
    let jittered = low + (entropy as u64) % span;
    if jittered == 0 {
        1
    } else if jittered > u32::MAX as u64 {
        u32::MAX
    } else {
        jittered as u32
    }
}

/// Deterministic 32-bit mixing of a seed and a failure count
/// (the `lowbias32` finaliser by Chris Wellons).
#[must_use]
const fn entropy(seed: u32, failures: u16) -> u32 {
    mix32(seed ^ mix32(failures as u32 ^ 0x9E37_79B9))
}

const fn mix32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x
}

/// Retry state, kept in RTC memory across deep sleep.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BackoffState {
    consecutive_failures: u16,
    next_attempt_s: u32,
}

impl BackoffState {
    /// No failures recorded: uploads are due immediately.
    pub const IDLE: Self = Self {
        consecutive_failures: 0,
        next_attempt_s: 0,
    };

    /// Rebuilds a state from its persisted parts.
    #[must_use]
    pub const fn from_parts(consecutive_failures: u16, next_attempt_s: u32) -> Self {
        Self {
            consecutive_failures,
            next_attempt_s,
        }
    }

    /// Failed upload attempts since the last acknowledged batch.
    #[must_use]
    pub const fn consecutive_failures(&self) -> u16 {
        self.consecutive_failures
    }

    /// Monotonic time of the earliest next upload attempt.
    #[must_use]
    pub const fn next_attempt_s(&self) -> u32 {
        self.next_attempt_s
    }

    /// `true` if an upload may be attempted at `now_s`.
    #[must_use]
    pub const fn is_due(&self, now_s: u32) -> bool {
        now_s >= self.next_attempt_s
    }

    /// Seconds until the next attempt is allowed (0 when due).
    #[must_use]
    pub const fn remaining_s(&self, now_s: u32) -> u32 {
        self.next_attempt_s.saturating_sub(now_s)
    }

    /// Records a transient failure at `now_s` with [`BackoffPolicy::DEFAULT`].
    pub fn record_transient_failure(&mut self, now_s: u32, seed: u32) {
        self.record_transient_failure_with(&BackoffPolicy::DEFAULT, now_s, seed);
    }

    /// Records a transient failure at `now_s`: the delay doubles per
    /// consecutive failure, up to `policy.cap_s`, then jitter is applied.
    pub fn record_transient_failure_with(&mut self, policy: &BackoffPolicy, now_s: u32, seed: u32) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let delay = policy.transient_delay_s(self.consecutive_failures, seed);
        self.next_attempt_s = now_s.saturating_add(delay);
    }

    /// Records an authentication/registration rejection at `now_s` with
    /// [`BackoffPolicy::DEFAULT`].
    pub fn record_auth_failure(&mut self, now_s: u32, seed: u32) {
        self.record_auth_failure_with(&BackoffPolicy::DEFAULT, now_s, seed);
    }

    /// Records an authentication/registration rejection at `now_s`: a fixed
    /// long delay (`policy.auth_failure_s`), jittered.
    pub fn record_auth_failure_with(&mut self, policy: &BackoffPolicy, now_s: u32, seed: u32) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let delay = policy.auth_delay_s(self.consecutive_failures, seed);
        self.next_attempt_s = now_s.saturating_add(delay);
    }

    /// Clears the failure history after an acknowledged upload.
    pub fn reset(&mut self) {
        *self = Self::IDLE;
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;

    const POLICY: BackoffPolicy = BackoffPolicy::DEFAULT;

    #[test]
    fn http_statuses_map_to_outcomes() {
        assert_eq!(
            UploadOutcome::from_http_status(200),
            UploadOutcome::Accepted
        );
        assert_eq!(
            UploadOutcome::from_http_status(201),
            UploadOutcome::Accepted
        );
        assert_eq!(
            UploadOutcome::from_http_status(409),
            UploadOutcome::DuplicateAccepted
        );
        for status in [400, 413, 415, 422] {
            assert_eq!(
                UploadOutcome::from_http_status(status),
                UploadOutcome::MalformedRejected
            );
        }
        for status in [401, 403, 404, 410] {
            assert_eq!(
                UploadOutcome::from_http_status(status),
                UploadOutcome::AuthOrDeviceRejected
            );
        }
        for status in [0, 100, 302, 408, 429, 500, 502, 503, 504, 599, u16::MAX] {
            assert_eq!(
                UploadOutcome::from_http_status(status),
                UploadOutcome::TransientFailure,
                "status {status}"
            );
        }
        assert!(UploadOutcome::Accepted.is_ack());
        assert!(UploadOutcome::DuplicateAccepted.is_ack());
        assert!(!UploadOutcome::MalformedRejected.is_ack());
    }

    #[test]
    fn nominal_delay_doubles_then_caps() {
        let delays: [u32; 7] = core::array::from_fn(|index| {
            POLICY.nominal_transient_delay_s(u16::try_from(index + 1).unwrap())
        });
        assert_eq!(delays, [120, 240, 480, 960, 1800, 1800, 1800]);
        assert_eq!(POLICY.nominal_transient_delay_s(0), 120);
        assert_eq!(POLICY.nominal_transient_delay_s(u16::MAX), 1800);
    }

    #[test]
    fn nominal_delay_never_overflows() {
        let huge = BackoffPolicy {
            base_s: u32::MAX,
            cap_s: u32::MAX,
            auth_failure_s: u32::MAX,
            jitter_pct: 100,
        };
        for failures in [1, 2, 33, 34, u16::MAX] {
            assert_eq!(huge.nominal_transient_delay_s(failures), u32::MAX);
            let delay = huge.transient_delay_s(failures, 0xDEAD_BEEF);
            assert!(delay >= 1);
        }
    }

    #[test]
    fn jitter_stays_within_bounds_and_is_never_zero() {
        for entropy in [0, 1, 7, 0x8000_0000, u32::MAX] {
            let delay = jitter(1000, 15, entropy);
            assert!((850..=1150).contains(&delay), "{delay}");
        }
        assert_eq!(jitter(0, 15, 12345), 1);
        assert_eq!(jitter(1, 100, 0), 1);
        assert_eq!(jitter(u32::MAX, 100, u32::MAX), u32::MAX);
        // Zero jitter is the identity (except for 0 -> 1).
        assert_eq!(jitter(777, 0, 999), 777);
    }

    #[test]
    fn jitter_depends_on_seed() {
        let distinct: std::collections::BTreeSet<u32> = (0..64)
            .map(|seed| POLICY.transient_delay_s(1, seed))
            .collect();
        assert!(distinct.len() > 16, "jitter should spread retries");
    }

    #[test]
    fn state_machine_backs_off_and_resets() {
        let mut state = BackoffState::IDLE;
        assert!(state.is_due(0));

        state.record_transient_failure(1_000, 42);
        assert_eq!(state.consecutive_failures(), 1);
        let first = state.remaining_s(1_000);
        assert!((102..=138).contains(&first), "{first}");
        assert!(!state.is_due(1_000));
        assert!(state.is_due(1_000 + first));

        state.record_transient_failure(5_000, 42);
        let second = state.remaining_s(5_000);
        assert!((204..=276).contains(&second), "{second}");

        state.record_auth_failure(9_000, 42);
        let auth = state.remaining_s(9_000);
        assert!((3060..=4140).contains(&auth), "{auth}");

        state.reset();
        assert_eq!(state, BackoffState::IDLE);
        assert!(state.is_due(0));
    }

    #[test]
    fn deadline_saturates_near_the_end_of_time() {
        let mut state = BackoffState::IDLE;
        state.record_transient_failure(u32::MAX - 10, 1);
        assert_eq!(state.next_attempt_s(), u32::MAX);
        assert!(state.is_due(u32::MAX));
    }
}
