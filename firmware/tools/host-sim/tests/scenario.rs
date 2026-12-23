//! The milestone 1 multi-wake fault scenario, asserted wake by wake.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use host_sim::scenario::{self, PANIC_CODE, PLAN, Scenario, WakeRecord};
use tracker_core::cycle::{FlushStatus, GnssOutcome, QueueWrite, SkipReason};
use tracker_core::policy::CRITICAL_SLEEP_S;
use tracker_core::ports::QueuePushOutcome;
use tracker_core::rtc_state::{BOOT_LOOP_SLEEP_S, panic_code};
use tracker_core::{
    BackoffState, BatteryPercent, BatteryTier, ResetCause, RtcStateError, TrackingMode,
};

fn run() -> Scenario {
    let outcome = scenario::run().unwrap();
    assert_eq!(outcome.wakes.len(), PLAN.len());
    outcome
}

/// Wake `n` (1-based, as printed).
fn wake(outcome: &Scenario, n: usize) -> &WakeRecord {
    let record = &outcome.wakes[n - 1];
    assert_eq!(record.wake, n);
    record
}

fn stored(record: &WakeRecord) -> bool {
    record.summary.queue_write == QueueWrite::Stored(QueuePushOutcome::Stored)
}

#[test]
fn healthy_wakes_upload_immediately() {
    let outcome = run();
    for n in [1, 2] {
        let record = wake(&outcome, n);
        assert!(stored(record));
        assert_eq!(record.statuses, [201]);
        assert_eq!(record.summary.flush.status, FlushStatus::Drained);
        assert_eq!(record.queued_after, 0);
        assert_eq!(record.summary.next_sleep_s, 300);
    }
    // First boot: RTC memory holds power-on noise and is rejected.
    assert_eq!(wake(&outcome, 1).rtc_reset, Some(RtcStateError::BadMagic));
    assert_eq!(wake(&outcome, 2).rtc_reset, None);
    assert_eq!(
        wake(&outcome, 1).summary.gnss,
        GnssOutcome::Fixed { timeout_s: 90 }
    );
    assert_eq!(
        wake(&outcome, 2).summary.gnss,
        GnssOutcome::Fixed { timeout_s: 75 }
    );
}

#[test]
fn outages_buffer_fixes_and_back_off() {
    let outcome = run();
    let third = wake(&outcome, 3);
    assert_eq!(third.statuses, [503]);
    assert_eq!(third.summary.flush.status, FlushStatus::TransientFailure);
    assert_eq!(third.queued_after, 1);
    assert_eq!(third.rtc_after.backoff.consecutive_failures(), 1);
    assert!((102..=138).contains(&third.backoff_remaining_s()));

    let fourth = wake(&outcome, 4);
    assert_eq!(
        fourth.statuses,
        [504],
        "one request: the batch holds both fixes"
    );
    assert_eq!(fourth.summary.flush.status, FlushStatus::TransientFailure);
    assert_eq!(fourth.queued_after, 2);
    assert_eq!(fourth.rtc_after.backoff.consecutive_failures(), 2);
    assert!((204..=276).contains(&fourth.backoff_remaining_s()));
    // Backoff gates uploads only; the fix cadence is unchanged.
    assert_eq!(fourth.summary.next_sleep_s, 300);
}

#[test]
fn power_cut_mid_write_loses_only_the_fix_being_written() {
    let outcome = run();
    let fourth = wake(&outcome, 4);
    let cut = wake(&outcome, 5);
    assert!(!cut.committed);
    assert_eq!(cut.summary.queue_write, QueueWrite::Failed);
    assert_eq!(cut.summary.flush.status, FlushStatus::QueueError);
    assert!(cut.statuses.is_empty(), "no upload from a dying device");
    assert_eq!(
        cut.queued_after, 2,
        "both buffered fixes survive the torn write"
    );
    // RTC memory still holds the state saved before the previous sleep.
    assert_eq!(cut.rtc_after, fourth.rtc_after);

    // The chip reports the brown-out, and the board counts it as a fault.
    let restored = wake(&outcome, 6);
    assert_eq!(restored.rtc_reset, None);
    assert_eq!(restored.boot.cause, ResetCause::Brownout);
    assert_eq!(
        restored.boot.effects.hw_fault_recorded,
        Some(panic_code::BROWNOUT_RESET)
    );
    assert_eq!(restored.rtc_after.panic_count_window, 1);
    assert_eq!(restored.summary.boot_count, fourth.summary.boot_count + 1);
    assert_eq!(
        restored.summary.started_at_s, cut.summary.started_at_s,
        "the lost wake never advanced the monotonic clock"
    );
    assert_eq!(
        restored.statuses,
        [409, 201],
        "the batch stored before the lost 504 comes back as a duplicate"
    );
    assert_eq!(restored.summary.flush.duplicates, 2);
    assert_eq!(restored.summary.flush.accepted, 1);
    assert_eq!(restored.summary.flush.status, FlushStatus::Drained);
    assert_eq!(restored.queued_after, 0);
    assert_eq!(restored.rtc_after.backoff, BackoffState::IDLE);
}

