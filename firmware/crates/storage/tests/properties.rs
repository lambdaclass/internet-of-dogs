//! Property tests for the record codecs and the flash queue.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use std::collections::VecDeque;

use embassy_futures::block_on;
use proptest::prelude::*;
use storage::codec::{CONFIG_RECORD_LEN, FIX_RECORD_MAX_LEN};
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash};
use storage::{TelemetryQueue, decode_config, decode_fix, encode_config, encode_fix};
use tracker_core::config::bounds;
use tracker_core::ports::QueuePushOutcome;
use tracker_core::{
    BatteryPercent, Coordinates, DeviceConfig, MicroDegrees, TelemetryFix, TrackingMode, UnixTime,
};

fn finite_f32() -> impl Strategy<Value = f32> {
    any::<f32>().prop_filter("finite", |value| value.is_finite())
}

fn non_negative_f32() -> impl Strategy<Value = f32> {
    finite_f32().prop_map(f32::abs)
}

prop_compose! {
    fn arb_fix()(
        latitude in -90_000_000_i32..=90_000_000,
        longitude in -180_000_000_i32..=180_000_000,
        recorded_at in any::<u32>(),
        altitude in prop::option::of(finite_f32()),
        accuracy in prop::option::of(non_negative_f32()),
        speed in prop::option::of(non_negative_f32()),
        battery in prop::option::of(0_u8..=100),
        rssi in prop::option::of(any::<i16>()),
    ) -> TelemetryFix {
        let coordinates =
            Coordinates::new(MicroDegrees::new(latitude), MicroDegrees::new(longitude)).unwrap();
        let mut fix = TelemetryFix::new(coordinates, UnixTime::from_secs(recorded_at));
        if let Some(value) = altitude {
            fix = fix.with_altitude_m(value).unwrap();
        }
        if let Some(value) = accuracy {
            fix = fix.with_accuracy_m(value).unwrap();
        }
        if let Some(value) = speed {
            fix = fix.with_speed_mps(value).unwrap();
        }
        if let Some(value) = battery {
            fix = fix.with_battery(BatteryPercent::new(value).unwrap());
        }
        if let Some(value) = rssi {
            fix = fix.with_signal_rssi_dbm(value);
        }
        fix
    }
}

fn arb_mode() -> impl Strategy<Value = TrackingMode> {
    prop_oneof![
        Just(TrackingMode::Normal),
        Just(TrackingMode::Live),
        Just(TrackingMode::Eco),
    ]
}

/// Valid configurations: every field drawn within its (cross-field) bounds.
fn arb_valid_config() -> impl Strategy<Value = DeviceConfig> {
    (bounds::LIVE_INTERVAL_S, bounds::GNSS_TIMEOUT_WARM_S)
        .prop_flat_map(|(live, warm)| {
            (
                Just(live),
                (*bounds::NORMAL_INTERVAL_S.start()).max(live)..=*bounds::NORMAL_INTERVAL_S.end(),
                Just(warm),
                warm.max(*bounds::GNSS_TIMEOUT_COLD_S.start())..=*bounds::GNSS_TIMEOUT_COLD_S.end(),
            )
        })
        .prop_flat_map(|(live, normal, warm, cold)| {
            (
                (Just(live), Just(normal), Just(warm), Just(cold)),
                (*bounds::ECO_INTERVAL_S.start()).max(normal)..=*bounds::ECO_INTERVAL_S.end(),
                normal.max(*bounds::STATIONARY_MAX_INTERVAL_S.start())
                    ..=*bounds::STATIONARY_MAX_INTERVAL_S.end(),
                bounds::STATIONARY_RADIUS_M,
                bounds::MAX_BATCHES_PER_WAKE,
                (arb_mode(), any::<u32>(), any::<[u8; 16]>()),
            )
        })
        .prop_map(
            |(
                (live, normal, warm, cold),
                eco,
                stationary_max,
                radius,
                batches,
                (mode, version, id),
            )| {
                DeviceConfig {
                    tracking_mode: mode,
                    normal_interval_s: normal,
                    live_interval_s: live,
                    eco_interval_s: eco,
                    stationary_max_interval_s: stationary_max,
                    stationary_radius_m: radius,
                    gnss_timeout_warm_s: warm,
                    gnss_timeout_cold_s: cold,
                    max_batches_per_wake: batches,
                    config_version: version,
                    device_id: id,
                }
            },
        )
}

