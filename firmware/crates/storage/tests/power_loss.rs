//! Power-loss fault injection against the real storage stack.
//!
//! A deterministic sequence of queue pushes (including ones that evict),
//! pops, and configuration saves runs on simulated ESP32-S3 NOR flash. The
//! harness ([`common::run_suite`]) cuts the power at every single write or
//! erase of every operation, under each [`Tear`] mode (nothing applied, half
//! applied, fully applied), "reboots" (reopens both stores on the torn image)
//! and checks that:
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

mod common;

use common::{Report, Rig, config, run_suite, whole, with_config_store};
use embassy_futures::block_on;
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash, Tear};
use storage::{StorageError, TelemetryQueue};
use tracker_core::{BatteryPercent, Coordinates, DeviceConfig, TelemetryFix, UnixTime};

/// Two 4 KiB pages: the smallest legal region, so eviction and page
/// recycling happen within a short sequence.
const SIZE: usize = 2 * SECTOR_SIZE;

#[derive(Debug)]
enum Op {
    Push(TelemetryFix),
    Pop,
    Save(DeviceConfig),
}

fn fix(n: u32) -> TelemetryFix {
    let micro = i32::try_from(n).unwrap() * 37;
    TelemetryFix::new(
        Coordinates::from_microdegrees(-34_000_000 - micro, -58_000_000 + micro).unwrap(),
        UnixTime::from_secs(1_767_225_600 + n * 300),
    )
    .with_altitude_m(25.0 + n as f32)
    .and_then(|fix| fix.with_accuracy_m(3.0))
    .and_then(|fix| fix.with_speed_mps(0.5))
    .unwrap()
    .with_battery(BatteryPercent::saturating(u8::try_from(n % 101).unwrap()))
    .with_signal_rssi_dbm(-80)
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

#[derive(Clone)]
struct Stores<const R: usize> {
    queue: SimNorFlash<SIZE, R>,
    config: SimNorFlash<SIZE, R>,
}

/// Committed contents of both stores.
#[derive(Debug, Default, PartialEq)]
struct Contents {
    queue: Vec<TelemetryFix>,
    config: Option<DeviceConfig>,
}

impl<const R: usize> Stores<R> {
    /// Runs `access` on a freshly opened queue, which must not need a
    /// data-losing format.
    fn with_queue<T>(
        &mut self,
        access: impl AsyncFnOnce(&mut TelemetryQueue<SimNorFlash<SIZE, R>>) -> T,
    ) -> T {
        let mut queue = TelemetryQueue::new(self.queue.clone(), whole(SIZE)).unwrap();
        let result = block_on(access(&mut queue));
        assert_eq!(
            queue.stats().formats,
            0,
            "the queue must never need a format"
        );
        self.queue = queue.into_flash();
        result
    }
}

impl<const R: usize> Rig<SIZE, R> for Stores<R> {
    type Op = Op;
    type Contents = Contents;

    fn flash(&mut self, op: &Op) -> &mut SimNorFlash<SIZE, R> {
        match op {
            Op::Push(_) | Op::Pop => &mut self.queue,
            Op::Save(_) => &mut self.config,
        }
    }

    fn read(&mut self) -> Contents {
        let mut queue = vec![fix(0); 512];
        let count = self.with_queue(async |store| store.peek_batch(&mut queue).await.unwrap());
        queue.truncate(count);
        let config = with_config_store(&mut self.config, async |store| store.load().await);
        Contents {
            queue,
            config: config.unwrap(),
        }
    }

    fn apply(&mut self, op: &Op) -> Result<u32, StorageError> {
        match op {
            Op::Push(fix) => self
                .with_queue(async |queue| queue.push(fix).await)
                .map(|outcome| outcome.evicted()),
            Op::Pop => self.with_queue(async |queue| queue.pop().await).map(|_| 0),
            Op::Save(config) => {
                with_config_store(&mut self.config, async |store| store.save(config).await)
                    .map(|()| 0)
            }
        }
    }

    fn check_post(op: &Op, pre: &Contents, post: &Contents, evicted: u32) {
        let mut queue = pre.queue.clone();
        let mut config = pre.config;
        match op {
            Op::Push(fix) => {
                queue.drain(..usize::try_from(evicted).unwrap());
                queue.push(*fix);
            }
            Op::Pop => drop(queue.drain(..queue.len().min(1))),
            Op::Save(saved) => config = Some(*saved),
        }
        assert_eq!(post.queue, queue, "{op:?}");
        assert_eq!(post.config, config, "{op:?}");
    }

    /// An evicting push pops the oldest fixes one by one before writing the
    /// new one; a cut in between leaves the queue missing a prefix of them.
    fn may_leave(
        op: &Op,
        pre: &Contents,
        _post: &Contents,
        recovered: &Contents,
        evicted: u32,
    ) -> bool {
        let evicted = usize::try_from(evicted).unwrap();
        matches!(op, Op::Push(_))
            && recovered.config == pre.config
            && (1..=evicted.min(pre.queue.len()))
                .any(|dropped| recovered.queue[..] == pre.queue[dropped..])
    }
}

fn check<const R: usize>() {
    let blank = Stores::<R> {
        queue: SimNorFlash::new(),
        config: SimNorFlash::new(),
    };
    let sentinels = [Op::Push(fix(999_999)), Op::Save(config(1_000_000))];
    let report = run_suite(blank, &sequence(), &sentinels);
    check_report(&report, &format!("read {R} B"));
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
}

#[test]
fn every_cut_point_recovers_with_bytewise_reads() {
    check::<1>();
}

#[test]
fn every_cut_point_recovers_with_word_reads() {
    check::<4>();
}
