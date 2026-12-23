//! Wake-cycle controller tests against scripted in-memory ports.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use embassy_futures::block_on;
use tracker_core::cycle::{FlushStatus, GnssOutcome, MAX_BATCH_FIXES, QueueWrite, SkipReason};
use tracker_core::policy::CRITICAL_SLEEP_S;
use tracker_core::ports::{
    BatteryReader, PositionSource, QueuePushOutcome, TelemetryQueuePort, TelemetryUplink,
    UplinkResponse, WakeClock,
};
use tracker_core::rtc_state::BOOT_LOOP_SLEEP_S;
use tracker_core::{
    BackoffState, BatteryPercent, BatterySnapshot, BatteryTier, Coordinates, CycleAction,
    DeviceConfig, MicroDegrees, RtcState, TelemetryFix, TrackingMode, UnixTime, UploadOutcome,
    WakePorts, WakeSummary, run_wake_cycle,
};

#[derive(Clone, Debug, PartialEq)]
enum Event {
    Battery,
    Gnss { timeout_s: u32 },
    Push(u32),
    Upload(Vec<u32>),
}

type Log = Rc<RefCell<Vec<Event>>>;

/// Seconds since the wake started; GNSS and uploads advance it.
type Elapsed = Rc<Cell<u32>>;

struct FakeGnss {
    log: Log,
    elapsed: Elapsed,
    results: VecDeque<Result<TelemetryFix, ()>>,
}

impl PositionSource for FakeGnss {
    type Error = ();

    async fn acquire_fix(&mut self, timeout_s: u32) -> Result<TelemetryFix, ()> {
        self.log.borrow_mut().push(Event::Gnss { timeout_s });
        self.elapsed.set(self.elapsed.get() + 20);
        self.results.pop_front().unwrap_or(Err(()))
    }
}

type Responder = Box<dyn FnMut(&[TelemetryFix]) -> Result<UplinkResponse, ()>>;

struct FakeUplink<const MAX: usize> {
    log: Log,
    elapsed: Elapsed,
    respond: Responder,
}

impl<const MAX: usize> TelemetryUplink for FakeUplink<MAX> {
    type Error = ();
    const MAX_BATCH_FIXES: usize = MAX;

    async fn upload(&mut self, batch: &[TelemetryFix]) -> Result<UplinkResponse, ()> {
        assert!(
            !batch.is_empty() && batch.len() <= MAX,
            "batch of {}",
            batch.len()
        );
        self.log.borrow_mut().push(Event::Upload(
            batch
                .iter()
                .map(|fix| fix.recorded_at().as_secs())
                .collect(),
        ));
        self.elapsed.set(self.elapsed.get() + 5);
        (self.respond)(batch)
    }
}

struct FakeQueue {
    log: Log,
    items: VecDeque<TelemetryFix>,
    capacity: usize,
    fail_push: bool,
    fail_peek: bool,
}

impl TelemetryQueuePort for FakeQueue {
    type Error = ();

    async fn push(&mut self, fix: &TelemetryFix) -> Result<QueuePushOutcome, ()> {
        self.log
            .borrow_mut()
            .push(Event::Push(fix.recorded_at().as_secs()));
        if self.fail_push {
            return Err(());
        }
        let mut evicted = 0;
        while self.items.len() >= self.capacity {
            self.items.pop_front();
            evicted += 1;
        }
        self.items.push_back(*fix);
        Ok(if evicted == 0 {
            QueuePushOutcome::Stored
        } else {
            QueuePushOutcome::StoredWithEviction { evicted }
        })
    }

    async fn peek(&mut self) -> Result<Option<TelemetryFix>, ()> {
        if self.fail_peek {
            return Err(());
        }
        Ok(self.items.front().copied())
    }

    async fn pop(&mut self) -> Result<Option<TelemetryFix>, ()> {
        Ok(self.items.pop_front())
    }

    async fn peek_batch(&mut self, out: &mut [TelemetryFix]) -> Result<usize, ()> {
        if self.fail_peek {
            return Err(());
        }
        let count = out.len().min(self.items.len());
        for (slot, fix) in out.iter_mut().zip(&self.items) {
            *slot = *fix;
        }
        Ok(count)
    }
}

struct FakeBattery {
    log: Log,
    reading: Result<Option<BatterySnapshot>, ()>,
}

impl BatteryReader for FakeBattery {
    type Error = ();

    async fn read_battery(&mut self) -> Result<Option<BatterySnapshot>, ()> {
        self.log.borrow_mut().push(Event::Battery);
        self.reading
    }
}

struct FakeClock(Elapsed);

impl WakeClock for FakeClock {
    fn elapsed_s(&mut self) -> u32 {
        self.0.get()
    }
}

struct Rig<const MAX: usize = 4> {
    log: Log,
    elapsed: Elapsed,
    gnss: FakeGnss,
    uplink: FakeUplink<MAX>,
    queue: FakeQueue,
    battery: FakeBattery,
    clock: FakeClock,
    rtc: RtcState,
    config: DeviceConfig,
}

