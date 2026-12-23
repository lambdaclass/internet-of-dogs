//! Fault profiles and the seeded schedule generator.
//!
//! [`generate`] turns `(seed, profile, wakes)` into one [`WakePlan`] per
//! fault-phase wake, before anything runs: battery level and charger, GNSS
//! position (or no fix, or a malformed fix), LTE coverage, a `5xx`/`429`
//! storm, the per-request fault mix of the proxy, a flash power cut, and an
//! owner `PATCH` of the configuration. The schedule depends on nothing
//! else, so it is identical on every replay.
//!
//! Geometry: the Home safe zone is a 150 m circle. Positions are generated
//! strictly inside (0..=110 m north of [`HOME`]) or strictly outside
//! (200..=500 m north), never near the boundary where PostGIS's WGS 84
//! spheroid and a spherical model could disagree.

use std::fmt;

use serde_json::{Map, Value};
use storage::sim_flash::Tear;

use super::prng::Rng;

pub use crate::e2e::HOME;

/// Radius of the Home safe zone, metres.
pub const SAFE_ZONE_RADIUS_M: f64 = 150.0;
/// Farthest generated position inside the zone, metres north of [`HOME`].
pub const INSIDE_MAX_M: i32 = 110;
/// Nearest generated position outside the zone, metres north of [`HOME`].
pub const OUTSIDE_MIN_M: i32 = 200;
/// Farthest generated position outside the zone, metres north of [`HOME`].
pub const OUTSIDE_MAX_M: i32 = 500;
/// `recorded_at` base of malformed fixes: 2096-10-02T07:06:40Z, far beyond
/// the backend's 5-minute clock-skew allowance, so the backend rejects them
/// with `400` (`recorded_at must not be in the future`).
pub const FUTURE_FIX_BASE: u32 = 4_000_000_000;

/// Decision streams of [`super::prng::Rng::derive`].
pub(crate) mod stream {
    /// The fault-phase schedule.
    pub const SCHEDULE: u64 = 1;
    /// Proxy decisions, one per batch request.
    pub const PROXY: u64 = 2;
    /// Backlog positions.
    pub const BACKLOG: u64 = 3;
}

/// `true` if a position `north_m` metres north of [`HOME`] is inside the
/// Home safe zone.
#[must_use]
pub const fn is_inside(north_m: i32) -> bool {
    north_m <= INSIDE_MAX_M
}

/// A named fault profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Profile {
    /// A balanced mix of every fault class, zone crossings and battery
    /// drain and recovery.
    Mix,
    /// Long `5xx` and `429` storms (backoff to its cap, multi-batch
    /// drains) with configuration changes during the outages.
    Storm,
    /// Frequent power cuts on the telemetry and config partitions, with
    /// every tear mode.
    FlashCuts,
    /// Delayed and reordered delivery, late duplicates, and configuration
    /// changes before, between and after uploads.
    ReorderConfig,
    /// A two-sector telemetry partition with a backlog and an outage, so
    /// the queue evicts, plus malformed (future-dated) fixes.
    EvictionMalformed,
}

impl Profile {
    /// Every profile, in `seed % 5` order.
    pub const ALL: [Self; 5] = [
        Self::Mix,
        Self::Storm,
        Self::FlashCuts,
        Self::ReorderConfig,
        Self::EvictionMalformed,
    ];

    /// The profile `--profile auto` picks for `seed` (`seed % 5`).
    #[must_use]
    pub fn for_seed(seed: u64) -> Self {
        let index = usize::try_from(seed % 5).unwrap_or(0);
        Self::ALL.get(index).copied().unwrap_or(Self::Mix)
    }

