//! Movement detection and the adaptive duty cycle.
//!
//! - [`approx_distance_m`]: short-range ground distance without `libm`.
//! - [`next_stationary_state`]: tracks how long the pet has stayed put.
//! - [`compute_sleep_seconds`]: picks the next deep-sleep duration from the
//!   effective mode, the stationary streak and the battery tier.

use crate::battery::BatteryTier;
use crate::config::DeviceConfig;
use crate::cycle::TrackingMode;
use crate::telemetry::Coordinates;

/// Deep-sleep duration when the battery is [`BatteryTier::Critical`]
/// (which implies "not charging"): one upload-only wake per hour.
pub const CRITICAL_SLEEP_S: u32 = 3600;

/// The Normal interval starts stretching once this many consecutive fixes
/// stayed within [`DeviceConfig::stationary_radius_m`] of the anchor.
pub const STATIONARY_STRETCH_MIN_STREAK: u16 = 2;

/// Lower bound of any computed sleep, seconds. Guards against a zero or
/// tiny sleep (a busy loop draining the battery) whatever the inputs.
pub const MIN_SLEEP_S: u32 = 15;

/// Upper bound of any computed sleep, seconds: the pet stays findable at
/// least every two hours.
pub const MAX_SLEEP_S: u32 = 2 * 3600;

/// Metres per microdegree of a great circle on the IUGG mean Earth sphere
/// (R = 6 371 008.8 m): `2 * pi * R / 360e6`.
const METRES_PER_MICRODEGREE: f32 = 0.111_194_93;

const RADIANS_PER_MICRODEGREE: f32 = core::f32::consts::PI / 180.0e6;

const FULL_TURN_MICRODEG: i64 = 360_000_000;
const HALF_TURN_MICRODEG: i64 = 180_000_000;

/// Approximate ground distance between two positions, in whole metres
/// (rounded to nearest, saturating at `u32::MAX`).
///
/// Equirectangular projection at the mean latitude, with an even Taylor
/// polynomial for `cos` (`|error| < 5e-7` on `[-pi/2, pi/2]`) and an integer
/// square root, so it needs neither `std` nor `libm` and cannot produce NaN.
/// Within a few kilometres (the stationary radius is at most 500 m) it agrees
/// with the haversine formula to well under 0.1 % plus rounding; it is not
/// meant for continental distances. Longitude differences wrap across the
/// antimeridian.
#[must_use]
pub fn approx_distance_m(a: Coordinates, b: Coordinates) -> u32 {
    let lat_a = i64::from(a.latitude().get());
    let lat_b = i64::from(b.latitude().get());
    let d_lat = lat_b - lat_a;
    let mut d_lon = i64::from(b.longitude().get()) - i64::from(a.longitude().get());
    if d_lon > HALF_TURN_MICRODEG {
        d_lon -= FULL_TURN_MICRODEG;
    } else if d_lon < -HALF_TURN_MICRODEG {
        d_lon += FULL_TURN_MICRODEG;
    }
    let mean_lat_rad = ((lat_a + lat_b) / 2) as f32 * RADIANS_PER_MICRODEGREE;

    let north_m = d_lat as f32 * METRES_PER_MICRODEGREE;
    let east_m = d_lon as f32 * METRES_PER_MICRODEGREE * cos_poly(mean_lat_rad);

    // Integer hypot on decimetres: |component| <= 2.2e8 dm, so the sum of
    // squares stays below 1e17, far inside u64.
    let north_dm = (north_m * 10.0) as i64;
    let east_dm = (east_m * 10.0) as i64;
    let sum_sq = north_dm.unsigned_abs() * north_dm.unsigned_abs()
        + east_dm.unsigned_abs() * east_dm.unsigned_abs();
    let distance_dm = sum_sq.isqrt();
    u32::try_from((distance_dm + 5) / 10).unwrap_or(u32::MAX)
}

/// `cos(x)` for `x` in `[-pi/2, pi/2]` (latitudes), Taylor series to `x^10`
/// in Horner form, clamped to `[0, 1]`.
fn cos_poly(x: f32) -> f32 {
    let x2 = x * x;
    let value = 1.0
        - x2 / 2.0 * (1.0 - x2 / 12.0 * (1.0 - x2 / 30.0 * (1.0 - x2 / 56.0 * (1.0 - x2 / 90.0))));
    value.clamp(0.0, 1.0)
}