impl<const MAX: usize> Rig<MAX> {
    fn new() -> Self {
        let log = Log::default();
        let elapsed = Elapsed::default();
        Self {
            gnss: FakeGnss {
                log: log.clone(),
                elapsed: elapsed.clone(),
                results: VecDeque::new(),
            },
            uplink: FakeUplink {
                log: log.clone(),
                elapsed: elapsed.clone(),
                respond: Box::new(|_| Ok(UplinkResponse::new(UploadOutcome::Accepted))),
            },
            queue: FakeQueue {
                log: log.clone(),
                items: VecDeque::new(),
                capacity: 1_000,
                fail_push: false,
                fail_peek: false,
            },
            battery: FakeBattery {
                log: log.clone(),
                reading: Ok(Some(snapshot(80, false))),
            },
            clock: FakeClock(elapsed.clone()),
            log,
            elapsed,
            rtc: RtcState::DEFAULT,
            config: DeviceConfig::DEFAULT,
        }
    }

    fn respond(
        &mut self,
        respond: impl FnMut(&[TelemetryFix]) -> Result<UplinkResponse, ()> + 'static,
    ) {
        self.uplink.respond = Box::new(respond);
    }

    fn always(&mut self, outcome: UploadOutcome) {
        self.respond(move |_| Ok(UplinkResponse::new(outcome)));
    }

    fn next_fix(&mut self, fix: TelemetryFix) {
        self.gnss.results.push_back(Ok(fix));
    }

    fn backlog(&mut self, seconds: impl IntoIterator<Item = u32>) {
        self.queue
            .items
            .extend(seconds.into_iter().map(|secs| fix_at(0, 0, secs)));
    }

    fn queued(&self) -> Vec<u32> {
        self.queue
            .items
            .iter()
            .map(|fix| fix.recorded_at().as_secs())
            .collect()
    }

    /// Runs one wake (the wake clock restarts at 0, like a fresh boot).
    fn wake(&mut self) -> WakeSummary {
        self.log.borrow_mut().clear();
        self.elapsed.set(0);
        let config = self.config;
        block_on(run_wake_cycle(
            &mut self.rtc,
            &config,
            WakePorts {
                gnss: &mut self.gnss,
                uplink: &mut self.uplink,
                queue: &mut self.queue,
                battery: &mut self.battery,
                clock: &mut self.clock,
            },
        ))
    }

    fn events(&self) -> Vec<Event> {
        self.log.borrow().clone()
    }

    fn uploads(&self) -> Vec<Vec<u32>> {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                Event::Upload(batch) => Some(batch),
                _ => None,
            })
            .collect()
    }
}

fn snapshot(level: u8, charging: bool) -> BatterySnapshot {
    BatterySnapshot {
        level: BatteryPercent::new(level).unwrap(),
        charging,
    }
}

/// A fix `north_m` / `east_m` metres (approx.) from a point in Buenos Aires.
fn fix_at(north_m: i32, east_m: i32, secs: u32) -> TelemetryFix {
    // ~0.111 m per microdegree of latitude; ~0.0915 m per microdegree of
    // longitude at 34.6 deg S.
    let lat = -34_603_700 + north_m * 9;
    let lon = -58_381_600 + east_m * 11;
    TelemetryFix::new(
        Coordinates::new(MicroDegrees::new(lat), MicroDegrees::new(lon)).unwrap(),
        UnixTime::from_secs(secs),
    )
}

#[test]
fn normal_wake_fixes_queues_uploads_then_sleeps() {
    let mut rig = Rig::<4>::new();
    rig.next_fix(fix_at(0, 0, 1_000));
    let summary = rig.wake();

    assert_eq!(summary.boot_count, 1);
    assert_eq!(summary.tier, BatteryTier::Normal);
    assert_eq!(summary.mode, TrackingMode::Normal);
    assert_eq!(
        summary.gnss,
        GnssOutcome::Fixed { timeout_s: 90 },
        "cold start"
    );
    assert_eq!(
        summary.queue_write,
        QueueWrite::Stored(QueuePushOutcome::Stored)
    );
    assert_eq!(summary.flush.status, FlushStatus::Drained);
    assert_eq!((summary.flush.requests, summary.flush.accepted), (1, 1));
    assert_eq!(summary.next_sleep_s, 300);
    assert_eq!(summary.next_action(), CycleAction::Sleep { seconds: 300 });

    // Battery first, GNSS strictly before the uplink.
    assert_eq!(
        rig.events(),
        vec![
            Event::Battery,
            Event::Gnss { timeout_s: 90 },
            Event::Push(1_000),
            Event::Upload(vec![1_000]),
        ]
    );
    // The queued fix carries the battery level sampled this wake.
    assert_eq!(
        summary.fix.unwrap().battery().map(BatteryPercent::get),
        Some(80)
    );
    assert!(rig.queued().is_empty());

    // RTC state: anchor, UTC, monotonic time = active (20 s GNSS + 5 s
    // upload) + sleep.
    assert_eq!(rig.rtc.last_fix, Some(fix_at(0, 0, 0).coordinates()));
    assert_eq!(rig.rtc.last_known_utc, Some(UnixTime::from_secs(1_000)));
    assert_eq!(rig.rtc.monotonic_secs, 25 + 300);
    assert_eq!(rig.rtc.backoff, BackoffState::IDLE);
}

#[test]
fn warm_timeout_once_a_fix_is_known() {
    let mut rig = Rig::<4>::new();
    rig.next_fix(fix_at(0, 0, 1));
    rig.wake();
    rig.next_fix(fix_at(500, 0, 2));
    let summary = rig.wake();
    assert_eq!(summary.boot_count, 2);
    assert_eq!(summary.gnss, GnssOutcome::Fixed { timeout_s: 75 });
}