    /// CLI name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Mix => "mix",
            Self::Storm => "storm",
            Self::FlashCuts => "flash-cuts",
            Self::ReorderConfig => "reorder-config",
            Self::EvictionMalformed => "eviction-malformed",
        }
    }

    /// Parses a CLI name.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|profile| profile.name() == name)
    }

    /// The profile's tuning.
    #[must_use]
    pub const fn knobs(self) -> Knobs {
        match self {
            Self::Mix => Knobs {
                queue_sectors: 8,
                backlog: false,
                initial_outage: (0, 0),
                no_fix_pct: 8,
                malformed_pct: 4,
                outage_pct: 6,
                queue_cut_pct: 6,
                config_cut_pct: 30,
                owner_patch_pct: 10,
                cross_pct: 25,
                storms: (1, 1),
                storm_len: (3, 6),
                faults: UplinkFaults {
                    status_pct: 3,
                    drop_pct: 6,
                    lost_pct: 7,
                    hold_pct: 5,
                    relay_pct: 4,
                    dup_late_pct: 5,
                    patch_pct: 4,
                },
            },
            Self::Storm => Knobs {
                queue_sectors: 8,
                backlog: false,
                initial_outage: (0, 0),
                no_fix_pct: 5,
                malformed_pct: 0,
                outage_pct: 4,
                queue_cut_pct: 3,
                config_cut_pct: 20,
                owner_patch_pct: 15,
                cross_pct: 20,
                storms: (2, 3),
                storm_len: (6, 12),
                faults: UplinkFaults {
                    status_pct: 2,
                    drop_pct: 4,
                    lost_pct: 5,
                    hold_pct: 2,
                    relay_pct: 0,
                    dup_late_pct: 2,
                    patch_pct: 8,
                },
            },
            Self::FlashCuts => Knobs {
                queue_sectors: 8,
                backlog: false,
                initial_outage: (0, 0),
                no_fix_pct: 5,
                malformed_pct: 0,
                outage_pct: 4,
                queue_cut_pct: 40,
                config_cut_pct: 70,
                owner_patch_pct: 30,
                cross_pct: 25,
                storms: (0, 0),
                storm_len: (0, 0),
                faults: UplinkFaults {
                    status_pct: 2,
                    drop_pct: 4,
                    lost_pct: 12,
                    hold_pct: 0,
                    relay_pct: 0,
                    dup_late_pct: 3,
                    patch_pct: 4,
                },
            },
            Self::ReorderConfig => Knobs {
                queue_sectors: 8,
                backlog: false,
                initial_outage: (0, 0),
                no_fix_pct: 5,
                malformed_pct: 0,
                outage_pct: 3,
                queue_cut_pct: 3,
                config_cut_pct: 20,
                owner_patch_pct: 20,
                cross_pct: 40,
                storms: (0, 1),
                storm_len: (2, 4),
                faults: UplinkFaults {
                    status_pct: 2,
                    drop_pct: 4,
                    lost_pct: 6,
                    hold_pct: 14,
                    relay_pct: 16,
                    dup_late_pct: 14,
                    patch_pct: 14,
                },
            },
            Self::EvictionMalformed => Knobs {
                queue_sectors: 2,
                backlog: true,
                initial_outage: (6, 9),
                no_fix_pct: 5,
                malformed_pct: 15,
                outage_pct: 4,
                queue_cut_pct: 3,
                config_cut_pct: 10,
                owner_patch_pct: 8,
                cross_pct: 25,
                storms: (0, 1),
                storm_len: (2, 4),
                faults: UplinkFaults {
                    status_pct: 3,
                    drop_pct: 5,
                    lost_pct: 6,
                    hold_pct: 4,
                    relay_pct: 0,
                    dup_late_pct: 4,
                    patch_pct: 4,
                },
            },
        }
    }
}

impl fmt::Display for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Per-request fault probabilities of the proxy, percent. They are tried in
/// field order; the remainder is a clean `Forward`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UplinkFaults {
    /// A synthetic `500`/`502`/`503`/`429` without contacting the backend.
    pub status_pct: u8,
    /// Close the connection without contacting the backend.
    pub drop_pct: u8,
    /// Forward, then replace the backend's answer with `504`.
    pub lost_pct: u8,
    /// Answer `504` now, deliver the request on a later wake.
    pub hold_pct: u8,
    /// Answer a relay `201` now, deliver the request on a later wake.
    pub relay_pct: u8,
    /// Forward now and deliver a copy again on a later wake.
    pub dup_late_pct: u8,
    /// `PATCH` the configuration right before forwarding.
    pub patch_pct: u8,
}

impl UplinkFaults {
    /// No faults.
    pub const NONE: Self = Self {
        status_pct: 0,
        drop_pct: 0,
        lost_pct: 0,
        hold_pct: 0,
        relay_pct: 0,
        dup_late_pct: 0,
        patch_pct: 0,
    };
}

