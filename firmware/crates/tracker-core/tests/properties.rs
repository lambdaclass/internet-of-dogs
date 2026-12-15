//! Property tests for the pure policy pieces of `tracker-core`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use std::fmt::Write as _;

use proptest::prelude::*;
use tracker_core::backoff::{BackoffPolicy, jitter};
use tracker_core::battery::{
    CRITICAL_BATTERY_PCT, CRITICAL_EXIT_PCT, LOW_BATTERY_PCT, LOW_EXIT_PCT,
};
use tracker_core::config::{bounds, format_uuid};
use tracker_core::policy::{
    CRITICAL_SLEEP_S, MAX_SLEEP_S, MIN_SLEEP_S, approx_distance_m, compute_sleep_seconds,
};
use tracker_core::rtc_state::{
    BOOT_LOOP_SLEEP_S, BOOT_LOOP_WINDOW_S, RTC_STATE_MAGIC, crc32, panic_code,
};
use tracker_core::{
    BackoffState, BatteryPercent, BatteryTier, Coordinates, DeviceConfig, MicroDegrees, ResetCause,
    RtcState, SleepMeta, TrackingMode, UnixTime, classify_battery_tier_with_hysteresis,
    panic_location_code,
};

/// Mean Earth radius matching `policy::METRES_PER_MICRODEGREE`.
const EARTH_RADIUS_M: f64 = 6_371_008.8;

fn arb_tier() -> impl Strategy<Value = BatteryTier> {
    prop_oneof![
        Just(BatteryTier::Normal),
        Just(BatteryTier::Low),
        Just(BatteryTier::Critical)
    ]
}

fn arb_mode() -> impl Strategy<Value = TrackingMode> {
    prop_oneof![
        Just(TrackingMode::Live),
        Just(TrackingMode::Normal),
        Just(TrackingMode::Eco)
    ]
}

fn arb_coordinates() -> impl Strategy<Value = Coordinates> {
    (-90_000_000..=90_000_000_i32, -180_000_000..=180_000_000_i32).prop_map(|(lat, lon)| {
        Coordinates::new(MicroDegrees::new(lat), MicroDegrees::new(lon)).unwrap()
    })
}

fn arb_rtc_state() -> impl Strategy<Value = RtcState> {
    (
        (
            any::<u32>(),
            any::<u32>(),
            any::<u8>(),
            any::<u32>(),
            any::<u16>(),
        ),
        (
            arb_tier(),
            proptest::option::of(arb_coordinates()),
            any::<u16>(),
        ),
        (
            any::<u16>(),
            any::<u32>(),
            proptest::option::of(any::<u32>()),
        ),
        (any::<u32>(), any::<u32>(), any::<u32>()),
    )
        .prop_map(
            |(
                (
                    boot_count,
                    monotonic_secs,
                    panic_count_window,
                    panic_window_start_s,
                    last_panic_code,
                ),
                (last_battery_tier, last_fix, stationary_streak),
                (failures, next_attempt_s, utc),
                (dropped_malformed, dropped_queue_full, modem_hard_resets),
            )| RtcState {
                boot_count,
                monotonic_secs,
                panic_count_window,
                panic_window_start_s,
                last_panic_code,
                last_battery_tier,
                last_fix,
                stationary_streak,
                backoff: BackoffState::from_parts(failures, next_attempt_s),
                last_known_utc: utc.map(UnixTime::from_secs),
                dropped_malformed,
                dropped_queue_full,
                modem_hard_resets,
            },
        )
}

/// Any combination of field values, valid or not (each drawn a little beyond
/// its bounds so both sides of every rule are exercised).
fn arb_any_config() -> impl Strategy<Value = DeviceConfig> {
    (
        (
            arb_mode(),
            0..4000_u32,
            0..400_u32,
            200..8000_u32,
            0..8000_u32,
        ),
        (0..600_u16, 0..400_u16, 0..400_u16, 0..40_u8),
        (any::<u32>(), any::<[u8; 16]>()),
    )
        .prop_map(
            |(
                (
                    tracking_mode,
                    normal_interval_s,
                    live_interval_s,
                    eco_interval_s,
                    stationary_max_interval_s,
                ),
                (
                    stationary_radius_m,
                    gnss_timeout_warm_s,
                    gnss_timeout_cold_s,
                    max_batches_per_wake,
                ),
                (config_version, device_id),
            )| DeviceConfig {
                tracking_mode,
                normal_interval_s,
                live_interval_s,
                eco_interval_s,
                stationary_max_interval_s,
                stationary_radius_m,
                gnss_timeout_warm_s,
                gnss_timeout_cold_s,
                max_batches_per_wake,
                config_version,
                device_id,
            },
        )
}

