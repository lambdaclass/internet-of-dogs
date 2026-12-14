//! Power-loss fault injection against the real storage stack.
//!
//! A deterministic sequence of queue pushes (including ones that evict),
//! pops, and configuration saves runs on simulated ESP32-S3 NOR flash. For
//! every operation in the sequence, and for every single write or erase that
//! operation performs, the test replays the operation from a snapshot of the
//! flash with the power cut at exactly that step, under each [`Tear`] mode
//! (nothing applied, half applied, fully applied). It then "reboots" (reopens
//! both stores on the torn image) and checks that:
//!
//! - reopening and reading never panic or fail;
//! - the queue holds either its committed pre-operation contents or its
//!   post-operation contents (an evicting push may additionally stop after
//!   any prefix of its evictions: FIFO order is never violated);
//! - the configuration is either the previous or the new one;
//! - no data-losing format was needed;
//! - both stores still accept and return new data afterwards.
//!
//! The same suite runs with 1-byte and 4-byte flash reads (see
//! [`SimNorFlash`]).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use std::collections::VecDeque;
use std::ops::Range;

use embassy_futures::block_on;
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash, Tear};
use storage::{ConfigStore, TelemetryQueue};
use tracker_core::{
    BatteryPercent, Coordinates, DeviceConfig, MicroDegrees, TelemetryFix, TrackingMode, UnixTime,
};

/// Two 4 KiB pages: the smallest legal region, so eviction and page
/// recycling happen within a short sequence.
const QUEUE_SIZE: usize = 2 * SECTOR_SIZE;
const CONFIG_SIZE: usize = 2 * SECTOR_SIZE;

#[derive(Clone, Debug)]
enum Op {
    Push(TelemetryFix),
    Pop,
    Save(DeviceConfig),
}

fn fix(n: u32) -> TelemetryFix {
    let micro = i32::try_from(n).unwrap() * 37;
    TelemetryFix::new(
        Coordinates::new(
            MicroDegrees::new(-34_000_000 - micro),
            MicroDegrees::new(-58_000_000 + micro),
        )
        .unwrap(),
        UnixTime::from_secs(1_767_225_600 + n * 300),
    )
    .with_altitude_m(25.0 + n as f32)
    .and_then(|fix| fix.with_accuracy_m(3.0))
    .and_then(|fix| fix.with_speed_mps(0.5))
    .unwrap()
    .with_battery(BatteryPercent::saturating(u8::try_from(n % 101).unwrap()))
    .with_signal_rssi_dbm(-80)
}

fn config(version: u32) -> DeviceConfig {
    DeviceConfig {
        config_version: version,
        tracking_mode: [TrackingMode::Normal, TrackingMode::Live, TrackingMode::Eco]
            [usize::try_from(version % 3).unwrap()],
        normal_interval_s: 300 + version % 100,
        device_id: [0xC0; 16],
        ..DeviceConfig::DEFAULT
    }
}

/// Pushes past capacity (forcing evictions), drains part of the queue
/// (forcing page recycling), interleaving configuration saves throughout
/// (forcing map garbage collection).
fn sequence() -> Vec<Op> {
    let mut ops = Vec::new();
    let mut next_fix = 0;
    let mut next_config = 1;
    let mut push = |ops: &mut Vec<Op>, count: u32| {
        for _ in 0..count {
            next_fix += 1;
            ops.push(Op::Push(fix(next_fix)));
        }
    };
    let mut save = |ops: &mut Vec<Op>| {
        ops.push(Op::Save(config(next_config)));
        next_config += 1;
    };
    for round in 0..6 {
        push(&mut ops, 45);
        save(&mut ops);
        for _ in 0..(10 + round * 3) {
            ops.push(Op::Pop);
        }
        save(&mut ops);
    }
    push(&mut ops, 300); // wraps the full queue several more times
    for _ in 0..3 {
        save(&mut ops);
    }
    ops
}

struct Rig<const R: usize> {
    queue_flash: SimNorFlash<QUEUE_SIZE, R>,
    config_flash: SimNorFlash<CONFIG_SIZE, R>,
}

