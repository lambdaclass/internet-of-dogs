//! The provisioned wake ([`run_wake`]) over the simulated SIM7080G, RAM
//! flash and a simulated board: the warm Live chain (`park_idle`,
//! `live_warm_decision`, the once-per-boot GNSS preparation), everything
//! that ends it, what is saved between two cycles, and when the wake ceiling
//! is fed.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use std::cell::{Cell, RefCell};

use collar_app::Progress;
use collar_app::rtc_image::{MetaImage, RtcImages, StateImage, record_panic};
use collar_app::wake::{Wake, WakePlatform, run_wake};
use embassy_futures::block_on;
use sim7080g::embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use sim7080g::sim::{Hang, NO_FIX_CGNSINF, SimConfig, SimModem, SimSnapshot, SimUart};
use sim7080g::state::StateKind;
use sim7080g::{
    CellularConfig, HttpEndpoint, Modem, ModemControl, ModemSession, ModemSlot, SessionSettings,
    TlsConfig,
};
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash};
use storage::{ConfigStore, TelemetryQueue};
use tracker_core::sim::FixedBattery;
use tracker_core::{
    BatteryPercent, BatteryTier, DeviceConfig, MAX_LIVE_WARM_CYCLES, MIN_LIVE_WARM_WAIT_S,
    RtcState, SleepMeta, TrackingMode,
};

const DEVICE: [u8; 16] = [0x5d; 16];
const DEVICE_TEXT: &str = "5d5d5d5d-5d5d-5d5d-5d5d-5d5d5d5d5d5d";
const ENDPOINT: HttpEndpoint<'static> = HttpEndpoint {
    base_url: "https://api.internet-of-dogs.test",
    tls: TlsConfig::Tls12 {
        ca_cert_name: "ca.pem",
    },
    bearer_token: Some("ptk_wake_test"),
};
const PEM: &[u8] =
    b"-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUQ2E=\n-----END CERTIFICATE-----\n";
/// The clock before the first cycle, seconds.
const CLOCK_AT_BOOT: u32 = 10_000;

type Flash = SimNorFlash<{ 4 * SECTOR_SIZE }>;
const REGION: std::ops::Range<u32> = 0..(4 * SECTOR_SIZE) as u32;

/// The RTC memory: the two images, and every state written.
struct Images {
    state: StateImage,
    meta: MetaImage,
    states_written: Vec<RtcState>,
}

impl RtcImages for Images {
    fn read_state(&self) -> StateImage {
        self.state
    }

    fn write_state(&mut self, image: &StateImage) {
        self.state = *image;
        self.states_written.push(RtcState::decode(image).unwrap());
    }

    fn read_meta(&self) -> MetaImage {
        self.meta
    }

    fn write_meta(&mut self, image: &MetaImage) {
        self.meta = *image;
    }
}

/// What the test does right before the `n`-th tick (from 1) of the waits.
type OnTick<'s> = Box<dyn FnMut(u32, &SimModem<'s>) + 's>;

/// The board around the simulated modem, on the modem's virtual clock.
struct Board<'s> {
    sim: &'s SimModem<'s>,
    images: Images,
    progress: Cell<u32>,
    /// The modem at every feed of the wake ceiling.
    ceiling_feeds: Vec<SimSnapshot>,
    ticks: u32,
    /// The button is down from this tick on.
    press_at_tick: Option<u32>,
    on_tick: OnTick<'s>,
    rail_cuts: u32,
}

impl<'s> Board<'s> {
    fn new(sim: &'s SimModem<'s>) -> Self {
        Self {
            sim,
            images: Images {
                state: RtcState::DEFAULT.encode(),
                meta: SleepMeta::EMPTY.encode(),
                states_written: Vec::new(),
            },
            progress: Cell::new(0),
            ceiling_feeds: Vec::new(),
            ticks: 0,
            press_at_tick: None,
            on_tick: Box::new(|_, _| {}),
            rail_cuts: 0,
        }
    }
}