/// Valid configurations, built field by field within the dependent bounds.
fn arb_valid_config() -> impl Strategy<Value = DeviceConfig> {
    (bounds::LIVE_INTERVAL_S, bounds::GNSS_TIMEOUT_WARM_S)
        .prop_flat_map(|(live, warm)| {
            (
                Just(live),
                live.max(*bounds::NORMAL_INTERVAL_S.start())..=*bounds::NORMAL_INTERVAL_S.end(),
                Just(warm),
                warm..=*bounds::GNSS_TIMEOUT_COLD_S.end(),
            )
        })
        .prop_flat_map(|(live, normal, warm, cold)| {
            (
                (Just(live), Just(normal), Just(warm), Just(cold)),
                normal.max(*bounds::ECO_INTERVAL_S.start())..=*bounds::ECO_INTERVAL_S.end(),
                normal..=*bounds::STATIONARY_MAX_INTERVAL_S.end(),
                (
                    arb_mode(),
                    bounds::STATIONARY_RADIUS_M,
                    bounds::MAX_BATCHES_PER_WAKE,
                ),
                (any::<u32>(), any::<[u8; 16]>()),
            )
        })
        .prop_map(
            |(
                (live, normal, warm, cold),
                eco,
                stationary_max,
                (tracking_mode, radius, batches),
                (config_version, device_id),
            )| DeviceConfig {
                tracking_mode,
                normal_interval_s: normal,
                live_interval_s: live,
                eco_interval_s: eco,
                stationary_max_interval_s: stationary_max,
                stationary_radius_m: radius,
                gnss_timeout_warm_s: warm,
                gnss_timeout_cold_s: cold,
                max_batches_per_wake: batches,
                config_version,
                device_id,
            },
        )
}

/// Valid configurations with one numeric field nudged by up to +-3, to probe
/// every boundary of [`DeviceConfig::validate`].
fn arb_boundary_config() -> impl Strategy<Value = DeviceConfig> {
    (arb_valid_config(), 0..8_usize, -3..=3_i32).prop_map(|(mut config, field, delta)| {
        let nudge32 = |value: u32| value.saturating_add_signed(delta);
        let nudge16 = |value: u16| value.saturating_add_signed(delta as i16);
        match field {
            0 => config.normal_interval_s = nudge32(config.normal_interval_s),
            1 => config.live_interval_s = nudge32(config.live_interval_s),
            2 => config.eco_interval_s = nudge32(config.eco_interval_s),
            3 => config.stationary_max_interval_s = nudge32(config.stationary_max_interval_s),
            4 => config.stationary_radius_m = nudge16(config.stationary_radius_m),
            5 => config.gnss_timeout_warm_s = nudge16(config.gnss_timeout_warm_s),
            6 => config.gnss_timeout_cold_s = nudge16(config.gnss_timeout_cold_s),
            _ => {
                config.max_batches_per_wake = config
                    .max_batches_per_wake
                    .saturating_add_signed(delta as i8)
            }
        }
        config
    })
}

/// The validation rules, restated independently of the implementation.
fn spec_valid(c: &DeviceConfig) -> bool {
    bounds::LIVE_INTERVAL_S.contains(&c.live_interval_s)
        && bounds::NORMAL_INTERVAL_S.contains(&c.normal_interval_s)
        && bounds::ECO_INTERVAL_S.contains(&c.eco_interval_s)
        && c.live_interval_s <= c.normal_interval_s
        && c.normal_interval_s <= c.eco_interval_s
        && bounds::STATIONARY_MAX_INTERVAL_S.contains(&c.stationary_max_interval_s)
        && c.stationary_max_interval_s >= c.normal_interval_s
        && bounds::STATIONARY_RADIUS_M.contains(&c.stationary_radius_m)
        && bounds::GNSS_TIMEOUT_WARM_S.contains(&c.gnss_timeout_warm_s)
        && bounds::GNSS_TIMEOUT_COLD_S.contains(&c.gnss_timeout_cold_s)
        && c.gnss_timeout_warm_s <= c.gnss_timeout_cold_s
        && bounds::MAX_BATCHES_PER_WAKE.contains(&c.max_batches_per_wake)
}