#[test]
fn gnss_failure_still_flushes_the_backlog() {
    let mut rig = Rig::<4>::new();
    rig.backlog([10, 20]);
    let summary = rig.wake(); // no scripted fix: GNSS fails

    assert_eq!(summary.gnss, GnssOutcome::Failed { timeout_s: 90 });
    assert_eq!(summary.queue_write, QueueWrite::NoFix);
    assert_eq!(summary.fix, None);
    assert_eq!(summary.flush.status, FlushStatus::Drained);
    assert_eq!(rig.uploads(), vec![vec![10, 20]]);
    assert_eq!(rig.rtc.last_known_utc, None);
}

#[test]
fn transient_failures_back_off_exponentially_and_keep_data() {
    let mut rig = Rig::<4>::new();
    rig.always(UploadOutcome::TransientFailure);
    rig.next_fix(fix_at(0, 0, 100));
    let first = rig.wake();

    assert_eq!(first.flush.status, FlushStatus::TransientFailure);
    assert_eq!(rig.queued(), vec![100], "kept for the next attempt");
    assert_eq!(rig.rtc.backoff.consecutive_failures(), 1);
    // Failure recorded at t = 25 s: retry after 120 s +- 15 %.
    let retry_at = rig.rtc.backoff.next_attempt_s();
    assert!((25 + 102..=25 + 138).contains(&retry_at), "{retry_at}");

    // An early wake (say, the button) inside the backoff window: no upload.
    rig.rtc.monotonic_secs = 60;
    rig.next_fix(fix_at(500, 0, 200));
    let early = rig.wake();
    assert_eq!(
        early.flush.status,
        FlushStatus::BackoffActive {
            remaining_s: retry_at - 80
        }
    );
    assert!(rig.uploads().is_empty());
    assert_eq!(rig.queued(), vec![100, 200]);

    // Next scheduled wake is past the deadline: retry, fail, double.
    let failed_at = rig.rtc.monotonic_secs + 25;
    rig.next_fix(fix_at(1_000, 0, 300));
    let second = rig.wake();
    assert_eq!(second.flush.status, FlushStatus::TransientFailure);
    assert_eq!(rig.rtc.backoff.consecutive_failures(), 2);
    let delay = rig.rtc.backoff.next_attempt_s() - failed_at;
    assert!((204..=276).contains(&delay), "{delay}");
    // Backoff only gates uploads: fixes keep their 5-minute cadence.
    assert_eq!(second.next_sleep_s, 300);
}

#[test]
fn transport_errors_are_transient() {
    let mut rig = Rig::<4>::new();
    rig.respond(|_| Err(()));
    rig.next_fix(fix_at(0, 0, 1));
    let summary = rig.wake();
    assert_eq!(summary.flush.status, FlushStatus::TransportError);
    assert_eq!(rig.rtc.backoff.consecutive_failures(), 1);
    assert_eq!(rig.queued(), vec![1]);
}

#[test]
fn auth_rejection_keeps_data_and_backs_off_for_an_hour() {
    let mut rig = Rig::<4>::new();
    rig.always(UploadOutcome::AuthOrDeviceRejected);
    rig.backlog(1..=6);
    rig.next_fix(fix_at(0, 0, 7));
    let summary = rig.wake();

    assert_eq!(summary.flush.status, FlushStatus::AuthRejected);
    assert_eq!(summary.flush.requests, 1, "no hammering");
    assert_eq!(rig.queued(), (1..=7).collect::<Vec<_>>());
    let wait = rig.rtc.backoff.remaining_s(25);
    assert!((3060..=4140).contains(&wait), "{wait}");
}

#[test]
fn duplicate_is_an_idempotent_ack_and_draining_continues() {
    let mut rig = Rig::<4>::new();
    rig.rtc.backoff = BackoffState::from_parts(3, 0); // failures on record, but due
    let mut first = true;
    rig.respond(move |_| {
        let outcome = if first {
            UploadOutcome::DuplicateAccepted
        } else {
            UploadOutcome::Accepted
        };
        first = false;
        Ok(UplinkResponse::new(outcome))
    });
    rig.backlog(1..=5);
    rig.next_fix(fix_at(0, 0, 6));
    let summary = rig.wake();

    assert_eq!(rig.uploads(), vec![vec![1, 2, 3, 4], vec![5, 6]]);
    assert_eq!(summary.flush.status, FlushStatus::Drained);
    assert_eq!((summary.flush.duplicates, summary.flush.accepted), (4, 2));
    assert!(rig.queued().is_empty());
    assert_eq!(
        rig.rtc.backoff,
        BackoffState::IDLE,
        "409 resets the backoff"
    );
}