impl Progress for Board<'_> {
    fn feed(&self) {
        self.progress.set(self.progress.get() + 1);
    }
}

impl WakePlatform for Board<'_> {
    type Images = Images;

    fn uptime_us(&self) -> u64 {
        self.sim.snapshot().now_ms * 1_000
    }

    fn button_pressed(&self) -> bool {
        self.press_at_tick.is_some_and(|tick| self.ticks >= tick)
    }

    async fn wait_1s(&mut self) {
        self.ticks += 1;
        (self.on_tick)(self.ticks, self.sim);
        self.sim.control().delay_ms(1_000).await;
    }

    fn feed_between_cycles(&mut self) {
        self.ceiling_feeds.push(self.sim.snapshot());
    }

    fn rtc_images(&mut self) -> &mut Images {
        &mut self.images
    }

    async fn cut_modem_rails(&mut self) {
        self.rail_cuts += 1;
    }
}

/// The modem's UART, where the modem hangs (until its supply is cycled) on
/// receiving the `nth` command that starts with `command`.
struct HangOn<'s> {
    sim: &'s SimModem<'s>,
    uart: SimUart<'s>,
    command: Option<(&'static str, u32)>,
}

impl ErrorType for HangOn<'_> {
    type Error = ErrorKind;
}

impl Read for HangOn<'_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
        self.uart.read(buf).await
    }
}

impl Write for HangOn<'_> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, ErrorKind> {
        if let Some((command, nth)) = &mut self.command
            && buf.starts_with(command.as_bytes())
        {
            *nth -= 1;
            if *nth == 0 {
                self.command = None;
                self.sim.set_hang(Hang::UntilPowerCycle);
            }
        }
        self.uart.write(buf).await
    }

    async fn flush(&mut self) -> Result<(), ErrorKind> {
        self.uart.flush().await
    }
}

/// What varies between wakes.
#[derive(Clone, Copy)]
struct Setup {
    config: DeviceConfig,
    battery_pct: u8,
    last_tier: BatteryTier,
    /// A certificate stored in flash and not in the modem yet.
    ca_pem: Option<&'static [u8]>,
    /// See [`HangOn`].
    hang_on: Option<(&'static str, u32)>,
}

impl Setup {
    /// An 80 % battery, no certificate to sync, a healthy modem.
    const fn new(mode: TrackingMode) -> Self {
        Self {
            config: DeviceConfig {
                device_id: DEVICE,
                tracking_mode: mode,
                live_interval_s: 30,
                normal_interval_s: 300,
                ..DeviceConfig::DEFAULT
            },
            battery_pct: 80,
            last_tier: BatteryTier::Normal,
            ca_pem: None,
            hang_on: None,
        }
    }
}

const LIVE: Setup = Setup::new(TrackingMode::Live);

/// How a wake ended.
struct Outcome {
    sleep_s: u32,
    rtc: RtcState,
    stats: sim7080g::session::SessionStats,
    modem: Option<StateKind>,
    /// The configuration saved, if any.
    stored: Option<DeviceConfig>,
    queued: usize,
}

fn wake<'s>(sim: &'s SimModem<'s>, board: &mut Board<'s>, setup: Setup) -> Outcome {
    let uart = HangOn {
        sim,
        uart: sim.uart(),
        command: setup.hang_on,
    };
    let slot = RefCell::new(ModemSlot::Off(Modem::new(uart, sim.control())));
    let session = ModemSession::new(
        &slot,
        SessionSettings::new(DEVICE, ENDPOINT, CellularConfig::new("iot.test")),
    );
    let mut config_store = ConfigStore::new(Flash::new(), REGION).unwrap();
    if let Some(pem) = setup.ca_pem {
        block_on(config_store.save_ca_cert("ca.pem", pem)).unwrap();
    }
    let mut queue = TelemetryQueue::new(Flash::new(), REGION).unwrap();
    let mut rtc = RtcState {
        boot_count: 7,
        monotonic_secs: CLOCK_AT_BOOT,
        last_battery_tier: setup.last_tier,
        ..RtcState::DEFAULT
    };
    let sleep_s = block_on(run_wake(
        Wake {
            session: &session,
            ca_cert_name: setup.ca_pem.map(|_| "ca.pem"),
            config_store: &mut config_store,
            queue: &mut queue,
            battery: &mut FixedBattery::new(BatteryPercent::saturating(setup.battery_pct), false),
            platform: board,
            rtc: &mut rtc,
        },
        setup.config,
    ));
    Outcome {
        sleep_s,
        rtc,
        stats: session.stats(),
        modem: session.state(),
        stored: block_on(config_store.load()).unwrap(),
        queued: block_on(queue.len()).unwrap(),
    }
}