/// Tuning of a [`Profile`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Knobs {
    /// Telemetry partition, 4 KiB sectors.
    pub queue_sectors: usize,
    /// Fill the queue almost to capacity before the first wake.
    pub backlog: bool,
    /// Wakes without coverage at the start (inclusive range).
    pub initial_outage: (usize, usize),
    /// Wakes without a GNSS fix, percent.
    pub no_fix_pct: u8,
    /// Wakes whose fix is future-dated (rejected with `400`), percent.
    pub malformed_pct: u8,
    /// Wakes without LTE coverage, percent.
    pub outage_pct: u8,
    /// Wakes with a power cut on the telemetry partition, percent.
    pub queue_cut_pct: u8,
    /// Owner-patch wakes with a power cut on the config partition, percent.
    pub config_cut_pct: u8,
    /// Wakes preceded by an owner `PATCH`, percent.
    pub owner_patch_pct: u8,
    /// Wakes that cross the safe-zone boundary, percent.
    pub cross_pct: u8,
    /// Number of storms (inclusive range).
    pub storms: (usize, usize),
    /// Storm length in wakes (inclusive range).
    pub storm_len: (usize, usize),
    /// Per-request proxy faults outside storms.
    pub faults: UplinkFaults,
}

/// What the GNSS reports during a wake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gnss {
    /// A good fix `north_m` metres north of [`HOME`], stamped with the wall
    /// clock.
    Fix {
        /// Metres north of [`HOME`].
        north_m: i32,
    },
    /// A good position stamped [`FUTURE_FIX_BASE`]` + wake` (the backend
    /// rejects it as malformed).
    Malformed {
        /// Metres north of [`HOME`].
        north_m: i32,
    },
    /// No fix before the timeout.
    NoFix,
}

impl fmt::Display for Gnss {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fix { north_m } => write!(f, "fix:{north_m}"),
            Self::Malformed { north_m } => write!(f, "future:{north_m}"),
            Self::NoFix => f.write_str("nofix"),
        }
    }
}

/// Which partition a power cut hits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlashTarget {
    /// The telemetry queue (`TelemetryQueue` push and pops).
    Queue,
    /// The configuration store (`ConfigStore::save`).
    Config,
}

/// A power cut during the `op_index`-th mutating flash operation of the
/// wake on `target`, torn as `tear`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlashCut {
    /// Partition.
    pub target: FlashTarget,
    /// 1-based mutating operation (write or erase) that fails.
    pub op_index: u32,
    /// How much of that operation reaches the cells.
    pub tear: Tear,
}

impl fmt::Display for FlashCut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let target = match self.target {
            FlashTarget::Queue => "queue",
            FlashTarget::Config => "config",
        };
        write!(f, "{target}@{}:{:?}", self.op_index, self.tear)
    }
}

/// A field value of a configuration patch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchValue {
    /// `tracking_mode`.
    Mode(&'static str),
    /// An integer field.
    Int(u32),
}

/// A `PATCH /api/v1/devices/:id/config` body. Interdependent fields
/// (intervals; GNSS timeouts) are always patched together and consistent,
/// so every patch is valid whatever the current configuration is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigPatch {
    /// Fields in body order.
    pub fields: Vec<(&'static str, PatchValue)>,
}

impl ConfigPatch {
    /// The JSON body.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut object = Map::new();
        for (name, value) in &self.fields {
            let value = match value {
                PatchValue::Mode(mode) => Value::from(*mode),
                PatchValue::Int(number) => Value::from(*number),
            };
            object.insert((*name).to_owned(), value);
        }
        Value::Object(object)
    }
}

impl fmt::Display for ConfigPatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, (name, value)) in self.fields.iter().enumerate() {
            if index > 0 {
                f.write_str(",")?;
            }
            match value {
                PatchValue::Mode(mode) => write!(f, "{name}={mode}")?,
                PatchValue::Int(number) => write!(f, "{name}={number}")?,
            }
        }
        Ok(())
    }
}

/// A configuration patch that ran against the backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchEvent {
    /// Wake during (or before) which it ran.
    pub wake: usize,
    /// `owner-before-wake`, or `before-forward:seq=<n>:batch=<k>` when the
    /// proxy ran it right before forwarding the `k`-th request of the wake.
    pub trigger: String,
    /// `config_version` the backend answered.
    pub version: u32,
    /// The body.
    pub patch: ConfigPatch,
}