#[test]
fn malformed_fix_is_isolated_and_dropped_without_blocking() {
    const POISON: u32 = 666;
    let mut rig = Rig::<4>::new();
    rig.respond(|batch| {
        let poisoned = batch
            .iter()
            .any(|fix| fix.recorded_at().as_secs() == POISON);
        Ok(UplinkResponse::new(if poisoned {
            UploadOutcome::MalformedRejected
        } else {
            UploadOutcome::Accepted
        }))
    });
    rig.backlog([1, POISON, 2, 3]);
    rig.next_fix(fix_at(0, 0, 4));
    let summary = rig.wake();

    assert_eq!(
        rig.uploads(),
        vec![
            vec![1, POISON, 2, 3], // 400: isolate one fix at a time
            vec![1],
            vec![POISON], // 400 on a single fix: drop it
            vec![2],
            vec![3],
            vec![4], // isolation over: full batches again
        ]
    );
    assert_eq!(summary.flush.status, FlushStatus::Drained);
    assert_eq!(summary.flush.accepted, 4);
    assert_eq!(summary.flush.dropped_malformed, 1);
    assert_eq!(rig.rtc.dropped_malformed, 1);
    assert_eq!(rig.rtc.backoff, BackoffState::IDLE, "no backoff for 400");
    assert!(rig.queued().is_empty());
}

/// Answers `400` to every batch that holds a fix for which `poisoned` is
/// true, `201` otherwise.
fn reject_poison(
    poisoned: impl Fn(u32) -> bool + 'static,
) -> impl FnMut(&[TelemetryFix]) -> Result<UplinkResponse, ()> + 'static {
    move |batch| {
        let rejected = batch
            .iter()
            .any(|fix| poisoned(fix.recorded_at().as_secs()));
        Ok(UplinkResponse::new(if rejected {
            UploadOutcome::MalformedRejected
        } else {
            UploadOutcome::Accepted
        }))
    }
}

#[test]
fn a_malformed_fix_never_stalls_a_queue_with_one_batch_per_wake() {
    const POISON: u32 = 666;
    let mut rig = Rig::<4>::new();
    rig.config.max_batches_per_wake = 1;
    rig.respond(reject_poison(|at| at == POISON));
    rig.backlog([1, POISON, 2, 3, 4]);
    let summary = rig.wake(); // no scripted fix: GNSS fails

    assert_eq!(
        rig.uploads(),
        vec![
            vec![1, POISON, 2, 3], // the one batch the wake may send
            vec![1],               // its isolation, on top of the limit
            vec![POISON],
            vec![2],
            vec![3],
        ]
    );
    assert_eq!(summary.flush.status, FlushStatus::BatchLimit);
    assert_eq!(summary.flush.requests, 5);
    assert_eq!(summary.flush.accepted, 3);
    assert_eq!(rig.rtc.dropped_malformed, 1);
    assert_eq!(rig.queued(), vec![4], "the limit still holds after it");

    let summary = rig.wake();
    assert_eq!(rig.uploads(), vec![vec![4]]);
    assert_eq!(summary.flush.status, FlushStatus::Drained);
}

#[test]
fn a_malformed_fix_never_stalls_the_queue_on_a_critical_battery() {
    const POISON: u32 = 666;
    let mut rig = Rig::<4>::new();
    rig.rtc.last_battery_tier = BatteryTier::Critical;
    rig.battery.reading = Ok(Some(snapshot(8, false)));
    rig.respond(reject_poison(|at| at == POISON));
    rig.backlog([1, 2, 3, POISON, 4, 5]);

    let summary = rig.wake();
    assert_eq!(summary.tier, BatteryTier::Critical);
    assert_eq!(rig.rtc.dropped_malformed, 1);
    assert_eq!(summary.flush.status, FlushStatus::BatchLimit);
    assert_eq!(rig.queued(), vec![4, 5]);
    assert_eq!(summary.next_sleep_s, CRITICAL_SLEEP_S);

    // Without a rejection the tier still sends a single request.
    let summary = rig.wake();
    assert_eq!(rig.uploads(), vec![vec![4, 5]]);
    assert_eq!(summary.flush.requests, 1);
    assert_eq!(summary.flush.status, FlushStatus::Drained);
}

#[test]
fn isolation_adds_at_most_one_full_batch_of_requests_per_wake() {
    for max_batches in [1, 2, 8] {
        let mut rig = Rig::<MAX_BATCH_FIXES>::new();
        rig.config.max_batches_per_wake = max_batches;
        rig.respond(reject_poison(|_| true)); // the worst case: every fix
        rig.backlog(1..=100);
        let mut wakes = 0;
        while !rig.queue.items.is_empty() {
            let before = rig.queue.items.len();
            let summary = rig.wake();
            assert!(
                usize::from(summary.flush.requests) <= usize::from(max_batches) + MAX_BATCH_FIXES,
                "{max_batches} batches per wake: {:?}",
                summary.flush
            );
            assert!(rig.queue.items.len() < before, "every wake makes progress");
            wakes += 1;
        }
        assert_eq!(rig.rtc.dropped_malformed, 100);
        assert!(wakes <= 100_usize.div_ceil(MAX_BATCH_FIXES), "{wakes}");
    }
}

#[test]
fn request_cap_bounds_modem_time() {
    let mut rig = Rig::<4>::new();
    rig.config.max_batches_per_wake = 2;
    rig.backlog(1..=12);
    rig.next_fix(fix_at(0, 0, 13));
    let summary = rig.wake();

    assert_eq!(summary.flush.status, FlushStatus::BatchLimit);
    assert_eq!(summary.flush.requests, 2);
    assert_eq!(rig.queued(), (9..=13).collect::<Vec<_>>());
    assert_eq!(rig.rtc.backoff, BackoffState::IDLE);
}

#[test]
fn transport_batch_size_is_respected() {
    let mut rig = Rig::<2>::new();
    rig.backlog(1..=4);
    rig.next_fix(fix_at(0, 0, 5));
    rig.wake();
    assert_eq!(rig.uploads(), vec![vec![1, 2], vec![3, 4], vec![5]]);
}