/// Seconds on the simulated clock.
fn now_s(sim: &SimModem<'_>) -> u32 {
    u32::try_from(sim.snapshot().now_ms / 1_000).unwrap()
}

/// The modem as `park_idle` leaves it: supplied and running, antenna off,
/// GNSS engine off, detached.
fn is_parked(modem: &SimSnapshot) -> bool {
    modem.dc3
        && modem.running
        && !modem.antenna
        && !modem.gnss_on
        && !modem.pdp_active
        && !modem.http_connected
}

fn assert_powered_off(sim: &SimModem<'_>, outcome: &Outcome) {
    let modem = sim.snapshot();
    assert!(!modem.dc3 && !modem.antenna && !modem.running, "{modem:?}");
    assert_eq!(outcome.modem, Some(StateKind::PoweredOff));
}

/// A `201` answer carrying `mode` as configuration `version`.
fn answer_with_config(version: u32, mode: &str) -> String {
    format!(
        r#"{{"accepted":1,"duplicates":0,"telemetry":[],"config":{{"device_id":"{DEVICE_TEXT}","config_version":{version},"tracking_mode":"{mode}","normal_interval_s":300,"live_interval_s":30,"eco_interval_s":900,"stationary_max_interval_s":1800,"stationary_radius_m":25,"gnss_timeout_warm_s":75,"gnss_timeout_cold_s":90,"max_batches_per_wake":8}}}}"#
    )
}

#[test]
fn live_cycles_share_one_boot_until_the_button_ends_the_chain() {
    // The engine reports the stalled `+CGNSXTRA: -2`, as the real modem did.
    let sim = SimModem::new(SimConfig {
        xtra_stalled: true,
        ..SimConfig::DEFAULT
    });
    let mut board = Board::new(&sim);
    // Three waits of at most 30 s; pressed a few seconds into the third.
    board.press_at_tick = Some(55);
    let outcome = wake(&sim, &mut board, LIVE);

    // Three cycles, one power-on: the supply was never cut in between.
    assert_eq!(outcome.stats.gnss_sessions, 3);
    assert_eq!(outcome.stats.requests, 3);
    assert_eq!(outcome.stats.power_ons, 1);
    let sim_stats = sim.stats();
    assert_eq!((sim_stats.boots, sim_stats.dc3_on_events), (1, 1));
    assert_eq!(sim_stats.dc3_off_events, 1, "only the final power-off");
    // The once-per-boot GNSS preparation ran in the first cycle alone: the
    // later ones kept the ephemeris.
    assert_eq!(sim_stats.gnss_cold_starts, 1);
    assert_eq!(outcome.queued, 0);
    // Cycles are 30 s apart, whatever each one took.
    assert!((55..75).contains(&board.ticks), "{}", board.ticks);

    // The button ends the chain with an ordinary sleep: the modem off, the
    // clock projected from now.
    assert_powered_off(&sim, &outcome);
    assert_eq!(outcome.sleep_s, 30);
    assert_eq!(outcome.rtc.boot_count, 7 + 3, "every cycle counts");
    let at_wake = outcome.rtc.monotonic_secs - CLOCK_AT_BOOT;
    let elapsed = now_s(&sim);
    // The graceful power-off after the projection takes a few seconds.
    assert!(
        (elapsed + 20..=elapsed + 30).contains(&at_wake),
        "clock {at_wake} s after boot, {elapsed} s really elapsed"
    );
    assert_eq!(board.rail_cuts, 0);
}

