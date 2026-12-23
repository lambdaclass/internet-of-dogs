//! The power-cut harness and fixtures shared by the `*power_loss` tests.

#![allow(
    dead_code,
    reason = "every test crate compiles this module and uses a part of it"
)]

use std::fmt::Debug;
use std::ops::Range;

use embassy_futures::block_on;
use storage::sim_flash::{SimNorFlash, Tear};
use storage::{ConfigStore, StorageError};
use tracker_core::{DeviceConfig, TrackingMode};

/// The whole of a flash of `size` bytes.
pub fn whole(size: usize) -> Range<u32> {
    0..u32::try_from(size).unwrap()
}

/// A valid configuration that differs from version to version.
pub fn config(version: u32) -> DeviceConfig {
    DeviceConfig {
        config_version: version,
        tracking_mode: TrackingMode::ALL[usize::try_from(version % 3).unwrap()],
        normal_interval_s: 300 + version % 100,
        device_id: [0xC0; 16],
        ..DeviceConfig::DEFAULT
    }
}

/// Runs `access` on a `ConfigStore` freshly opened on `flash` (as after a
/// boot), which must not need a data-losing format.
pub fn with_config_store<const SIZE: usize, const R: usize, T>(
    flash: &mut SimNorFlash<SIZE, R>,
    access: impl AsyncFnOnce(&mut ConfigStore<SimNorFlash<SIZE, R>>) -> T,
) -> T {
    let mut store = ConfigStore::new(flash.clone(), whole(SIZE)).unwrap();
    let result = block_on(access(&mut store));
    assert_eq!(store.formats(), 0, "the store must never need a format");
    *flash = store.into_flash();
    result
}

/// Every power cut of an operation that performs `steps` writes and erases:
/// each step (from 1), under each [`Tear`] mode.
fn cuts(steps: u32) -> impl Iterator<Item = (u32, Tear)> {
    (1..=steps).flat_map(|step| Tear::ALL.map(|tear| (step, tear)))
}

/// Runs `op` on a clone of `start` with the power cut at each of its writes
/// and erases, under each [`Tear`] mode. Every cut must surface as an error;
/// `check` then gets the torn flash, with the power back on, and a
/// description of the cut. Returns the number of replays.
pub fn replay_cuts<const SIZE: usize, const R: usize, E: Debug>(
    start: &SimNorFlash<SIZE, R>,
    op: impl Fn(&mut SimNorFlash<SIZE, R>) -> Result<(), E>,
    mut check: impl FnMut(SimNorFlash<SIZE, R>, &str),
) -> usize {
    let mut clean = start.clone();
    op(&mut clean).unwrap();
    let steps = clean.mutating_ops() - start.mutating_ops();
    assert!(steps > 0, "the operation wrote nothing");

    let mut replays = 0;
    for (step, tear) in cuts(steps) {
        let cut = format!("cut at op {step}/{steps}, {tear:?}, reads of {R} B");
        let mut torn = start.clone();
        torn.fail_after_ops(step, tear);
        assert!(op(&mut torn).is_err(), "{cut}: not reported");
        torn.restore_power();
        check(torn, &cut);
        replays += 1;
    }
    replays
}

/// Stores on simulated flash, opened afresh for every access.
pub trait Rig<const SIZE: usize, const R: usize>: Clone {
    /// One operation on the stores.
    type Op: Debug;
    /// Everything committed to them; the default is a blank flash.
    type Contents: Debug + Default + PartialEq;

    /// The flash `op` writes to.
    fn flash(&mut self, op: &Self::Op) -> &mut SimNorFlash<SIZE, R>;

    /// Reads everything, whatever a power cut left (it may be repaired on
    /// the way): this must never fail.
    fn read(&mut self) -> Self::Contents;

    /// Applies `op`; returns the queued fixes it evicted.
    fn apply(&mut self, op: &Self::Op) -> Result<u32, StorageError>;

    /// Checks the contents an uninterrupted `op` turned `pre` into.
    fn check_post(op: &Self::Op, pre: &Self::Contents, post: &Self::Contents, evicted: u32);

    /// `true` if a cut during `op` may leave `recovered`, which is neither
    /// `pre` nor `post`.
    fn may_leave(
        op: &Self::Op,
        pre: &Self::Contents,
        post: &Self::Contents,
        recovered: &Self::Contents,
        evicted: u32,
    ) -> bool;

    /// `true` if `op` may succeed in spite of a cut, once everything visible
    /// is committed.
    fn may_swallow_cut(_op: &Self::Op) -> bool {
        false
    }
}

/// Coverage of one [`run_suite`].
#[derive(Debug, Default)]
pub struct Report {
    pub operations: usize,
    pub cut_points: usize,
    pub replays: usize,
    pub evicting_pushes: usize,
    pub no_write_operations: usize,
    pub swallowed_cuts: usize,
    pub max_ops_per_operation: u32,
}

/// Runs `ops` in order on a blank `rig`. Every operation is also replayed
/// from a snapshot with the power cut at each of its writes and erases, under
/// each [`Tear`] mode; after the "reboot" the rig must hold the state before
/// or after the operation (or one [`Rig::may_leave`] allows), and still
/// accept `sentinels`.
pub fn run_suite<const SIZE: usize, const R: usize, S: Rig<SIZE, R>>(
    mut rig: S,
    ops: &[S::Op],
    sentinels: &[S::Op],
) -> Report {
    let mut report = Report::default();
    let mut committed = S::Contents::default();

    for (index, op) in ops.iter().enumerate() {
        let pre = rig.read();
        assert_eq!(
            pre, committed,
            "op {index}: the last operation did not last"
        );

        // Reference run on a copy: the post-state and the number of flash
        // operations.
        let snapshot = rig.clone();
        let before = rig.flash(op).mutating_ops();
        let evicted = rig.apply(op).unwrap();
        let steps = rig.flash(op).mutating_ops() - before;
        assert_eq!(
            rig.flash(op).stats().zero_to_one_bits,
            0,
            "the uninterrupted run never relies on raising bits without an erase"
        );
        let post = rig.read();
        S::check_post(op, &pre, &post, evicted);

        for (step, tear) in cuts(steps) {
            let cut = format!("op {index} ({op:?}) step {step}/{steps} {tear:?}");
            let mut torn = snapshot.clone();
            torn.flash(op).fail_after_ops(step, tear);
            let outcome = torn.apply(op);

            // Reboot.
            torn.flash(op).restore_power();
            let mut recovered = torn.read();
            if outcome.is_ok() {
                assert!(S::may_swallow_cut(op), "{cut}: the cut must surface");
                assert_eq!(recovered, post, "{cut}");
                report.swallowed_cuts += 1;
            }
            assert!(
                recovered == pre
                    || recovered == post
                    || S::may_leave(op, &pre, &post, &recovered, evicted),
                "{cut}:\n recovered {recovered:?}\n pre {pre:?}\n post {post:?}",
            );

            // The stores keep working after the crash.
            for sentinel in sentinels {
                let evicted = torn.apply(sentinel).unwrap();
                let after = torn.read();
                S::check_post(sentinel, &recovered, &after, evicted);
                recovered = after;
            }
            report.replays += 1;
        }

        report.operations += 1;
        report.cut_points += usize::try_from(steps).unwrap();
        report.evicting_pushes += usize::from(evicted > 0);
        report.no_write_operations += usize::from(steps == 0);
        report.max_ops_per_operation = report.max_ops_per_operation.max(steps);
        committed = post;
    }

    assert_eq!(report.replays, report.cut_points * Tear::ALL.len());
    report
}