/// A random, always-valid configuration patch. `max_batches_per_wake` goes
/// down to `1`, where a malformed fix leaves no counted request to isolate
/// it with.
pub fn random_patch(rng: &mut Rng) -> ConfigPatch {
    let mut fields = Vec::new();
    let mut groups = [false; 5];
    for group in &mut groups {
        *group = rng.gen_bool_pct(45);
    }
    if groups.iter().all(|included| !included) {
        groups[0] = true;
    }
    let [mode, intervals, radius, gnss, batches] = groups;
    if mode {
        let value = rng
            .choose(&["normal", "live", "eco"])
            .copied()
            .unwrap_or("normal");
        fields.push(("tracking_mode", PatchValue::Mode(value)));
    }
    if intervals {
        let live = rng.choose(&[15, 30, 60, 120]).copied().unwrap_or(30);
        let normal = rng.gen_range_u32(live.max(60)..=600);
        let eco = rng.gen_range_u32(normal.max(300)..=1800);
        let stationary = rng.gen_range_u32(normal..=3600);
        fields.push(("live_interval_s", PatchValue::Int(live)));
        fields.push(("normal_interval_s", PatchValue::Int(normal)));
        fields.push(("eco_interval_s", PatchValue::Int(eco)));
        fields.push(("stationary_max_interval_s", PatchValue::Int(stationary)));
    }
    if radius {
        let value = rng.choose(&[5, 10, 25, 50, 100]).copied().unwrap_or(25);
        fields.push(("stationary_radius_m", PatchValue::Int(value)));
    }
    if gnss {
        let warm = rng.gen_range_u32(10..=90);
        let cold = rng.gen_range_u32(warm..=180);
        fields.push(("gnss_timeout_warm_s", PatchValue::Int(warm)));
        fields.push(("gnss_timeout_cold_s", PatchValue::Int(cold)));
    }
    if batches {
        fields.push((
            "max_batches_per_wake",
            PatchValue::Int(rng.gen_range_u32(1..=6)),
        ));
    }
    ConfigPatch { fields }
}

/// One wake of the schedule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WakePlan {
    /// 1-based wake number.
    pub wake: usize,
    /// Battery level the PMU reports.
    pub battery_pct: u8,
    /// External power present.
    pub charging: bool,
    /// What the GNSS reports.
    pub gnss: Gnss,
    /// LTE coverage (otherwise registration never completes).
    pub coverage: bool,
    /// Every batch request of the wake is answered with this status by the
    /// proxy (a `5xx`/`429` storm).
    pub storm: Option<u16>,
    /// Per-request proxy faults (outside storms).
    pub faults: UplinkFaults,
    /// A flash power cut.
    pub cut: Option<FlashCut>,
    /// An owner `PATCH` right before the wake.
    pub owner_patch: Option<ConfigPatch>,
}

impl WakePlan {
    /// A fault-free wake at home on the charger: the recovery tail.
    #[must_use]
    pub const fn recovery(wake: usize) -> Self {
        Self {
            wake,
            battery_pct: 90,
            charging: true,
            gnss: Gnss::Fix { north_m: 0 },
            coverage: true,
            storm: None,
            faults: UplinkFaults::NONE,
            cut: None,
            owner_patch: None,
        }
    }
}

/// The fault phase of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schedule {
    /// Profile.
    pub profile: Profile,
    /// Telemetry partition, 4 KiB sectors.
    pub queue_sectors: usize,
    /// Fill the queue almost to capacity before the first wake.
    pub backlog: bool,
    /// One plan per wake.
    pub plans: Vec<WakePlan>,
}

/// Battery trajectory: drains 1-5 % per wake with chatter around the
/// 20 % and 10 % thresholds, charges from <= 5 % (and sometimes earlier)
/// back above 25 %.
struct BatteryWalk {
    pct: u8,
    charging: bool,
    target: u8,
}