#[test]
fn entering_critical_takes_one_last_gasp_fix() {
    let mut rig = Rig::<4>::new();
    rig.rtc.last_battery_tier = BatteryTier::Low;
    rig.battery.reading = Ok(Some(snapshot(9, false)));
    rig.next_fix(fix_at(0, 0, 50));
    let summary = rig.wake();

    assert_eq!(summary.tier, BatteryTier::Critical);
    assert_eq!(summary.mode, TrackingMode::Eco);
    assert!(matches!(summary.gnss, GnssOutcome::Fixed { .. }));
    let fix = summary.fix.unwrap();
    assert_eq!(
        fix.battery().map(BatteryPercent::get),
        Some(9),
        "the backend sees the critical level"
    );
    assert_eq!(rig.uploads(), vec![vec![50]]);
    assert_eq!(summary.next_sleep_s, CRITICAL_SLEEP_S);

    // Still critical on the next wake: no GNSS.
    rig.next_fix(fix_at(0, 0, 51)); // must not be consumed
    let summary = rig.wake();
    assert_eq!(
        summary.gnss,
        GnssOutcome::Skipped(SkipReason::CriticalBattery)
    );
    assert_eq!(rig.gnss.results.len(), 1);
}

#[test]
fn critical_battery_skips_gnss_and_uploads_once() {
    let mut rig = Rig::<4>::new();
    rig.rtc.last_battery_tier = BatteryTier::Critical;
    rig.battery.reading = Ok(Some(snapshot(8, false)));
    rig.backlog(1..=10);
    rig.next_fix(fix_at(0, 0, 99)); // must not be consumed
    let summary = rig.wake();

    assert_eq!(summary.tier, BatteryTier::Critical);
    assert_eq!(summary.mode, TrackingMode::Eco);
    assert_eq!(
        summary.gnss,
        GnssOutcome::Skipped(SkipReason::CriticalBattery)
    );
    assert!(
        !rig.events()
            .iter()
            .any(|event| matches!(event, Event::Gnss { .. }))
    );
    assert_eq!(rig.uploads(), vec![vec![1, 2, 3, 4]]);
    assert_eq!(summary.flush.status, FlushStatus::BatchLimit);
    assert_eq!(summary.next_sleep_s, CRITICAL_SLEEP_S);
    assert_eq!(rig.gnss.results.len(), 1);

    // With the backoff active, nothing is sent and the sleep covers it.
    rig.always(UploadOutcome::AuthOrDeviceRejected);
    rig.rtc.backoff = BackoffState::IDLE;
    let rejected = rig.wake();
    assert_eq!(rejected.flush.status, FlushStatus::AuthRejected);
    let remaining = rig.rtc.backoff.remaining_s(rejected.started_at_s + 5);
    assert_eq!(rejected.next_sleep_s, CRITICAL_SLEEP_S.max(remaining));
}

#[test]
fn boot_loop_breaker_touches_nothing_and_sleeps() {
    let mut rig = Rig::<4>::new();
    rig.rtc.monotonic_secs = 1_000;
    rig.rtc.record_panic(1_000, 0xDEAD);
    rig.rtc.record_panic(1_000, 0xDEAD);
    rig.rtc.record_panic(1_000, 0xDEAD);
    rig.backlog([1]);
    rig.next_fix(fix_at(0, 0, 2));
    let summary = rig.wake();

    assert!(summary.boot_loop);
    assert_eq!(summary.boot_count, 1);
    assert_eq!(summary.gnss, GnssOutcome::Skipped(SkipReason::BootLoop));
    assert_eq!(
        summary.flush.status,
        FlushStatus::Skipped(SkipReason::BootLoop)
    );
    assert_eq!(summary.next_sleep_s, BOOT_LOOP_SLEEP_S);
    assert!(rig.events().is_empty(), "not even the PMU is touched");
    assert_eq!(rig.rtc.monotonic_secs, 1_000 + BOOT_LOOP_SLEEP_S);

    // After the sleep the window has expired: business as usual.
    let next = rig.wake();
    assert!(!next.boot_loop);
    assert_eq!(next.flush.status, FlushStatus::Drained);
    assert_eq!(rig.uploads(), vec![vec![1, 2]]);
}

#[test]
fn battery_hysteresis_spans_wakes() {
    let mut rig = Rig::<4>::new();
    rig.config.tracking_mode = TrackingMode::Live;

    let mut north_m = 0;
    let mut wake_at = |level: u8| {
        // Keep the pet moving so the stationary stretch stays out of the way.
        north_m += 500;
        rig.battery.reading = Ok(Some(snapshot(level, false)));
        rig.next_fix(fix_at(north_m, 0, u32::from(level)));
        let summary = rig.wake();
        (summary.tier, summary.mode, summary.next_sleep_s)
    };
    assert_eq!(wake_at(50), (BatteryTier::Normal, TrackingMode::Live, 30));
    assert_eq!(wake_at(19), (BatteryTier::Low, TrackingMode::Normal, 300));
    assert_eq!(
        wake_at(23),
        (BatteryTier::Low, TrackingMode::Normal, 300),
        "hysteresis"
    );
    assert_eq!(wake_at(25), (BatteryTier::Normal, TrackingMode::Live, 30));
}

