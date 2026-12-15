//! The milestone 4 boot path over simulated RTC memory: the board's boot,
//! panic and sleep steps (`host_sim::deep_sleep`) around the real wake
//! cycle.

use host_sim::deep_sleep::{
    Action, BUTTON_AFTER_S, Backend, CRASH_UPTIME_S, Collar, HANG_S, SimChip, WakeSource,
    crash_code, run,
};
use tracker_core::cycle::FlushStatus;
use tracker_core::rtc_state::{BOOT_LOOP_PANIC_THRESHOLD, BOOT_LOOP_SLEEP_S, BOOT_LOOP_WINDOW_S};
use tracker_core::{ResetCause, RtcState, SleepMeta, panic_code};

#[test]
fn timeline_keeps_every_invariant() {
    let timeline = run().unwrap();
    assert_eq!(timeline.violations(), Vec::<String>::new());
    // The summary renders every boot.
    let rendered = timeline.to_string();
    assert_eq!(rendered.lines().count(), timeline.steps.len() + 1);
}

#[test]
fn an_early_wake_does_not_cut_the_upload_backoff_short() {
    let timeline = run().unwrap();
    let failed = timeline.step("backend down: upload backoff").unwrap();
    let Action::Wake {
        run: failed_run, ..
    } = &failed.action
    else {
        panic!("not a wake");
    };
    assert_eq!(
        failed_run.summary.flush.status,
        FlushStatus::TransientFailure
    );
    let planned = failed_run.summary.next_sleep_s;
    let projected = failed_run.state;
    // The controller assumed the whole sleep; by that projection the backoff
    // would be over at the next wake.
    assert!(projected.backoff.is_due(projected.monotonic_secs));

    let early = timeline.step("button wake inside the backoff").unwrap();
    assert_eq!(early.boot.cause, ResetCause::DeepSleepWake);
    assert_eq!(
        early.boot.effects.reconciled_sleep,
        Some((planned, BUTTON_AFTER_S))
    );
    // Reconciled: the clock shows real time, so the backoff still holds.
    assert!(early.boot.clock_matches_rtc());
    assert_eq!(
        early.boot.state.monotonic_secs,
        projected.monotonic_secs - (planned - BUTTON_AFTER_S)
    );
    assert!(
        !early
            .boot
            .state
            .backoff
            .is_due(early.boot.state.monotonic_secs)
    );
    let Action::Wake { run: early_run, .. } = &early.action else {
        panic!("not a wake");
    };
    assert_eq!(early_run.requests, 0, "no upload inside the backoff");
    assert!(matches!(
        early_run.summary.flush.status,
        FlushStatus::BackoffActive { remaining_s } if remaining_s > 0
    ));

    // The next timer wake is past the backoff and uploads again.
    let later = timeline.step("timer wake, backoff over").unwrap();
    let Action::Wake { run: later_run, .. } = &later.action else {
        panic!("not a wake");
    };
    assert_eq!(later_run.summary.flush.status, FlushStatus::Drained);
    assert!(later_run.requests > 0);
}

#[test]
fn three_quick_crashes_trip_the_breaker_and_the_cooldown_recovers() {
    let timeline = run().unwrap();
    let code = crash_code();
    assert!(code >= panic_code::FIRST_LOCATION_CODE);

    for (label, expected) in [("crash 1", 1), ("crash 2", 2), ("crash 3", 3)] {
        let crash = timeline.step(label).unwrap();
        assert!(!crash.boot.boot_looping, "{label}");
        let Action::Panic {
            uptime_s,
            in_window,
        } = crash.action
        else {
            panic!("{label}: not a panic");
        };
        assert_eq!((uptime_s, in_window), (CRASH_UPTIME_S, expected), "{label}");
    }
    const { assert!(BOOT_LOOP_PANIC_THRESHOLD == 3) };

    // The boot after the third crash parks the collar: timer only, 900 s.
    let parked = timeline.step("boot loop: breaker open").unwrap();
    assert_eq!(parked.boot.cause, ResetCause::Software);
    assert!(parked.boot.boot_looping);
    assert_eq!(parked.boot.state.last_panic_code, code);
    assert!(
        parked.boot.clock_matches_rtc(),
        "the handler advanced the clock"
    );
    let Action::BootLoopSleep { slept_s } = parked.action else {
        panic!("no cooldown");
    };
    assert_eq!(slept_s, BOOT_LOOP_SLEEP_S);

    // The cooldown wake is reconciled, the window has expired in real time,
    // and the wake cycle runs normally.
    let recovered = timeline.step("cooldown over: recovered").unwrap();
    assert_eq!(recovered.boot.cause, ResetCause::DeepSleepWake);
    assert_eq!(
        recovered.boot.effects.reconciled_sleep,
        Some((BOOT_LOOP_SLEEP_S, BOOT_LOOP_SLEEP_S))
    );
    assert!(!recovered.boot.boot_looping);
    assert_eq!(
        recovered.boot.state.boot_count,
        parked.boot.state.boot_count + 1,
        "the cooldown counts as a wake"
    );
    let Action::Wake { run, .. } = &recovered.action else {
        panic!("not a wake");
    };
    assert!(!run.summary.boot_loop);
    assert_eq!(run.summary.flush.status, FlushStatus::Drained);
}