impl BatteryWalk {
    fn step(&mut self, rng: &mut Rng) -> (u8, bool) {
        if self.charging {
            let gain = u8::try_from(rng.gen_range_u32(4..=12)).unwrap_or(4);
            self.pct = self.pct.saturating_add(gain).min(100);
            if self.pct >= self.target {
                self.charging = false;
            }
        } else if (9..=22).contains(&self.pct) && rng.gen_bool_pct(35) {
            // Fuel-gauge chatter around the thresholds.
            let delta = u8::try_from(rng.gen_range_u32(1..=3)).unwrap_or(1);
            self.pct = if rng.gen_bool_pct(50) {
                self.pct.saturating_add(delta).min(100)
            } else {
                self.pct.saturating_sub(delta).max(1)
            };
        } else {
            let drain = u8::try_from(rng.gen_range_u32(1..=5)).unwrap_or(1);
            self.pct = self.pct.saturating_sub(drain).max(1);
            if self.pct <= 5 || (self.pct <= 30 && rng.gen_bool_pct(4)) {
                self.charging = true;
                self.target = u8::try_from(rng.gen_range_u32(26..=100)).unwrap_or(60);
            }
        }
        (self.pct, self.charging)
    }
}

fn position(rng: &mut Rng, inside: bool) -> i32 {
    if inside {
        rng.gen_range_i32(0..=INSIDE_MAX_M)
    } else {
        rng.gen_range_i32(OUTSIDE_MIN_M..=OUTSIDE_MAX_M)
    }
}

/// Positions (metres north of [`HOME`], all inside) of `count` backlog
/// fixes.
#[must_use]
pub fn backlog_positions(seed: u64, count: usize) -> Vec<i32> {
    let mut rng = Rng::derive(seed, stream::BACKLOG, 0);
    (0..count).map(|_| position(&mut rng, true)).collect()
}