fn rank(tier: BatteryTier) -> u8 {
    match tier {
        BatteryTier::Critical => 0,
        BatteryTier::Low => 1,
        BatteryTier::Normal => 2,
    }
}

fn hysteresis(level: u8, charging: bool, previous: BatteryTier) -> BatteryTier {
    classify_battery_tier_with_hysteresis(BatteryPercent::new(level).unwrap(), charging, previous)
}

fn haversine_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (lat_a, lon_a) = (a.0.to_radians(), a.1.to_radians());
    let (lat_b, lon_b) = (b.0.to_radians(), b.1.to_radians());
    let h = ((lat_b - lat_a) / 2.0).sin().powi(2)
        + lat_a.cos() * lat_b.cos() * ((lon_b - lon_a) / 2.0).sin().powi(2);
    2.0 * EARTH_RADIUS_M * h.sqrt().asin()
}

/// Point reached from `start` (degrees) after `distance_m` on `bearing_rad`
/// along a great circle, longitude normalised to `[-180, 180]`.
fn destination(start: (f64, f64), bearing_rad: f64, distance_m: f64) -> (f64, f64) {
    let (lat, lon) = (start.0.to_radians(), start.1.to_radians());
    let angle = distance_m / EARTH_RADIUS_M;
    let lat2 = (lat.sin() * angle.cos() + lat.cos() * angle.sin() * bearing_rad.cos()).asin();
    let lon2 = lon
        + (bearing_rad.sin() * angle.sin() * lat.cos()).atan2(angle.cos() - lat.sin() * lat2.sin());
    let mut lon2 = lon2.to_degrees();
    if lon2 > 180.0 {
        lon2 -= 360.0;
    } else if lon2 < -180.0 {
        lon2 += 360.0;
    }
    (lat2.to_degrees(), lon2)
}

fn to_coordinates(point: (f64, f64)) -> Coordinates {
    let micro = |degrees: f64| MicroDegrees::new((degrees * 1e6).round() as i32);
    Coordinates::new(micro(point.0), micro(point.1)).unwrap()
}