#[test]
fn rejected_fix_is_dropped_without_blocking_the_queue() {
    let outcome = run();
    let seventh = wake(&outcome, 7);
    assert!(stored(seventh));
    assert_eq!(seventh.statuses, [400]);
    assert_eq!(seventh.summary.flush.dropped_malformed, 1);
    assert_eq!(seventh.summary.flush.status, FlushStatus::Drained);
    assert_eq!(seventh.queued_after, 0);
    assert_eq!(seventh.rtc_after.dropped_malformed, 1);
    assert_eq!(
        seventh.rtc_after.backoff,
        BackoffState::IDLE,
        "400 is not an outage"
    );
    // 18 %: Low tier; the pet has not moved for two fixes.
    assert_eq!(seventh.summary.tier, BatteryTier::Low);
    assert_eq!(seventh.summary.stationary_streak, 2);
    assert_eq!(seventh.summary.next_sleep_s, 600);
}

#[test]
fn entering_critical_battery_takes_one_last_gasp_fix() {
    let outcome = run();
    let eighth = wake(&outcome, 8);
    assert_eq!(eighth.summary.tier, BatteryTier::Critical);
    assert_eq!(eighth.summary.mode, TrackingMode::Eco);
    assert!(matches!(eighth.summary.gnss, GnssOutcome::Fixed { .. }));
    assert_eq!(eighth.gnss_calls, 1);
    assert_eq!(
        eighth
            .summary
            .fix
            .and_then(|fix| fix.battery())
            .map(BatteryPercent::get),
        Some(9),
        "the backend learns the critical level"
    );
    assert_eq!(eighth.statuses, [201], "one request at most");
    assert_eq!(eighth.summary.flush.status, FlushStatus::Drained);
    assert_eq!(eighth.summary.next_sleep_s, CRITICAL_SLEEP_S);
    assert_ne!(
        eighth.summary.gnss,
        GnssOutcome::Skipped(SkipReason::CriticalBattery)
    );
}

#[test]
fn boot_loop_breaker_touches_no_peripheral() {
    let outcome = run();
    let ninth = wake(&outcome, 9);
    assert!(ninth.summary.boot_loop);
    assert_eq!(ninth.summary.next_sleep_s, BOOT_LOOP_SLEEP_S);
    assert_eq!(ninth.peripheral_calls(), 0, "no GNSS, modem, PMU or flash");
    assert_eq!(
        ninth.summary.gnss,
        GnssOutcome::Skipped(SkipReason::BootLoop)
    );
    assert_eq!(
        ninth.summary.flush.status,
        FlushStatus::Skipped(SkipReason::BootLoop)
    );
    assert_eq!(ninth.rtc_after.panic_count_window, 3);
    assert_eq!(ninth.rtc_after.last_panic_code, PANIC_CODE);

    // After the breaker's sleep the window has expired; external power lifts
    // the critical tier at once.
    let tenth = wake(&outcome, 10);
    assert!(!tenth.summary.boot_loop);
    assert_eq!(tenth.summary.tier, BatteryTier::Normal);
    assert_eq!(tenth.statuses, [201]);
    assert_eq!(tenth.summary.flush.status, FlushStatus::Drained);
    assert_eq!(tenth.summary.stationary_streak, 4);
    assert_eq!(tenth.summary.next_sleep_s, 1800, "300 s x 2^3, capped");
}

#[test]
fn every_durably_queued_fix_reaches_the_backend_exactly() {
    let outcome = run();
    let deliverable = outcome.deliverable_fixes();
    assert_eq!(deliverable.len(), 7, "wakes 1-4, 6, 8 and 10");
    assert_eq!(outcome.backend_fixes, deliverable);

    // The fix being written at the power cut never reached flash or backend.
    let lost = wake(&outcome, 5)
        .summary
        .fix
        .unwrap()
        .recorded_at()
        .as_secs();
    assert!(!outcome.backend_fixes.contains(&lost));

    let rtc = outcome.final_rtc();
    assert_eq!(rtc.boot_count, 9, "the power-cut wake was rolled back");
    assert_eq!(rtc.dropped_queue_full, 0);
    assert_eq!(wake(&outcome, 10).queued_after, 0);
}

#[test]
fn every_wake_boots_through_the_board_bookkeeping() {
    for record in &run().wakes {
        let expected = match record.wake {
            1 => ResetCause::PowerOn,
            6 => ResetCause::Brownout,
            9 => ResetCause::Software,
            _ => ResetCause::DeepSleepWake,
        };
        assert_eq!(record.boot.cause, expected, "wake {}", record.wake);
        assert_eq!(
            record.boot.effects.reconciled_sleep.is_some(),
            expected == ResetCause::DeepSleepWake,
            "wake {}",
            record.wake
        );
        // The board's breaker and the controller's guard agree.
        assert_eq!(
            record.boot.boot_looping, record.summary.boot_loop,
            "wake {}",
            record.wake
        );
    }
}

#[test]
fn scenario_report_renders() {
    let text = run().to_string();
    for needle in [
        "[scenario] 10 wakes",
        "409 201",
        "power lost mid-write",
        "unannounced Brownout reset counted",
        "0 peripheral accesses",
        "missing at the backend: none",
    ] {
        assert!(
            text.contains(needle),
            "report is missing `{needle}`:\n{text}"
        );
    }
}