#[test]
fn the_ceiling_is_fed_only_while_the_modem_is_parked() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut board = Board::new(&sim);
    board.press_at_tick = Some(40);
    wake(&sim, &mut board, LIVE);
    // Once per tick, once when each wait begins, once before each next cycle.
    assert!(board.ceiling_feeds.len() > 40);
    for modem in &board.ceiling_feeds {
        assert!(is_parked(modem), "fed inside a cycle: {modem:?}");
    }
    // Inside the cycles only the phase watchdog is fed.
    assert!(board.progress.get() >= 4, "{}", board.progress.get());
}

#[test]
fn a_wait_ends_at_the_live_interval() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut board = Board::new(&sim);
    board.press_at_tick = Some(80);
    // The tick number and time at which each wait begins.
    let waits = std::rc::Rc::new(RefCell::new(Vec::new()));
    let seen = std::rc::Rc::clone(&waits);
    let mut requests = 0;
    board.on_tick = Box::new(move |_, sim| {
        if sim.stats().http_requests != requests {
            requests = sim.stats().http_requests;
            seen.borrow_mut().push(now_s(sim));
        }
    });
    let outcome = wake(&sim, &mut board, LIVE);
    let waits = waits.borrow();
    assert_eq!(waits.len(), usize::from(outcome.stats.requests));
    // The first cycle also powers the modem on; from the second on, one
    // cycle starts every 30 s (give or take the whole seconds dropped).
    for pair in waits.windows(2).skip(1) {
        assert!((28..=32).contains(&(pair[1] - pair[0])), "{waits:?}");
    }
}

#[test]
fn a_wait_lasts_exactly_what_the_policy_says() {
    // Every cycle takes longer than its interval, so every wait is the
    // shortest one.
    let sim = SimModem::new(SimConfig {
        registration_polls: 20,
        ..SimConfig::DEFAULT
    });
    let mut board = Board::new(&sim);
    let mut setup = LIVE;
    setup.config.live_interval_s = 15;
    // Pressed during the fourth wait.
    board.press_at_tick = Some(3 * MIN_LIVE_WARM_WAIT_S + 2);
    let outcome = wake(&sim, &mut board, setup);
    assert_eq!(outcome.stats.requests, 4);
    assert_eq!(board.ticks, 3 * MIN_LIVE_WARM_WAIT_S + 2);
    // Per wait: one feed when it begins and one per tick; a finished wait
    // adds the one before the next cycle.
    let finished = 3 * (1 + MIN_LIVE_WARM_WAIT_S + 1);
    assert_eq!(
        u32::try_from(board.ceiling_feeds.len()).unwrap(),
        finished + 1 + 2
    );
}

#[test]
fn every_other_mode_sleeps_after_one_cycle() {
    for (mode, interval_s) in [(TrackingMode::Normal, 300), (TrackingMode::Eco, 900)] {
        let sim = SimModem::new(SimConfig::DEFAULT);
        let mut board = Board::new(&sim);
        let outcome = wake(&sim, &mut board, Setup::new(mode));
        assert_eq!(outcome.sleep_s, interval_s, "{mode:?}");
        assert_eq!(outcome.stats.requests, 1, "{mode:?}");
        assert_powered_off(&sim, &outcome);
        assert!(board.ceiling_feeds.is_empty(), "{mode:?}");
        assert!(board.images.states_written.is_empty(), "{mode:?}");
        assert_eq!(board.ticks, 0, "{mode:?}");
    }
}

#[test]
fn a_live_cycle_without_a_fix_sleeps_instead_of_idling_the_modem() {
    let sim = SimModem::new(SimConfig {
        gnss_reports: &[NO_FIX_CGNSINF],
        ..SimConfig::DEFAULT
    });
    let mut board = Board::new(&sim);
    let outcome = wake(&sim, &mut board, LIVE);
    assert_eq!(outcome.stats.gnss_sessions, 1);
    assert_eq!((board.ticks, board.ceiling_feeds.len()), (0, 0));
    assert_powered_off(&sim, &outcome);
}