#[test]
fn unknown_battery_keeps_the_previous_tier() {
    let mut rig = Rig::<4>::new();
    rig.rtc.last_battery_tier = BatteryTier::Low;
    rig.battery.reading = Err(());
    rig.next_fix(fix_at(0, 0, 1));
    let summary = rig.wake();
    assert!(summary.battery_read_failed);
    assert_eq!(summary.tier, BatteryTier::Low);
    assert_eq!(summary.fix.unwrap().battery(), None);

    rig.battery.reading = Ok(None); // no battery / no estimate
    let summary = rig.wake();
    assert!(!summary.battery_read_failed);
    assert_eq!(summary.battery, None);
    assert_eq!(summary.tier, BatteryTier::Low);
}

#[test]
fn stationary_pet_stretches_sleep_and_movement_resets_it() {
    let mut rig = Rig::<4>::new();
    let mut sleeps = Vec::new();
    for (index, north_m) in [0, 5, -5, 10, 0, 8, 200, 205].into_iter().enumerate() {
        rig.next_fix(fix_at(north_m, 0, u32::try_from(index).unwrap()));
        let summary = rig.wake();
        sleeps.push((summary.stationary_streak, summary.next_sleep_s));
    }
    assert_eq!(
        sleeps,
        vec![
            (0, 300),
            (1, 300),
            (2, 600),
            (3, 1200),
            (4, 1800),
            (5, 1800),
            (0, 300), // moved 200 m: back to the normal interval
            (1, 300),
        ]
    );
}

#[test]
fn evictions_are_counted() {
    let mut rig = Rig::<4>::new();
    rig.always(UploadOutcome::TransientFailure);
    rig.queue.capacity = 2;
    rig.backlog([1, 2]);
    rig.next_fix(fix_at(0, 0, 3));
    let summary = rig.wake();
    assert_eq!(
        summary.queue_write,
        QueueWrite::Stored(QueuePushOutcome::StoredWithEviction { evicted: 1 })
    );
    assert_eq!(rig.rtc.dropped_queue_full, 1);
    assert_eq!(rig.queued(), vec![2, 3]);
}

#[test]
fn queue_write_failure_does_not_abort_the_wake() {
    let mut rig = Rig::<4>::new();
    rig.queue.fail_push = true;
    rig.backlog([1]);
    rig.next_fix(fix_at(0, 0, 2));
    let summary = rig.wake();
    assert_eq!(summary.queue_write, QueueWrite::Failed);
    assert_eq!(summary.flush.status, FlushStatus::Drained);
    assert_eq!(rig.uploads(), vec![vec![1]]);
}

#[test]
fn queue_read_failure_stops_the_flush_safely() {
    let mut rig = Rig::<4>::new();
    rig.queue.fail_peek = true;
    rig.next_fix(fix_at(0, 0, 1));
    let summary = rig.wake();
    assert_eq!(summary.flush.status, FlushStatus::QueueError);
    assert!(rig.uploads().is_empty());
    assert_eq!(
        rig.rtc.backoff,
        BackoffState::IDLE,
        "storage trouble is not a network failure"
    );
}

#[test]
fn invalid_config_falls_back_to_defaults() {
    let mut rig = Rig::<4>::new();
    rig.config.normal_interval_s = 1; // invalid
    rig.config.tracking_mode = TrackingMode::Eco;
    rig.next_fix(fix_at(0, 0, 1));
    let summary = rig.wake();
    assert!(summary.config_fallback);
    assert_eq!(summary.mode, TrackingMode::Normal, "default mode");
    assert_eq!(summary.next_sleep_s, 300);
}

#[test]
fn piggybacked_config_is_accepted_only_when_newer_and_ours() {
    let mut rig = Rig::<1>::new();
    rig.config.device_id = [9; 16];
    rig.config.config_version = 5;

    let echo = rig.config;
    let newer = DeviceConfig {
        config_version: 6,
        tracking_mode: TrackingMode::Live,
        ..rig.config
    };
    let stale = DeviceConfig {
        config_version: 4,
        ..newer
    };
    let foreign = DeviceConfig {
        device_id: [1; 16],
        config_version: 7,
        ..newer
    };
    let mut offers = vec![echo, stale, newer, foreign].into_iter();
    rig.respond(move |_| {
        let response = UplinkResponse::new(UploadOutcome::Accepted);
        Ok(match offers.next() {
            Some(config) => response.with_config_update(config),
            None => response,
        })
    });
    rig.backlog([1, 2, 3]);
    rig.next_fix(fix_at(0, 0, 4));
    let summary = rig.wake();

    assert_eq!(summary.flush.requests, 4);
    assert_eq!(summary.config_update, Some(newer));
    assert_eq!(
        summary.config_updates_rejected, 2,
        "the stale and the foreign offers; the echo of v5 is not an update"
    );
}

#[test]
fn echo_of_the_running_config_is_neither_update_nor_rejection() {
    let mut rig = Rig::<4>::new();
    rig.config.device_id = [3; 16];
    rig.config.config_version = 2;
    let echo = rig.config;
    rig.respond(move |_| Ok(UplinkResponse::new(UploadOutcome::Accepted).with_config_update(echo)));
    rig.next_fix(fix_at(0, 0, 10));
    let summary = rig.wake();
    assert_eq!(summary.config_update, None);
    assert_eq!(summary.config_updates_rejected, 0);
}