impl<const R: usize> Clone for Rig<R> {
    fn clone(&self) -> Self {
        Self {
            queue_flash: self.queue_flash.clone(),
            config_flash: self.config_flash.clone(),
        }
    }
}

fn range(size: usize) -> Range<u32> {
    0..u32::try_from(size).unwrap()
}

/// Committed contents of both stores, read through fresh handles.
#[derive(Clone, Debug, PartialEq)]
struct Contents {
    queue: Vec<TelemetryFix>,
    config: Option<DeviceConfig>,
}

/// Opens both stores on the rig's flash, reads everything, and hands the
/// flash back (reads may legitimately recycle fully-popped pages).
fn read_contents<const R: usize>(rig: &mut Rig<R>) -> Contents {
    let mut queue = TelemetryQueue::new(rig.queue_flash.clone(), range(QUEUE_SIZE)).unwrap();
    let mut store = ConfigStore::new(rig.config_flash.clone(), range(CONFIG_SIZE)).unwrap();
    let mut out = vec![fix(0); 512];
    let (count, config) = block_on(async {
        let count = queue.peek_batch(&mut out).await.unwrap();
        (count, store.load().await.unwrap())
    });
    assert_eq!(queue.stats().formats, 0, "reading must never need a format");
    out.truncate(count);
    rig.queue_flash = queue.into_flash();
    rig.config_flash = store.into_flash();
    Contents { queue: out, config }
}

/// Applies `op` on fresh handles (as after a boot). Returns the number of
/// fixes the push evicted.
fn apply<const R: usize>(rig: &mut Rig<R>, op: &Op) -> Result<u32, storage::StorageError> {
    match op {
        Op::Push(fix) => {
            let mut queue = TelemetryQueue::new(rig.queue_flash.clone(), range(QUEUE_SIZE))?;
            let result = block_on(queue.push(fix)).map(|outcome| outcome.evicted());
            assert_eq!(queue.stats().formats, 0, "push must never need a format");
            rig.queue_flash = queue.into_flash();
            result
        }
        Op::Pop => {
            let mut queue = TelemetryQueue::new(rig.queue_flash.clone(), range(QUEUE_SIZE))?;
            let result = block_on(queue.pop()).map(|_| 0);
            assert_eq!(queue.stats().formats, 0, "pop must never need a format");
            rig.queue_flash = queue.into_flash();
            result
        }
        Op::Save(config) => {
            let mut store = ConfigStore::new(rig.config_flash.clone(), range(CONFIG_SIZE))?;
            let result = block_on(store.save(config)).map(|()| 0);
            assert_eq!(store.formats(), 0, "save must never need a format");
            rig.config_flash = store.into_flash();
            result
        }
    }
}

fn mutating_ops<const R: usize>(rig: &Rig<R>, op: &Op) -> u32 {
    match op {
        Op::Push(_) | Op::Pop => rig.queue_flash.mutating_ops(),
        Op::Save(_) => rig.config_flash.mutating_ops(),
    }
}

/// `true` if `recovered` is a state the operation could legitimately leave.
fn acceptable(
    pre: &Contents,
    post: &Contents,
    recovered: &Contents,
    op: &Op,
    evicted: u32,
) -> bool {
    if recovered == pre || recovered == post {
        return true;
    }
    // An evicting push pops the oldest fixes one by one before writing the
    // new one; a cut in between leaves the queue missing a prefix of them.
    if let Op::Push(_) = op {
        let evicted = usize::try_from(evicted).unwrap();
        return recovered.config == pre.config
            && (1..=evicted.min(pre.queue.len()))
                .any(|dropped| recovered.queue[..] == pre.queue[dropped..]);
    }
    false
}

#[derive(Debug, Default)]
struct Report {
    operations: usize,
    cut_points: usize,
    replays: usize,
    evicting_pushes: usize,
    max_ops_per_operation: u32,
}