/// Any field values at all, mostly invalid.
fn arb_any_config() -> impl Strategy<Value = DeviceConfig> {
    (
        arb_mode(),
        (any::<u32>(), any::<u32>(), any::<u32>(), any::<u32>()),
        (any::<u16>(), any::<u16>(), any::<u16>()),
        any::<u8>(),
        any::<u32>(),
        any::<[u8; 16]>(),
    )
        .prop_map(
            |(
                mode,
                (normal, live, eco, stationary),
                (radius, warm, cold),
                batches,
                version,
                id,
            )| {
                DeviceConfig {
                    tracking_mode: mode,
                    normal_interval_s: normal,
                    live_interval_s: live,
                    eco_interval_s: eco,
                    stationary_max_interval_s: stationary,
                    stationary_radius_m: radius,
                    gnss_timeout_warm_s: warm,
                    gnss_timeout_cold_s: cold,
                    max_batches_per_wake: batches,
                    config_version: version,
                    device_id: id,
                }
            },
        )
}

/// A byte-level mutation of an encoded record.
#[derive(Clone, Debug)]
enum Mutation {
    Set { index: usize, value: u8 },
    FlipBit { index: usize, bit: u8 },
    Truncate(usize),
    Extend(Vec<u8>),
}

fn arb_mutations() -> impl Strategy<Value = Vec<Mutation>> {
    prop::collection::vec(
        prop_oneof![
            (any::<usize>(), any::<u8>()).prop_map(|(index, value)| Mutation::Set { index, value }),
            (any::<usize>(), 0_u8..8).prop_map(|(index, bit)| Mutation::FlipBit { index, bit }),
            any::<usize>().prop_map(Mutation::Truncate),
            prop::collection::vec(any::<u8>(), 1..8).prop_map(Mutation::Extend),
        ],
        1..6,
    )
}

fn mutate(mut bytes: Vec<u8>, mutations: &[Mutation]) -> Vec<u8> {
    for mutation in mutations {
        let len = bytes.len();
        match mutation {
            Mutation::Set { index, value } if len > 0 => bytes[index % len] = *value,
            Mutation::FlipBit { index, bit } if len > 0 => bytes[index % len] ^= 1 << bit,
            Mutation::Truncate(at) => bytes.truncate(at % (len + 1)),
            Mutation::Extend(extra) => bytes.extend_from_slice(extra),
            _ => {}
        }
    }
    bytes
}

fn encode_fix_vec(fix: &TelemetryFix) -> Vec<u8> {
    let mut buf = [0_u8; FIX_RECORD_MAX_LEN];
    let len = encode_fix(fix, &mut buf).unwrap();
    buf[..len].to_vec()
}

fn encode_config_vec(config: &DeviceConfig) -> Vec<u8> {
    let mut buf = [0_u8; CONFIG_RECORD_LEN];
    let len = encode_config(config, &mut buf).unwrap();
    buf[..len].to_vec()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn fix_round_trips_bit_exactly(fix in arb_fix()) {
        let bytes = encode_fix_vec(&fix);
        prop_assert!(bytes.len() <= FIX_RECORD_MAX_LEN);
        let decoded = decode_fix(&bytes).unwrap();
        prop_assert_eq!(decoded, fix);
        // f32 equality treats -0.0 == 0.0; the bytes must match exactly too.
        prop_assert_eq!(encode_fix_vec(&decoded), bytes);
    }

    #[test]
    fn corrupted_fix_records_never_panic_and_stay_canonical(
        fix in arb_fix(),
        mutations in arb_mutations(),
    ) {
        let corrupted = mutate(encode_fix_vec(&fix), &mutations);
        if let Ok(decoded) = decode_fix(&corrupted) {
            // Whatever survives validation is a well-formed fix whose
            // encoding is exactly the bytes it came from.
            prop_assert_eq!(encode_fix_vec(&decoded), corrupted);
        }
    }

    #[test]
    fn arbitrary_bytes_never_panic_the_decoders(bytes in prop::collection::vec(any::<u8>(), 0..96)) {
        let _ = decode_fix(&bytes);
        let _ = decode_config(&bytes);
    }

    #[test]
    fn config_round_trips(config in arb_valid_config()) {
        prop_assert_eq!(config.validate(), Ok(()));
        let bytes = encode_config_vec(&config);
        prop_assert_eq!(bytes.len(), CONFIG_RECORD_LEN);
        prop_assert_eq!(decode_config(&bytes), Ok(config));
    }

    #[test]
    fn corrupted_config_records_never_panic_and_stay_valid(
        config in arb_valid_config(),
        mutations in arb_mutations(),
    ) {
        let corrupted = mutate(encode_config_vec(&config), &mutations);
        if let Ok(decoded) = decode_config(&corrupted) {
            prop_assert_eq!(decoded.validate(), Ok(()));
            prop_assert_eq!(encode_config_vec(&decoded), corrupted);
        }
    }

    #[test]
    fn only_valid_configs_are_encoded(config in arb_any_config()) {
        let mut buf = [0_u8; CONFIG_RECORD_LEN];
        prop_assert_eq!(encode_config(&config, &mut buf).is_ok(), config.validate().is_ok());
    }
}