#[test]
fn a_fix_lost_in_a_later_cycle_ends_the_chain() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut board = Board::new(&sim);
    board.on_tick = Box::new(|tick, sim| {
        if tick == 1 {
            // Indoors from here on.
            assert!(sim.set_gnss_report(NO_FIX_CGNSINF));
        }
    });
    let outcome = wake(&sim, &mut board, LIVE);
    assert_eq!(outcome.stats.gnss_sessions, 2);
    assert_eq!(outcome.stats.requests, 1, "nothing new to upload");
    assert_eq!(board.images.states_written.len(), 1);
    assert_powered_off(&sim, &outcome);
}

#[test]
fn a_downlinked_mode_change_starts_or_ends_the_chain_at_once() {
    // Normal to Live: the very cycle that adopts it stays warm.
    let sim = SimModem::new(SimConfig::DEFAULT);
    assert!(sim.set_http_response(201, answer_with_config(2, "live").as_bytes()));
    let mut board = Board::new(&sim);
    board.press_at_tick = Some(10);
    let outcome = wake(&sim, &mut board, Setup::new(TrackingMode::Normal));
    assert!(!board.ceiling_feeds.is_empty(), "stayed warm");
    assert_eq!(outcome.sleep_s, 30);
    let stored = outcome.stored.unwrap();
    assert_eq!(
        (stored.config_version, stored.tracking_mode),
        (2, TrackingMode::Live)
    );

    // Live to Normal, in the second cycle.
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut board = Board::new(&sim);
    board.on_tick = Box::new(|tick, sim| {
        if tick == 1 {
            assert!(sim.set_http_response(201, answer_with_config(2, "normal").as_bytes()));
        }
    });
    let outcome = wake(&sim, &mut board, LIVE);
    assert_eq!(outcome.stats.requests, 2);
    assert_eq!(outcome.sleep_s, 300);
    assert_eq!(outcome.stored.unwrap().tracking_mode, TrackingMode::Normal);
    assert_powered_off(&sim, &outcome);
}

#[test]
fn a_park_that_costs_a_hard_reset_ends_the_chain() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut board = Board::new(&sim);
    // Hung on the detach, after the first cycle's upload.
    let setup = Setup {
        hang_on: Some(("AT+CNACT=0,0", 1)),
        ..LIVE
    };
    let outcome = wake(&sim, &mut board, setup);
    assert_eq!(outcome.stats.requests, 1);
    assert_eq!(outcome.stats.hard_resets, 1);
    assert_eq!(outcome.rtc.modem_hard_resets, 1);
    // Not one tick of waiting, and the ceiling was left alone.
    assert_eq!((board.ticks, board.ceiling_feeds.len()), (0, 0));
    assert_eq!(outcome.sleep_s, 30);
    // The clock is projected from after the recovery, not from the cycle.
    let elapsed = now_s(&sim);
    let at_wake = outcome.rtc.monotonic_secs - CLOCK_AT_BOOT;
    assert!(
        elapsed > 20 && at_wake.abs_diff(elapsed + 30) <= 10,
        "{at_wake} vs {elapsed}"
    );
    assert_powered_off(&sim, &outcome);
}

#[test]
fn a_hard_reset_inside_a_cycle_ends_the_chain_without_a_park() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut board = Board::new(&sim);
    // Hung on the second cycle's request.
    let setup = Setup {
        hang_on: Some(("AT+SHREQ", 2)),
        ..LIVE
    };
    let outcome = wake(&sim, &mut board, setup);
    assert_eq!(outcome.stats.gnss_sessions, 2);
    assert_eq!(outcome.stats.hard_resets, 1);
    assert_eq!(outcome.rtc.modem_hard_resets, 1);
    assert_eq!(board.images.states_written.len(), 1, "one warm wait");
    assert_eq!(outcome.queued, 1, "the second fix waits for the next wake");
    assert_powered_off(&sim, &outcome);
}

