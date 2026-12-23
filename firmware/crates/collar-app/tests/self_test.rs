//! Every self-test the collar can run at boot, as host tests, and the
//! runner that decides whether an OTA image is confirmed.

use std::cell::Cell;

use collar_app::Progress;
use collar_app::self_test::{Runner, pure, run, simulated};
use embassy_futures::block_on;
use tracker_core::sim::FixedBattery;
use tracker_core::{BatteryPercent, BatteryTier};

/// Counts the proofs of progress.
#[derive(Default)]
struct Feeds(Cell<u32>);

impl Progress for Feeds {
    fn feed(&self) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
fn storage_header() {
    pure::storage_header().unwrap();
}

#[test]
fn rtc_state() {
    pure::rtc_state().unwrap();
}

#[test]
fn record_codecs() {
    pure::record_codecs().unwrap();
}

#[test]
fn gnss_json() {
    assert!(pure::gnss_json().unwrap() > 100);
}

#[test]
fn config_downlink() {
    assert!(pure::config_downlink().unwrap() > 1_024);
}

#[test]
fn reconcile() {
    pure::reconcile().unwrap();
}

#[test]
fn panic_codes() {
    pure::panic_codes().unwrap();
}

#[test]
fn boot_loop_breaker() {
    pure::boot_loop_breaker().unwrap();
}

#[test]
fn modem_round_trip() {
    let run = block_on(simulated::modem_round_trip()).unwrap();
    assert_eq!(run.http_status, 201);
}

#[test]
fn pmu_bring_up() {
    assert!(block_on(simulated::pmu_bring_up()).unwrap() > 0);
}

#[test]
fn pmu_irq() {
    assert!(block_on(simulated::pmu_irq()).unwrap() > 0);
}

#[test]
fn session_round_trip() {
    let run = block_on(simulated::session_round_trip()).unwrap();
    assert_eq!((run.http_status, run.config_version), (201, 2));
}

#[test]
fn provisioning_store() {
    assert!(block_on(simulated::provisioning_store()).unwrap().ca_chunks > 0);
}

#[test]
fn console_flow() {
    assert!(block_on(simulated::console_flow()).unwrap() > 0);
}

#[test]
fn ca_sync() {
    assert!(block_on(simulated::ca_sync()).unwrap() > 0);
}

#[test]
fn ota_lifecycle() {
    // Rejected as seq 2, confirmed as the next one that selects app1.
    let run = block_on(simulated::ota_lifecycle()).unwrap();
    assert_eq!(run.confirmed_seq, 4);
}

#[test]
fn session_http_get() {
    let feeds = Feeds::default();
    let run = block_on(simulated::session_http_get(&feeds)).unwrap();
    // One per downloaded block, one before the read-back, one before the
    // activation.
    assert_eq!(feeds.0.get(), u32::from(run.reads) + 2);
}

#[test]
fn dry_run_wake_on_every_battery() {
    for (percent, charging, tier) in [
        (80, false, BatteryTier::Normal),
        (3, false, BatteryTier::Critical),
        (3, true, BatteryTier::Normal),
    ] {
        let mut battery = FixedBattery::new(BatteryPercent::saturating(percent), charging);
        assert_eq!(
            block_on(simulated::run_dry_wake(&mut battery, &())),
            (tier, true),
            "{percent} % charging={charging}"
        );
    }
}

#[test]
fn the_whole_boot_suite_passes_and_proves_progress() {
    let feeds = Feeds::default();
    assert!(block_on(run(&feeds)));
    // At least once after each of the 17 self-tests.
    assert!(feeds.0.get() >= 17, "{}", feeds.0.get());
}

#[test]
fn one_failure_fails_the_run_whatever_follows() {
    let feeds = Feeds::default();
    let mut runner = Runner::new(&feeds);
    runner.check("first", Ok(()));
    assert!(runner.all_passed());
    runner.check("second", Err("broken"));
    runner.check("third", Ok(()));
    assert!(!runner.all_passed());

    let mut runner = Runner::new(&feeds);
    runner.check_with("detailed", Ok(7));
    assert!(runner.all_passed());
    runner.check_with("detailed", Err::<u8, _>("broken"));
    runner.check_with("detailed", Ok(8));
    assert!(!runner.all_passed());
    assert_eq!(feeds.0.get(), 6);
}