/// The fault-phase schedule of `(seed, profile, wakes)`.
#[must_use]
pub fn generate(seed: u64, profile: Profile, wakes: usize) -> Schedule {
    let knobs = profile.knobs();
    let mut rng = Rng::derive(seed, stream::SCHEDULE, 0);

    // Storm windows (wake indexes, 0-based), possibly overlapping.
    let mut storm_at: Vec<Option<u16>> = vec![None; wakes];
    let storms = rng.gen_range_usize(knobs.storms.0..=knobs.storms.1);
    for _ in 0..storms {
        if wakes == 0 || knobs.storm_len.1 == 0 {
            break;
        }
        let len = rng.gen_range_usize(knobs.storm_len.0..=knobs.storm_len.1);
        let start = rng.gen_range_usize(0..=wakes.saturating_sub(1));
        let status = rng
            .choose(&[500_u16, 502, 503, 429])
            .copied()
            .unwrap_or(503);
        for slot in storm_at.iter_mut().skip(start).take(len) {
            *slot = Some(status);
        }
    }
    let initial_outage = rng.gen_range_usize(knobs.initial_outage.0..=knobs.initial_outage.1);

    let mut battery = BatteryWalk {
        pct: u8::try_from(rng.gen_range_u32(40..=100)).unwrap_or(80),
        charging: false,
        target: 100,
    };
    let mut inside = true;
    let mut plans = Vec::with_capacity(wakes);
    for (index, storm) in storm_at.into_iter().enumerate() {
        let wake = index + 1;
        let (battery_pct, charging) = battery.step(&mut rng);
        if rng.gen_bool_pct(knobs.cross_pct) {
            inside = !inside;
        }
        let north_m = position(&mut rng, inside);
        let in_initial_outage = index < initial_outage;
        let gnss = if in_initial_outage {
            Gnss::Fix { north_m }
        } else if rng.gen_bool_pct(knobs.no_fix_pct) {
            Gnss::NoFix
        } else if rng.gen_bool_pct(knobs.malformed_pct) {
            Gnss::Malformed { north_m }
        } else {
            Gnss::Fix { north_m }
        };
        let coverage = !in_initial_outage && !rng.gen_bool_pct(knobs.outage_pct);
        let owner_patch = if rng.gen_bool_pct(knobs.owner_patch_pct) {
            Some(random_patch(&mut rng))
        } else {
            None
        };
        let tear = rng
            .choose(&[Tear::Before, Tear::Midway, Tear::After])
            .copied()
            .unwrap_or(Tear::Midway);
        let cut = if rng.gen_bool_pct(knobs.queue_cut_pct) {
            Some(FlashCut {
                target: FlashTarget::Queue,
                op_index: rng.gen_range_u32(1..=6),
                tear,
            })
        } else if (owner_patch.is_some() && rng.gen_bool_pct(knobs.config_cut_pct))
            || rng.gen_bool_pct(knobs.config_cut_pct / 8)
        {
            Some(FlashCut {
                target: FlashTarget::Config,
                op_index: rng.gen_range_u32(1..=2),
                tear,
            })
        } else {
            None
        };
        plans.push(WakePlan {
            wake,
            battery_pct,
            charging,
            gnss,
            coverage,
            storm,
            faults: knobs.faults,
            cut,
            owner_patch,
        });
    }
    Schedule {
        profile,
        queue_sectors: knobs.queue_sectors,
        backlog: knobs.backlog,
        plans,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn schedules_are_deterministic_and_seed_dependent() {
        let a = generate(0x5eed, Profile::Mix, 50);
        assert_eq!(a, generate(0x5eed, Profile::Mix, 50));
        assert_ne!(a, generate(0x5eee, Profile::Mix, 50));
        assert_eq!(a.plans.len(), 50);
    }

    #[test]
    fn positions_stay_clear_of_the_boundary() {
        for profile in Profile::ALL {
            for seed in 0..20 {
                for plan in generate(seed, profile, 60).plans {
                    if let Gnss::Fix { north_m } | Gnss::Malformed { north_m } = plan.gnss {
                        assert!(
                            (0..=INSIDE_MAX_M).contains(&north_m)
                                || (OUTSIDE_MIN_M..=OUTSIDE_MAX_M).contains(&north_m)
                        );
                    }
                    assert!((1..=100).contains(&plan.battery_pct));
                }
            }
        }
    }

    #[test]
    fn battery_walk_crosses_every_threshold() {
        let mut seen_low = false;
        let mut seen_critical = false;
        let mut seen_recovery = false;
        for seed in 0..10 {
            let plans = generate(seed, Profile::Mix, 60).plans;
            let levels: Vec<u8> = plans.iter().map(|plan| plan.battery_pct).collect();
            seen_low |= levels.iter().any(|pct| (11..=20).contains(pct));
            seen_critical |= levels.iter().any(|pct| *pct <= 10);
            seen_recovery |= levels.windows(2).any(|w| w[0] < 25 && w[1] >= 25);
        }
        assert!(seen_low && seen_critical && seen_recovery);
    }

    #[test]
    fn patches_are_always_valid() {
        let mut rng = Rng::new(3);
        let mut batch_limits = BTreeSet::new();
        for _ in 0..500 {
            let patch = random_patch(&mut rng);
            assert!(!patch.fields.is_empty());
            let get = |name: &str| {
                patch.fields.iter().find_map(|(key, value)| match value {
                    PatchValue::Int(number) if *key == name => Some(*number),
                    _ => None,
                })
            };
            if let (Some(live), Some(normal), Some(eco), Some(stationary)) = (
                get("live_interval_s"),
                get("normal_interval_s"),
                get("eco_interval_s"),
                get("stationary_max_interval_s"),
            ) {
                assert!(live <= normal && normal <= eco && normal <= stationary);
                assert!((15..=300).contains(&live) && (60..=3600).contains(&normal));
                assert!((300..=7200).contains(&eco) && (60..=7200).contains(&stationary));
            }
            if let (Some(warm), Some(cold)) =
                (get("gnss_timeout_warm_s"), get("gnss_timeout_cold_s"))
            {
                assert!(warm <= cold && (10..=300).contains(&warm) && cold <= 300);
            }
            if let Some(batches) = get("max_batches_per_wake") {
                batch_limits.insert(batches);
            }
        }
        assert!(batch_limits.into_iter().eq(1..=6));
    }

    #[test]
    fn profiles_round_trip_and_cover_seed_residues() {
        for profile in Profile::ALL {
            assert_eq!(Profile::parse(profile.name()), Some(profile));
        }
        let covered: Vec<Profile> = (0x5eed_0000_u64..0x5eed_0005)
            .map(Profile::for_seed)
            .collect();
        for profile in Profile::ALL {
            assert!(covered.contains(&profile));
        }
    }
}