#[test]
fn a_hard_reset_before_the_first_cycle_is_counted_once_and_stays_warm() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut board = Board::new(&sim);
    board.press_at_tick = Some(70);
    // Hung on the certificate upload: recovered before the first cycle.
    let setup = Setup {
        ca_pem: Some(PEM),
        hang_on: Some(("AT+CFSWFILE", 1)),
        ..LIVE
    };
    let outcome = wake(&sim, &mut board, setup);
    assert!(board.images.states_written.len() >= 2, "several warm waits");
    assert_eq!(outcome.stats.hard_resets, 1);
    assert_eq!(
        outcome.rtc.modem_hard_resets, 1,
        "the session's counter runs over the whole boot; it is added once"
    );
}

#[test]
fn the_chain_is_bounded() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut board = Board::new(&sim);
    let outcome = wake(&sim, &mut board, LIVE);
    let warm = usize::from(MAX_LIVE_WARM_CYCLES);
    assert_eq!(board.images.states_written.len(), warm);
    assert_eq!(usize::from(outcome.stats.gnss_sessions), warm + 1);
    assert_eq!(sim.stats().boots, 1);
    assert_eq!(outcome.queued, 0);
    assert_powered_off(&sim, &outcome);
}

#[test]
fn the_state_saved_between_cycles_puts_a_panic_at_its_real_time() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut board = Board::new(&sim);
    board.press_at_tick = Some(35);
    let outcome = wake(&sim, &mut board, LIVE);
    let [saved] = board.images.states_written[..] else {
        panic!("one warm wait completed");
    };
    // The first cycle's results survive a reset in the second, with the
    // clock as of this boot's start.
    assert_eq!(saved.boot_count, 8);
    assert!(saved.last_fix.is_some());
    assert!(
        saved.monotonic_secs.abs_diff(CLOCK_AT_BOOT) <= 1,
        "{} s",
        saved.monotonic_secs
    );
    assert_eq!(outcome.rtc.boot_count, 9);

    // The panic handler adds its uptime to it.
    assert_eq!(record_panic(&mut board.images, 47, 0x1234), 1);
    let crashed = RtcState::decode(&board.images.state).unwrap();
    assert_eq!(crashed.monotonic_secs, saved.monotonic_secs + 47);
    assert_eq!(crashed.last_panic_code, 0x1234);
}

#[test]
fn rails_the_modem_driver_cannot_switch_are_cut_directly() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut board = Board::new(&sim);
    board.on_tick = Box::new(|_, sim| sim.configure(|config| config.antenna_control_fails = true));
    let outcome = wake(&sim, &mut board, LIVE);
    assert_eq!(outcome.stats.gnss_sessions, 1);
    assert_eq!(board.rail_cuts, 1);
    assert_eq!(outcome.modem, Some(StateKind::PoweredOff));
}

#[test]
fn the_certificate_is_synced_once_before_the_chain() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut board = Board::new(&sim);
    board.press_at_tick = Some(35);
    let setup = Setup {
        ca_pem: Some(PEM),
        ..LIVE
    };
    let outcome = wake(&sim, &mut board, setup);
    assert_eq!(sim.stats().cert_bytes, PEM.len());
    assert_eq!(outcome.stats.requests, 2);
    assert_eq!(outcome.stats.power_ons, 1, "one power-on for sync and wake");
}

#[test]
fn a_critical_battery_defers_the_certificate_and_keeps_the_radio_off() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut board = Board::new(&sim);
    let setup = Setup {
        battery_pct: 3,
        last_tier: BatteryTier::Critical,
        ca_pem: Some(PEM),
        ..LIVE
    };
    let outcome = wake(&sim, &mut board, setup);
    assert_eq!(outcome.rtc.last_battery_tier, BatteryTier::Critical);
    assert_eq!((sim.stats().boots, sim.stats().commands), (0, 0));
    assert_eq!(outcome.sleep_s, 3_600);
    assert_eq!(board.ticks, 0);
}