/// A rig in Normal mode whose next upload answer piggybacks `update`.
fn rig_with_downlink(device: u8, update_mode: TrackingMode) -> (Rig<4>, DeviceConfig) {
    let mut rig = Rig::<4>::new();
    rig.config.device_id = [device; 16];
    rig.config.config_version = 1;
    rig.config.tracking_mode = TrackingMode::Normal;
    let update = DeviceConfig {
        config_version: 2,
        tracking_mode: update_mode,
        ..rig.config
    };
    rig.respond(move |_| {
        Ok(UplinkResponse::new(UploadOutcome::Accepted).with_config_update(update))
    });
    (rig, update)
}

#[test]
fn live_downlink_shortens_this_very_sleep() {
    let (mut rig, update) = rig_with_downlink(0x51, TrackingMode::Live);
    rig.next_fix(fix_at(0, 0, 1_000));
    let summary = rig.wake();

    assert_eq!(summary.config_update, Some(update));
    assert_eq!(
        summary.mode,
        TrackingMode::Normal,
        "this wake still ran under the boot configuration"
    );
    assert_eq!(
        summary.next_sleep_s, update.live_interval_s,
        "Live is adopted for this sleep, not one Normal interval later"
    );
    assert_eq!(summary.next_sleep_s, 30);
    assert_eq!(rig.rtc.monotonic_secs, 25 + 30, "clock projected over 30 s");
}

#[test]
fn live_downlink_on_a_low_battery_is_still_demoted_to_normal() {
    let (mut rig, update) = rig_with_downlink(0x52, TrackingMode::Live);
    rig.battery.reading = Ok(Some(snapshot(18, false)));
    rig.next_fix(fix_at(0, 0, 1_000));
    let summary = rig.wake();

    assert_eq!(summary.tier, BatteryTier::Low);
    assert_eq!(summary.config_update, Some(update), "still adopted");
    assert_eq!(summary.next_sleep_s, 300, "Low demotes Live to Normal");
}

#[test]
fn eco_downlink_lengthens_this_very_sleep() {
    let (mut rig, update) = rig_with_downlink(0x53, TrackingMode::Eco);
    rig.next_fix(fix_at(0, 0, 1_000));
    let summary = rig.wake();

    assert_eq!(summary.config_update, Some(update));
    assert_eq!(summary.mode, TrackingMode::Normal);
    assert_eq!(summary.next_sleep_s, 900);
}

#[test]
fn downlinked_intervals_apply_and_critical_still_sleeps_an_hour() {
    // New intervals (not only the mode) are honoured at once.
    let (mut rig, _) = rig_with_downlink(0x54, TrackingMode::Normal);
    let update = DeviceConfig {
        config_version: 2,
        normal_interval_s: 120,
        ..rig.config
    };
    rig.respond(move |_| {
        Ok(UplinkResponse::new(UploadOutcome::Accepted).with_config_update(update))
    });
    rig.next_fix(fix_at(0, 0, 1_000));
    assert_eq!(rig.wake().next_sleep_s, 120);

    // A critical battery ignores the requested mode entirely.
    let (mut rig, update) = rig_with_downlink(0x55, TrackingMode::Live);
    rig.battery.reading = Ok(Some(snapshot(5, false)));
    rig.next_fix(fix_at(0, 0, 1_000));
    let summary = rig.wake();
    assert_eq!(summary.tier, BatteryTier::Critical);
    assert_eq!(summary.config_update, Some(update));
    assert_eq!(summary.next_sleep_s, CRITICAL_SLEEP_S);
}

#[test]
fn rejected_downlinks_leave_the_sleep_on_the_boot_configuration() {
    // A foreign device's Live config is rejected: the sleep stays Normal.
    let mut rig = Rig::<4>::new();
    rig.config.device_id = [0x56; 16];
    rig.config.config_version = 1;
    let foreign = DeviceConfig {
        device_id: [0x57; 16],
        config_version: 9,
        tracking_mode: TrackingMode::Live,
        ..rig.config
    };
    rig.respond(move |_| {
        Ok(UplinkResponse::new(UploadOutcome::Accepted).with_config_update(foreign))
    });
    rig.next_fix(fix_at(0, 0, 1_000));
    let summary = rig.wake();
    assert_eq!(summary.config_update, None);
    assert_eq!(summary.config_updates_rejected, 1);
    assert_eq!(summary.next_sleep_s, 300);
}

#[test]
fn partially_sent_batches_pop_only_what_was_sent() {
    // The uplink is offered up to 8 fixes but its byte budget only takes 3.
    let mut rig = Rig::<8>::new();
    rig.respond(|batch| {
        Ok(UplinkResponse::new(UploadOutcome::Accepted).with_fixes_sent(batch.len().min(3)))
    });
    rig.backlog(1..=7);
    rig.next_fix(fix_at(0, 0, 8));
    let summary = rig.wake();

    assert_eq!(
        rig.uploads(),
        vec![
            (1..=8).collect::<Vec<_>>(),
            (4..=8).collect(),
            (7..=8).collect(),
        ],
        "each request re-offers from the first unsent fix"
    );
    assert_eq!(summary.flush.status, FlushStatus::Drained);
    assert_eq!(summary.flush.accepted, 8);
    assert!(rig.queued().is_empty());
}