fn run_suite<const R: usize>() -> Report {
    let ops = sequence();
    let mut rig = Rig::<R> {
        queue_flash: SimNorFlash::new(),
        config_flash: SimNorFlash::new(),
    };
    let mut model_queue: VecDeque<TelemetryFix> = VecDeque::new();
    let mut model_config: Option<DeviceConfig> = None;
    let mut report = Report::default();

    for (index, op) in ops.iter().enumerate() {
        let pre = read_contents(&mut rig);
        assert_eq!(
            pre.queue,
            Vec::from(model_queue.clone()),
            "op {index}: model drift"
        );
        assert_eq!(pre.config, model_config, "op {index}: model drift");

        // Reference run on a copy: post-state and number of flash operations.
        let snapshot = rig.clone();
        let mut reference = snapshot.clone();
        let before = mutating_ops(&reference, op);
        let evicted = apply(&mut reference, op).unwrap();
        let steps = mutating_ops(&reference, op) - before;
        let post = read_contents(&mut reference);

        match op {
            Op::Push(fix) => {
                for _ in 0..evicted {
                    model_queue.pop_front();
                }
                model_queue.push_back(*fix);
                if evicted > 0 {
                    report.evicting_pushes += 1;
                }
            }
            Op::Pop => {
                model_queue.pop_front();
            }
            Op::Save(config) => model_config = Some(*config),
        }
        assert_eq!(
            post.queue,
            Vec::from(model_queue.clone()),
            "op {index}: {op:?}"
        );
        assert_eq!(post.config, model_config, "op {index}: {op:?}");

        // Cut the power at every flash operation of this step.
        for step in 1..=steps {
            for tear in Tear::ALL {
                let mut torn = snapshot.clone();
                match op {
                    Op::Push(_) | Op::Pop => torn.queue_flash.fail_after_ops(step, tear),
                    Op::Save(_) => torn.config_flash.fail_after_ops(step, tear),
                }
                let outcome = apply(&mut torn, op);
                assert!(
                    outcome.is_err(),
                    "op {index} step {step} {tear:?}: the cut must surface"
                );

                // Reboot.
                torn.queue_flash.restore_power();
                torn.config_flash.restore_power();
                let recovered = read_contents(&mut torn);
                assert!(
                    acceptable(&pre, &post, &recovered, op, evicted),
                    "op {index} ({op:?}) step {step}/{steps} {tear:?}: recovered {} fixes {:?}, \
                     pre {} fixes, post {} fixes",
                    recovered.queue.len(),
                    recovered.config.map(|config| config.config_version),
                    pre.queue.len(),
                    post.queue.len(),
                );

                // Both stores keep working after the crash.
                let sentinel = fix(999_999);
                let sentinel_config = config(1_000_000);
                apply(&mut torn, &Op::Push(sentinel)).unwrap();
                apply(&mut torn, &Op::Save(sentinel_config)).unwrap();
                let after = read_contents(&mut torn);
                assert_eq!(after.queue.last(), Some(&sentinel));
                assert_eq!(after.config, Some(sentinel_config));
                report.replays += 1;
            }
            report.cut_points += 1;
        }
        report.max_ops_per_operation = report.max_ops_per_operation.max(steps);
        report.operations += 1;

        rig = reference;
    }

    assert_eq!(
        rig.queue_flash.stats().zero_to_one_bits + rig.config_flash.stats().zero_to_one_bits,
        0,
        "the uninterrupted run never relies on raising bits without an erase"
    );
    report
}

fn check_report(report: &Report, label: &str) {
    eprintln!(
        "[power-loss/{label}] {} operations, {} cut points x {} tears = {} crash replays, \
         {} evicting pushes, up to {} flash ops per operation",
        report.operations,
        report.cut_points,
        Tear::ALL.len(),
        report.replays,
        report.evicting_pushes,
        report.max_ops_per_operation
    );
    assert!(
        report.evicting_pushes >= 4,
        "the sequence must wrap the queue repeatedly"
    );
    assert!(report.cut_points >= 1_000, "coverage regressed: {report:?}");
    assert_eq!(report.replays, report.cut_points * Tear::ALL.len());
}

#[test]
fn every_cut_point_recovers_with_bytewise_reads() {
    let report = run_suite::<1>();
    check_report(&report, "read 1 B");
}

#[test]
fn every_cut_point_recovers_with_word_reads() {
    let report = run_suite::<4>();
    check_report(&report, "read 4 B");
}