#[test]
fn crashes_spread_beyond_the_window_never_trip_the_breaker() {
    let mut collar = Collar::new();
    for _ in 0..6 {
        let boot = collar.chip.boot();
        assert!(!boot.boot_looping);
        let run = collar.wake(&boot, Backend::Up).unwrap();
        collar
            .chip
            .deep_sleep(&run.state, run.summary.next_sleep_s, WakeSource::Timer);
        let boot = collar.chip.boot();
        assert!(!boot.boot_looping);
        // One crash per wake period (>= 300 s apart): never three in 120 s.
        assert_eq!(collar.chip.panic(CRASH_UPTIME_S, crash_code()), 1);
    }
    let boot = collar.chip.boot();
    assert!(!boot.boot_looping);
    const { assert!(BOOT_LOOP_WINDOW_S < 300) };
}

#[test]
fn a_watchdog_after_a_recorded_panic_is_counted_once() {
    let mut chip = SimChip::power_on();
    let boot = chip.boot();
    assert_eq!(boot.cause, ResetCause::PowerOn);
    assert_eq!(chip.panic(CRASH_UPTIME_S, crash_code()), 1);
    // The handler hangs while printing; the watchdog resets the chip.
    chip.hang_until_watchdog(2);
    let boot = chip.boot();
    assert_eq!(boot.cause, ResetCause::Watchdog);
    assert_eq!(boot.effects.hw_fault_recorded, None, "already announced");
    assert_eq!(boot.state.panic_count_window, 1);
    assert_eq!(boot.state.last_panic_code, crash_code());

    // The flag was consumed: a later unannounced watchdog counts.
    chip.hang_until_watchdog(HANG_S);
    let boot = chip.boot();
    assert_eq!(boot.effects.hw_fault_recorded, Some(panic_code::WDT_RESET));
    assert_eq!(boot.state.panic_count_window, 2);
    assert_eq!(boot.state.last_panic_code, panic_code::WDT_RESET);
}

#[test]
fn an_unannounced_watchdog_reset_is_counted_as_a_fault() {
    let timeline = run().unwrap();
    let counted = timeline.step("unannounced watchdog reset counted").unwrap();
    assert_eq!(counted.boot.cause, ResetCause::Watchdog);
    assert_eq!(
        counted.boot.effects.hw_fault_recorded,
        Some(panic_code::WDT_RESET)
    );
    assert_eq!(counted.boot.state.last_panic_code, panic_code::WDT_RESET);
    // Nothing recorded the hang, so the clock lags the RTC timer by it.
    assert_eq!(
        counted.boot.state.monotonic_secs + HANG_S,
        counted.boot.rtc_timer_s
    );
    assert!(!counted.boot.boot_looping);
}

#[test]
fn a_power_loss_starts_from_defaults() {
    let timeline = run().unwrap();
    let fresh = timeline.step("power-on after the power loss").unwrap();
    assert_eq!(fresh.boot.cause, ResetCause::PowerOn);
    assert!(!fresh.boot.restored);
    assert_eq!(fresh.boot.meta, None);
    assert_eq!(fresh.boot.effects.reconciled_sleep, None);
    assert_eq!(fresh.boot.state, RtcState::DEFAULT);
    assert_eq!(fresh.boot.rtc_timer_s, 0);
}

#[test]
fn a_torn_state_image_is_not_reconciled() {
    let mut collar = Collar::new();
    let boot = collar.chip.boot();
    let run = collar.wake(&boot, Backend::Up).unwrap();
    collar.chip.deep_sleep(
        &run.state,
        run.summary.next_sleep_s,
        WakeSource::Pin { after_s: 10 },
    );
    assert_eq!(collar.chip.stored_state(), (run.state, None));

    collar.chip.corrupt_state_image(17);
    let boot = collar.chip.boot();
    assert_eq!(boot.cause, ResetCause::DeepSleepWake);
    assert!(!boot.restored);
    assert!(boot.meta.is_some_and(|meta| meta.deep_sleep_entered));
    assert_eq!(boot.effects.reconciled_sleep, None, "nothing to reconcile");
    assert_eq!(boot.state, RtcState::DEFAULT);
}

#[test]
fn every_sleep_is_armed_for_at_least_one_second() {
    let mut chip = SimChip::power_on();
    let boot = chip.boot();
    assert_eq!(chip.deep_sleep(&boot.state, 0, WakeSource::Timer), 1);
    let boot = chip.boot();
    // Planned 0, slept 1: a late wake, added to the clock.
    assert_eq!(boot.effects.reconciled_sleep, Some((0, 1)));
    assert_eq!(boot.state.monotonic_secs, 1);
    assert!(boot.clock_matches_rtc());
}

#[test]
fn boot_clears_the_sleep_record_flags() {
    let mut chip = SimChip::power_on();
    let boot = chip.boot();
    chip.deep_sleep(&boot.state, 60, WakeSource::Timer);
    let boot = chip.boot();
    assert_eq!(boot.meta, Some(SleepMeta::before_sleep(60, 0)));
    // A software reset now must not be taken for a deep-sleep wake, and a
    // second boot of the same image finds the flags cleared.
    let again = chip.boot();
    assert_eq!(again.cause, ResetCause::DeepSleepWake);
    assert_eq!(again.meta, Some(SleepMeta::before_sleep(60, 0).cleared()));
    assert_eq!(again.effects.reconciled_sleep, None);
    assert_eq!(again.state, boot.state);
}