fn to_degrees(c: Coordinates) -> (f64, f64) {
    (
        f64::from(c.latitude().get()) / 1e6,
        f64::from(c.longitude().get()) / 1e6,
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    #[test]
    fn hysteresis_is_stable(level in 0..=100_u8, charging: bool, previous in arb_tier()) {
        let tier = hysteresis(level, charging, previous);
        // Re-evaluating the same reading never changes the tier again.
        prop_assert_eq!(hysteresis(level, charging, tier), tier);
    }

    #[test]
    fn hysteresis_respects_the_bands(level in 0..=100_u8, previous in arb_tier()) {
        prop_assert_eq!(hysteresis(level, true, previous), BatteryTier::Normal);
        let tier = hysteresis(level, false, previous);
        if level <= CRITICAL_BATTERY_PCT {
            prop_assert_eq!(tier, BatteryTier::Critical);
        }
        if level >= LOW_EXIT_PCT {
            prop_assert_eq!(tier, BatteryTier::Normal);
        }
        if level <= LOW_BATTERY_PCT {
            prop_assert_ne!(tier, BatteryTier::Normal);
        }
        // Transitions happen only at the documented thresholds.
        if rank(tier) > rank(previous) {
            let exit = if previous == BatteryTier::Critical { CRITICAL_EXIT_PCT } else { LOW_EXIT_PCT };
            prop_assert!(level >= exit, "{previous:?} -> {tier:?} at {level}%");
        }
        if rank(tier) < rank(previous) {
            let entry = if tier == BatteryTier::Critical { CRITICAL_BATTERY_PCT } else { LOW_BATTERY_PCT };
            prop_assert!(level <= entry, "{previous:?} -> {tier:?} at {level}%");
        }
    }

    #[test]
    fn hysteresis_is_monotonic_in_level(a in 0..=100_u8, b in 0..=100_u8, previous in arb_tier()) {
        let (low, high) = (a.min(b), a.max(b));
        prop_assert!(rank(hysteresis(low, false, previous)) <= rank(hysteresis(high, false, previous)));
    }

    #[test]
    fn small_oscillations_never_flip_the_tier_twice(
        start in 0..=100_u8,
        steps in proptest::collection::vec(-2..=2_i8, 1..200),
    ) {
        // Noise of +-2 % around any level: the tier may settle once, but it
        // never flaps back and forth (the bands are 5 % wide).
        let mut level = start;
        let mut tier = hysteresis(level, false, BatteryTier::Normal);
        let mut directions = Vec::new();
        for step in steps {
            let next_level = level.saturating_add_signed(step).min(100);
            if next_level.abs_diff(start) > 2 {
                continue;
            }
            level = next_level;
            let next = hysteresis(level, false, tier);
            if next != tier {
                directions.push(rank(next) > rank(tier));
            }
            tier = next;
        }
        prop_assert!(directions.windows(2).all(|pair| pair[0] == pair[1]), "{directions:?}");
    }

    #[test]
    fn jitter_stays_in_band(delay in any::<u32>(), pct in 0..=100_u8, entropy: u32) {
        let spread = u64::from(delay) * u64::from(pct) / 100;
        let value = u64::from(jitter(delay, pct, entropy));
        prop_assert!(value >= 1);
        prop_assert!(value >= u64::from(delay) - spread);
        prop_assert!(value <= (u64::from(delay) + spread).min(u64::from(u32::MAX)).max(1));
    }

    #[test]
    fn transient_backoff_is_bounded_and_monotone(failures in 1..=u16::MAX, seed: u32) {
        let policy = BackoffPolicy::DEFAULT;
        let nominal = policy.nominal_transient_delay_s(failures);
        prop_assert!(nominal >= policy.base_s.min(policy.cap_s));
        prop_assert!(nominal <= policy.cap_s);
        prop_assert!(policy.nominal_transient_delay_s(failures.saturating_add(1)) >= nominal);
        let delay = policy.transient_delay_s(failures, seed);
        prop_assert!(delay >= 1);
        prop_assert!(u64::from(delay) * 100 >= u64::from(nominal) * 85);
        prop_assert!(u64::from(delay) * 100 <= u64::from(nominal) * 115);
    }

    #[test]
    fn arbitrary_policies_never_overflow_or_return_zero(
        base_s: u32, cap_s: u32, auth_failure_s: u32, jitter_pct: u8, failures: u16, seed: u32,
    ) {
        let policy = BackoffPolicy { base_s, cap_s, auth_failure_s, jitter_pct };
        prop_assert!(policy.transient_delay_s(failures, seed) >= 1);
        prop_assert!(policy.auth_delay_s(failures, seed) >= 1);
        prop_assert!(policy.nominal_transient_delay_s(failures) <= cap_s);
    }

    #[test]
    fn backoff_state_never_overflows(
        failures: u16, next_attempt_s: u32, now: u32, seed: u32, auth: bool,
    ) {
        let mut state = BackoffState::from_parts(failures, next_attempt_s);
        if auth {
            state.record_auth_failure(now, seed);
        } else {
            state.record_transient_failure(now, seed);
        }
        prop_assert_eq!(state.consecutive_failures(), failures.saturating_add(1));
        prop_assert!(state.next_attempt_s() >= now);
        prop_assert!(state.next_attempt_s() > now || now == u32::MAX);
        prop_assert!(state.remaining_s(now) <= 3600 * 115 / 100);
        prop_assert!(state.is_due(state.next_attempt_s()));
        state.reset();
        prop_assert!(state.is_due(0));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn rtc_state_round_trips(state in arb_rtc_state()) {
        let bytes = state.encode();
        prop_assert_eq!(RtcState::decode(&bytes), Ok(state));
    }

    #[test]
    fn every_single_bit_flip_is_rejected(state in arb_rtc_state()) {
        let bytes = state.encode();
        for bit in 0..RtcState::ENCODED_LEN * 8 {
            let mut corrupted = bytes;
            corrupted[bit / 8] ^= 1 << (bit % 8);
            prop_assert!(RtcState::decode(&corrupted).is_err(), "bit {bit} slipped through");
            let (fallback, error) = RtcState::decode_or_default(&corrupted);
            prop_assert_eq!(fallback, RtcState::DEFAULT);
            prop_assert!(error.is_some());
        }
    }

    #[test]
    fn garbage_rtc_memory_never_panics(bytes: [u8; RtcState::ENCODED_LEN]) {
        prop_assert!(RtcState::decode(&bytes).is_err() || bytes.starts_with(&RTC_STATE_MAGIC));
    }

    #[test]
    fn re_signed_edits_decode_only_to_canonical_states(
        state in arb_rtc_state(),
        edits in proptest::collection::vec((0..RtcState::ENCODED_LEN - 4, any::<u8>()), 1..4),
    ) {
        // Arbitrary byte edits behind a valid CRC (a bug, not bit rot): the
        // field checks alone must keep invalid states out, and anything they
        // accept must be canonical, i.e. re-encode to the same bytes.
        let mut bytes = state.encode();
        for (offset, value) in edits {
            bytes[offset] = value;
        }
        let crc = crc32(&bytes[..RtcState::ENCODED_LEN - 4]);
        bytes[RtcState::ENCODED_LEN - 4..].copy_from_slice(&crc.to_le_bytes());
        match RtcState::decode(&bytes) {
            Ok(decoded) => prop_assert_eq!(decoded.encode(), bytes),
            Err(_) => prop_assert_eq!(RtcState::decode_or_default(&bytes).0, RtcState::DEFAULT),
        }
    }

    #[test]
    fn boot_loop_trips_only_on_dense_panics(
        start: u32,
        gaps in proptest::collection::vec(0..400_u32, 1..8),
    ) {
        let mut state = RtcState::DEFAULT;
        let mut now = start;
        let mut times = Vec::new();
        for gap in gaps {
            now = now.saturating_add(gap);
            state.record_panic(now, 1);
            times.push(now);
        }
        // Reference: the window opens at a panic and admits later panics
        // less than 120 s after its opening one.
        let mut window_start = times[0];
        let mut count = 0_u32;
        for &t in &times {
            if count > 0 && t - window_start < 120 {
                count += 1;
            } else {
                window_start = t;
                count = 1;
            }
        }
        prop_assert_eq!(state.is_boot_looping(now), count >= 3);
        prop_assert!(!state.is_boot_looping(window_start.saturating_add(120)) || window_start.checked_add(120).is_none());
    }

    #[test]
    fn distance_matches_haversine(
        lat in -60.0..60.0_f64,
        lon in -180.0..180.0_f64,
        bearing in 0.0..std::f64::consts::TAU,
        distance in 0.0..2000.0_f64,
    ) {
        let a = to_coordinates((lat, lon));
        let b = to_coordinates(destination(to_degrees(a), bearing, distance));
        let reference = haversine_m(to_degrees(a), to_degrees(b));
        let approx = f64::from(approx_distance_m(a, b));
        let tolerance = 1.0 + reference * 0.001;
        prop_assert!(
            (approx - reference).abs() <= tolerance,
            "approx {approx} m vs haversine {reference:.3} m"
        );
        prop_assert_eq!(approx_distance_m(b, a), approx_distance_m(a, b));
    }

    #[test]
    fn distance_is_total(a in arb_coordinates(), b in arb_coordinates()) {
        // Any pair of valid coordinates is accepted (no NaN, no panic).
        let _ = approx_distance_m(a, b);
        prop_assert_eq!(approx_distance_m(a, a), 0);
    }

    #[test]
    fn sleep_is_bounded(
        mode in arb_mode(), config in arb_any_config(), streak: u16, tier in arb_tier(), backoff: u32,
    ) {
        let sleep = compute_sleep_seconds(mode, &config, streak, tier, backoff);
        prop_assert!((MIN_SLEEP_S..=MAX_SLEEP_S).contains(&sleep));
        if tier == BatteryTier::Critical {
            prop_assert!(sleep >= CRITICAL_SLEEP_S);
        }
    }

    #[test]
    fn valid_configs_follow_the_policy(
        config in arb_valid_config(), streak in 0..64_u16, tier in prop_oneof![Just(BatteryTier::Normal), Just(BatteryTier::Low)], backoff: u32,
    ) {
        // The upload backoff never changes the fix cadence outside Critical.
        let sleep = |mode, streak| compute_sleep_seconds(mode, &config, streak, tier, backoff);
        prop_assert_eq!(sleep(TrackingMode::Live, streak), config.live_interval_s);
        prop_assert_eq!(sleep(TrackingMode::Eco, streak), config.eco_interval_s);
        let normal = sleep(TrackingMode::Normal, streak);
        prop_assert!(normal >= config.normal_interval_s);
        prop_assert!(normal <= config.stationary_max_interval_s);
        prop_assert!(sleep(TrackingMode::Normal, streak + 1) >= normal);
        if streak < 2 {
            prop_assert_eq!(normal, config.normal_interval_s);
        }
    }

    #[test]
    fn validate_matches_the_spec(
        config in prop_oneof![arb_any_config(), arb_valid_config(), arb_boundary_config()],
    ) {
        prop_assert_eq!(config.validate().is_ok(), spec_valid(&config));
    }

    #[test]
    fn uuid_text_matches_std_formatting(id: [u8; 16]) {
        let mut expected = String::new();
        for (index, byte) in id.iter().enumerate() {
            if matches!(index, 4 | 6 | 8 | 10) {
                expected.push('-');
            }
            write!(expected, "{byte:02x}").unwrap();
        }
        let text = format_uuid(&id);
        prop_assert_eq!(text.as_str(), expected.as_str());
    }
}

fn arb_sleep_meta() -> impl Strategy<Value = SleepMeta> {
    (any::<u32>(), any::<u32>(), any::<bool>(), any::<bool>()).prop_map(
        |(planned_sleep_s, pre_sleep_rtc_s, panic_recorded, deep_sleep_entered)| SleepMeta {
            planned_sleep_s,
            pre_sleep_rtc_s,
            panic_recorded,
            deep_sleep_entered,
        },
    )
}

// Milestone 4: sleep reconciliation, panic codes, the boot path.
proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn reconciled_clock_is_pre_sleep_plus_actual_sleep(
        pre in 0..=u32::MAX / 2,
        planned in 0..=u32::MAX / 4,
        actual in 0..=u32::MAX / 4,
    ) {
        // A consistent image: the wake ended at `pre` and projected `planned`.
        let mut state = RtcState { monotonic_secs: pre + planned, ..RtcState::DEFAULT };
        state.reconcile_sleep(planned, actual);
        prop_assert_eq!(state.monotonic_secs, pre + actual);
    }

    #[test]
    fn reconcile_is_bounded_and_moves_the_right_way(
        monotonic: u32,
        planned: u32,
        actual: u32,
    ) {
        let mut state = RtcState { monotonic_secs: monotonic, ..RtcState::DEFAULT };
        state.reconcile_sleep(planned, actual);
        let result = state.monotonic_secs;
        prop_assert!(result >= monotonic.saturating_sub(planned), "below the pre-sleep time");
        if actual <= planned {
            prop_assert!(result <= monotonic);
        }
        if actual >= planned {
            prop_assert!(result >= monotonic);
            prop_assert_eq!(result, monotonic.saturating_add(actual - planned));
        }
    }

    #[test]
    fn early_wakes_never_expire_backoff_or_boot_loop_windows_early(
        pre in 0..=u32::MAX / 2,
        planned in 1..=7_200_u32,
        actual_frac in 0.0..1.0_f64,
        backoff_delay in 1..=7_200_u32,
        window_age in 0..BOOT_LOOP_WINDOW_S,
    ) {
        let actual = (f64::from(planned) * actual_frac) as u32;
        let real_now = pre + actual;
        let window_start = pre.saturating_sub(window_age);
        let mut state = RtcState {
            monotonic_secs: pre + planned,
            backoff: BackoffState::from_parts(1, pre + backoff_delay),
            panic_count_window: 3,
            panic_window_start_s: window_start,
            ..RtcState::DEFAULT
        };
        state.reconcile_sleep(planned, actual);
        prop_assert_eq!(state.backoff.is_due(state.monotonic_secs), real_now >= pre + backoff_delay);
        prop_assert_eq!(
            state.is_boot_looping(state.monotonic_secs),
            real_now - window_start < BOOT_LOOP_WINDOW_S
        );
    }

    #[test]
    fn location_codes_stay_out_of_the_reserved_range(file in ".{0,64}", line: u32) {
        let code = panic_location_code(&file, line);
        prop_assert!(code >= panic_code::FIRST_LOCATION_CODE);
        prop_assert!(code > panic_code::RESERVED_MAX);
        prop_assert_eq!(code, panic_location_code(&file, line));
    }

    #[test]
    fn location_codes_separate_lines_of_one_file(
        file in "[a-z_/]{1,40}\\.rs",
        line in 0..=u32::MAX / 2,
        delta in 1..0xFF00_u32,
    ) {
        prop_assert_ne!(panic_location_code(&file, line), panic_location_code(&file, line + delta));
    }

    #[test]
    fn three_quick_crashes_trip_the_breaker_and_the_cooldown_clears_it(
        start in 0..=u32::MAX / 2,
        uptimes in proptest::array::uniform3(0..40_u32),
    ) {
        let mut state = RtcState { monotonic_secs: start, ..RtcState::DEFAULT };
        for (index, uptime) in uptimes.into_iter().enumerate() {
            // Before each crash the boot-time check sees no loop yet.
            prop_assert!(!state.is_boot_looping(state.monotonic_secs));
            let count = state.record_panic_at_uptime(uptime, 0x0B01);
            prop_assert_eq!(usize::from(count), index + 1);
        }
        prop_assert!(state.is_boot_looping(state.monotonic_secs));
        prop_assert_eq!(state.begin_boot_loop_cooldown(), BOOT_LOOP_SLEEP_S);
        prop_assert!(!state.is_boot_looping(state.monotonic_secs));
    }

    #[test]
    fn sleep_meta_round_trips_and_detects_every_bit_flip(meta in arb_sleep_meta()) {
        let bytes = meta.encode();
        prop_assert_eq!(SleepMeta::decode(&bytes), Ok(meta));
        for bit in 0..SleepMeta::ENCODED_LEN * 8 {
            let mut corrupted = bytes;
            corrupted[bit / 8] ^= 1 << (bit % 8);
            prop_assert!(SleepMeta::decode(&corrupted).is_err(), "bit {bit} slipped through");
        }
    }

    #[test]
    fn garbage_sleep_meta_never_panics(bytes: [u8; SleepMeta::ENCODED_LEN]) {
        if let Ok(meta) = SleepMeta::decode(&bytes) {
            prop_assert_eq!(meta.encode(), bytes);
        }
    }

    #[test]
    fn deep_sleep_wakes_land_on_real_time(
        state in arb_rtc_state(),
        pre_sleep_rtc_s in 0..=u32::MAX / 2,
        planned in 1..=7_200_u32,
        actual in 0..=10_000_u32,
    ) {
        let mut asleep = state;
        asleep.monotonic_secs = state.monotonic_secs.min(u32::MAX / 2) + planned;
        let pre = asleep.monotonic_secs - planned;
        let meta = SleepMeta::before_sleep(planned, pre_sleep_rtc_s);
        let mut woken = asleep;
        let effects =
            woken.apply_boot(true, Some(meta), ResetCause::DeepSleepWake, pre_sleep_rtc_s + actual);
        prop_assert_eq!(effects.reconciled_sleep, Some((planned, actual)));
        prop_assert_eq!(effects.hw_fault_recorded, None);
        prop_assert_eq!(woken.monotonic_secs, pre + actual);
        // Only the clock moves.
        woken.monotonic_secs = asleep.monotonic_secs;
        prop_assert_eq!(woken, asleep);
    }

    #[test]
    fn faults_are_counted_once(
        state in arb_rtc_state(),
        meta in proptest::option::of(arb_sleep_meta()),
        cause in prop_oneof![
            Just(ResetCause::PowerOn),
            Just(ResetCause::DeepSleepWake),
            Just(ResetCause::Software),
            Just(ResetCause::Watchdog),
            Just(ResetCause::Brownout),
            Just(ResetCause::Other),
        ],
        restored: bool,
        rtc_now_s: u32,
    ) {
        let mut after = state;
        let effects = after.apply_boot(restored, meta, cause, rtc_now_s);
        let announced = meta.is_some_and(|meta| meta.panic_recorded);
        match (cause.fault_code(), announced) {
            (Some(code), false) => {
                prop_assert_eq!(effects.hw_fault_recorded, Some(code));
                prop_assert_eq!(after.last_panic_code, code);
                prop_assert!(after.panic_count_window >= 1);
            }
            _ => {
                prop_assert_eq!(effects.hw_fault_recorded, None);
                prop_assert_eq!(after.panic_count_window, state.panic_count_window);
                prop_assert_eq!(after.last_panic_code, state.last_panic_code);
            }
        }
        // The state always survives an encode/decode round trip.
        prop_assert_eq!(RtcState::decode(&after.encode()), Ok(after));
    }
}