/// Advances the stationary tracker with a new fix.
///
/// The anchor is the position where the current stationary period began. A
/// fix within `radius_m` of the anchor extends the streak and keeps the
/// anchor, so slow drift cannot hide movement; anything farther (or the very
/// first fix) starts a new period anchored at the fix with streak 0.
///
/// Returns the new `(anchor, streak)`.
#[must_use]
pub fn next_stationary_state(
    anchor: Option<Coordinates>,
    streak: u16,
    fix: Coordinates,
    radius_m: u16,
) -> (Coordinates, u16) {
    match anchor {
        Some(anchor) if approx_distance_m(anchor, fix) <= u32::from(radius_m) => {
            (anchor, streak.saturating_add(1))
        }
        _ => (fix, 0),
    }
}

/// Next deep-sleep duration in seconds.
///
/// - Critical battery ([`BatteryTier::Critical`]): [`CRITICAL_SLEEP_S`], or
///   longer if the upload backoff has more than that left. A critical wake
///   exists only to upload, so waking before the backoff expires would be
///   wasted.
/// - Live mode ([`TrackingMode::Live`]): `live_interval_s`, never stretched.
/// - Normal mode ([`TrackingMode::Normal`]): `normal_interval_s`, doubled for
///   every stationary fix from [`STATIONARY_STRETCH_MIN_STREAK`] on
///   (`normal * 2^(streak - 1)`) up to `stationary_max_interval_s`. The
///   first fix that moves resets the streak, and with it the interval.
/// - Eco mode ([`TrackingMode::Eco`]): `eco_interval_s`.
///
/// The result is clamped to [`MIN_SLEEP_S`]`..=`[`MAX_SLEEP_S`].
#[must_use]
pub fn compute_sleep_seconds(
    mode: TrackingMode,
    config: &DeviceConfig,
    stationary_streak: u16,
    tier: BatteryTier,
    backoff_remaining_s: u32,
) -> u32 {
    let sleep = if tier == BatteryTier::Critical {
        CRITICAL_SLEEP_S.max(backoff_remaining_s)
    } else {
        match mode {
            TrackingMode::Live => config.live_interval_s,
            TrackingMode::Normal => stretched_interval(
                config.normal_interval_s,
                stationary_streak,
                config.stationary_max_interval_s,
            ),
            TrackingMode::Eco => config.eco_interval_s,
        }
    };
    sleep.clamp(MIN_SLEEP_S, MAX_SLEEP_S)
}