#[derive(Clone, Debug)]
enum QueueOp {
    Push,
    Pop,
    PeekBatch(usize),
    PopBatch(usize),
    Reopen,
}

fn arb_queue_ops() -> impl Strategy<Value = Vec<QueueOp>> {
    prop::collection::vec(
        prop_oneof![
            10 => Just(QueueOp::Push),
            2 => Just(QueueOp::Pop),
            1 => (0_usize..6).prop_map(QueueOp::PeekBatch),
            1 => (0_usize..6).prop_map(QueueOp::PopBatch),
            1 => Just(QueueOp::Reopen),
        ],
        50..700,
    )
}

/// Full-size records (44 bytes of flash each), so two pages wrap quickly.
fn numbered_fix(n: u32) -> TelemetryFix {
    TelemetryFix::new(Coordinates::ORIGIN, UnixTime::from_secs(n))
        .with_altitude_m(1.0)
        .and_then(|fix| fix.with_accuracy_m(5.0))
        .and_then(|fix| fix.with_speed_mps(0.0))
        .unwrap()
        .with_battery(BatteryPercent::FULL)
        .with_signal_rssi_dbm(-70)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// The flash queue behaves exactly like an in-memory FIFO whose oldest
    /// entries are dropped when (and only as many as) the queue reports.
    #[test]
    fn queue_matches_a_fifo_model(ops in arb_queue_ops()) {
        const SIZE: usize = 2 * SECTOR_SIZE;
        let range = 0..u32::try_from(SIZE).unwrap();
        let mut queue = TelemetryQueue::new(SimNorFlash::<SIZE>::new(), range.clone()).unwrap();
        let mut model: VecDeque<TelemetryFix> = VecDeque::new();
        let mut next = 0_u32;

        for op in ops {
            match op {
                QueueOp::Push => {
                    next += 1;
                    let fix = numbered_fix(next);
                    let outcome = block_on(queue.push(&fix)).unwrap();
                    let evicted = usize::try_from(outcome.evicted()).unwrap();
                    prop_assert!(evicted <= model.len());
                    prop_assert_eq!(
                        evicted == 0,
                        outcome == QueuePushOutcome::Stored
                    );
                    model.drain(..evicted);
                    model.push_back(fix);
                }
                QueueOp::Pop => {
                    prop_assert_eq!(block_on(queue.pop()).unwrap(), model.pop_front());
                }
                QueueOp::PeekBatch(size) => {
                    let mut out = vec![numbered_fix(0); size];
                    let count = block_on(queue.peek_batch(&mut out)).unwrap();
                    let expected: Vec<_> = model.iter().take(size).copied().collect();
                    prop_assert_eq!(&out[..count], &expected[..]);
                }
                QueueOp::PopBatch(size) => {
                    let popped = block_on(queue.pop_batch(size)).unwrap();
                    prop_assert_eq!(popped, size.min(model.len()));
                    model.drain(..popped);
                }
                QueueOp::Reopen => {
                    queue = TelemetryQueue::new(queue.into_flash(), range.clone()).unwrap();
                }
            }
        }
        prop_assert_eq!(block_on(queue.len()).unwrap(), model.len());
        prop_assert_eq!(queue.stats().formats, 0);
        prop_assert_eq!(queue.stats().skipped_invalid, 0);
    }
}