#[test]
fn an_overstated_sent_count_is_clamped_to_the_batch() {
    let mut rig = Rig::<2>::new();
    rig.respond(|_| Ok(UplinkResponse::new(UploadOutcome::Accepted).with_fixes_sent(99)));
    rig.backlog([1, 2, 3]);
    rig.next_fix(fix_at(0, 0, 4));
    let summary = rig.wake();
    assert_eq!(rig.uploads(), vec![vec![1, 2], vec![3, 4]]);
    assert_eq!(summary.flush.accepted, 4);
}

#[test]
fn nothing_sent_is_a_transport_failure_and_keeps_the_queue() {
    let mut rig = Rig::<4>::new();
    rig.respond(|_| Ok(UplinkResponse::new(UploadOutcome::Accepted).with_fixes_sent(0)));
    rig.backlog([1, 2]);
    rig.next_fix(fix_at(0, 0, 3));
    let summary = rig.wake();
    assert_eq!(summary.flush.status, FlushStatus::TransportError);
    assert_eq!(summary.flush.accepted, 0);
    assert_eq!(rig.queued(), vec![1, 2, 3]);
    assert_eq!(rig.rtc.backoff.consecutive_failures(), 1);
}

#[test]
fn malformed_isolation_covers_only_the_fixes_sent() {
    // 2 of 3 offered fixes are sent and rejected: those two are retried one
    // at a time; the third was never part of the rejected request.
    let mut rig = Rig::<3>::new();
    rig.respond(|batch| {
        let secs: Vec<u32> = batch.iter().map(|f| f.recorded_at().as_secs()).collect();
        Ok(match secs.as_slice() {
            [_, _, ..] => UplinkResponse::new(UploadOutcome::MalformedRejected).with_fixes_sent(2),
            [2] => UplinkResponse::new(UploadOutcome::MalformedRejected),
            _ => UplinkResponse::new(UploadOutcome::Accepted),
        })
    });
    rig.backlog([1, 2]);
    rig.next_fix(fix_at(0, 0, 3));
    let summary = rig.wake();
    assert_eq!(
        rig.uploads(),
        vec![vec![1, 2, 3], vec![1], vec![2], vec![3]],
        "isolation of the 2 sent fixes, then normal batching resumes"
    );
    assert_eq!(summary.flush.dropped_malformed, 1);
    assert_eq!(summary.flush.accepted, 2);
    assert!(rig.queued().is_empty());
}

// ---------------------------------------------------------------------------
// Milestone 4: the board's boot path around the controller
// ---------------------------------------------------------------------------

#[test]
fn reconciled_early_wake_keeps_the_upload_backoff() {
    let mut rig = Rig::<4>::new();
    rig.always(UploadOutcome::TransientFailure);
    rig.next_fix(fix_at(0, 0, 100));
    let first = rig.wake();
    assert_eq!(first.flush.status, FlushStatus::TransientFailure);
    let retry_at = rig.rtc.backoff.next_attempt_s();
    // GNSS 20 s + one request 5 s, then the 300 s projection.
    assert_eq!(rig.rtc.monotonic_secs, 25 + first.next_sleep_s);
    assert!(
        rig.rtc.backoff.is_due(rig.rtc.monotonic_secs),
        "the projection alone would retry at once"
    );

    // The charger ends the 300 s sleep after 30 s; the board measures it.
    rig.rtc.reconcile_sleep(first.next_sleep_s, 30);
    assert_eq!(rig.rtc.monotonic_secs, 25 + 30);
    rig.always(UploadOutcome::Accepted);
    rig.next_fix(fix_at(500, 0, 200));
    let early = rig.wake();
    assert_eq!(
        early.flush.status,
        FlushStatus::BackoffActive {
            remaining_s: retry_at - (55 + 20)
        }
    );
    assert!(rig.uploads().is_empty());
    assert_eq!(rig.queued(), vec![100, 200]);

    // The next sleep runs to term: uploads resume and drain the backlog.
    rig.rtc
        .reconcile_sleep(early.next_sleep_s, early.next_sleep_s);
    rig.next_fix(fix_at(1_000, 0, 300));
    let resumed = rig.wake();
    assert_eq!(resumed.flush.status, FlushStatus::Drained);
    assert_eq!(rig.uploads(), vec![vec![100, 200, 300]]);
    assert_eq!(rig.rtc.backoff, BackoffState::IDLE);
}

#[test]
fn crash_loop_recorded_by_the_panic_handler_parks_the_next_wake() {
    let mut rig = Rig::<4>::new();
    rig.rtc.monotonic_secs = 5_000;
    // Three boots crash 10-30 s in (the panic handler's bookkeeping).
    for uptime in [10, 30, 20] {
        rig.rtc.record_panic_at_uptime(uptime, 0x0B01);
    }
    rig.backlog([1]);
    let parked = rig.wake();
    assert!(parked.boot_loop);
    assert!(rig.events().is_empty(), "not even the PMU is touched");
    assert_eq!(parked.next_sleep_s, BOOT_LOOP_SLEEP_S);

    // The cooldown sleep runs to term: the window has expired.
    rig.rtc
        .reconcile_sleep(BOOT_LOOP_SLEEP_S, BOOT_LOOP_SLEEP_S);
    rig.next_fix(fix_at(0, 0, 2));
    let next = rig.wake();
    assert!(!next.boot_loop);
    assert_eq!(rig.uploads(), vec![vec![1, 2]]);
}