fn stretched_interval(normal_s: u32, streak: u16, max_s: u32) -> u32 {
    if streak < STATIONARY_STRETCH_MIN_STREAK {
        return normal_s;
    }
    // streak >= 2, so the exponent is >= 1; >= 32 doublings saturate anyway.
    let exponent = u32::from(streak - 1).min(32);
    let stretched = u64::from(normal_s) << exponent;
    // A cap below `normal` (invalid config) must not shrink the interval.
    let cap = u64::from(max_s.max(normal_s));
    u32::try_from(stretched.min(cap)).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::MicroDegrees;

    fn at(lat: i32, lon: i32) -> Coordinates {
        Coordinates::new(MicroDegrees::new(lat), MicroDegrees::new(lon)).unwrap()
    }

    #[test]
    fn distance_basics() {
        let p = at(-34_603_700, -58_381_600);
        assert_eq!(approx_distance_m(p, p), 0);
        // 0.001 deg of latitude is ~111.2 m everywhere.
        assert_eq!(approx_distance_m(p, at(-34_602_700, -58_381_600)), 111);
        // 0.001 deg of longitude at 60 deg is ~55.6 m.
        assert_eq!(
            approx_distance_m(at(60_000_000, 0), at(60_000_000, 1_000)),
            56
        );
        // Symmetric.
        let q = at(-34_600_000, -58_380_000);
        assert_eq!(approx_distance_m(p, q), approx_distance_m(q, p));
    }

    #[test]
    fn distance_wraps_across_the_antimeridian() {
        let west = at(0, 179_999_500);
        let east = at(0, -179_999_500);
        // 0.001 deg apart across the date line, not 359.999 deg.
        assert_eq!(approx_distance_m(west, east), 111);
    }

    #[test]
    fn distance_survives_extreme_inputs() {
        let corners = [
            at(90_000_000, 180_000_000),
            at(-90_000_000, -180_000_000),
            at(90_000_000, -180_000_000),
            at(0, 0),
        ];
        for a in corners {
            for b in corners {
                let _ = approx_distance_m(a, b); // must not panic
            }
        }
        // Pole to pole along a meridian: ~20 015 km.
        let d = approx_distance_m(at(90_000_000, 0), at(-90_000_000, 0));
        assert!((20_000_000..20_030_000).contains(&d), "{d}");
    }

    #[test]
    fn cos_polynomial_is_accurate_on_latitudes() {
        let mut x = -core::f64::consts::FRAC_PI_2;
        while x <= core::f64::consts::FRAC_PI_2 {
            let approx = f64::from(cos_poly(x as f32));
            let exact = libm_free_cos(x);
            assert!((approx - exact).abs() < 2e-6, "x={x}: {approx} vs {exact}");
            x += 0.001;
        }
    }

    /// Reference cosine via a long Taylor series in f64 (tests have no libm).
    fn libm_free_cos(x: f64) -> f64 {
        let mut term = 1.0;
        let mut sum = 1.0;
        for n in 1..30 {
            term *= -x * x / f64::from((2 * n - 1) * (2 * n));
            sum += term;
        }
        sum
    }

    #[test]
    fn stationary_tracker_keeps_the_anchor() {
        let home = at(-34_603_700, -58_381_600);
        let (anchor, streak) = next_stationary_state(None, 0, home, 25);
        assert_eq!((anchor, streak), (home, 0));

        // 11 m north: still home.
        let (anchor, streak) =
            next_stationary_state(Some(anchor), streak, at(-34_603_600, -58_381_600), 25);
        assert_eq!((anchor, streak), (home, 1));

        // Drift 22 m from home (but 11 m from the last fix): still home.
        let (anchor, streak) =
            next_stationary_state(Some(anchor), streak, at(-34_603_500, -58_381_600), 25);
        assert_eq!((anchor, streak), (home, 2));

        // 33 m from home: moved. New anchor, streak reset.
        let moved = at(-34_603_400, -58_381_600);
        let (anchor, streak) = next_stationary_state(Some(anchor), streak, moved, 25);
        assert_eq!((anchor, streak), (moved, 0));

        // Saturates.
        assert_eq!(
            next_stationary_state(Some(moved), u16::MAX, moved, 25).1,
            u16::MAX
        );
    }

    #[test]
    fn sleep_follows_mode_and_stretches_when_stationary() {
        let config = DeviceConfig::DEFAULT;
        let sleep =
            |mode, streak| compute_sleep_seconds(mode, &config, streak, BatteryTier::Normal, 0);

        assert_eq!(sleep(TrackingMode::Live, 50), 30);
        assert_eq!(sleep(TrackingMode::Eco, 50), 900);

        let normal: [u32; 7] =
            core::array::from_fn(|streak| sleep(TrackingMode::Normal, streak as u16));
        assert_eq!(normal, [300, 300, 600, 1200, 1800, 1800, 1800]);
        assert_eq!(sleep(TrackingMode::Normal, u16::MAX), 1800);
    }

    #[test]
    fn critical_sleeps_long_and_respects_backoff() {
        let config = DeviceConfig::DEFAULT;
        for mode in [TrackingMode::Normal, TrackingMode::Live, TrackingMode::Eco] {
            assert_eq!(
                compute_sleep_seconds(mode, &config, 0, BatteryTier::Critical, 0),
                CRITICAL_SLEEP_S
            );
        }
        assert_eq!(
            compute_sleep_seconds(TrackingMode::Eco, &config, 0, BatteryTier::Critical, 4000),
            4000
        );
        assert_eq!(
            compute_sleep_seconds(
                TrackingMode::Eco,
                &config,
                0,
                BatteryTier::Critical,
                u32::MAX
            ),
            MAX_SLEEP_S
        );
        // Backoff never stretches a non-critical wake: fixes keep their cadence.
        assert_eq!(
            compute_sleep_seconds(TrackingMode::Normal, &config, 0, BatteryTier::Low, 1800),
            300
        );
    }

    #[test]
    fn sleep_is_clamped_even_for_invalid_configs() {
        let mut config = DeviceConfig::DEFAULT;
        config.live_interval_s = 0;
        config.eco_interval_s = u32::MAX;
        config.normal_interval_s = 600;
        config.stationary_max_interval_s = 10; // below normal
        assert_eq!(
            compute_sleep_seconds(TrackingMode::Live, &config, 0, BatteryTier::Normal, 0),
            MIN_SLEEP_S
        );
        assert_eq!(
            compute_sleep_seconds(TrackingMode::Eco, &config, 0, BatteryTier::Normal, 0),
            MAX_SLEEP_S
        );
        assert_eq!(
            compute_sleep_seconds(TrackingMode::Normal, &config, 9, BatteryTier::Normal, 0),
            600
        );
    }
}
