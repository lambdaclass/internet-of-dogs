//! `+CGNSINF` parser, quality gates and acquisition tests.

use std::string::{String, ToString};
use std::vec::Vec;

use embassy_futures::block_on;
use proptest::prelude::*;
use tracker_core::{Coordinates, UnixTime};

use super::*;
use crate::cellular::CellularConfig;
use crate::modem::{Modem, RecoveryLevel};
use crate::sim::{
    ENGINE_OFF_CGNSINF, Hang, NO_FIX_CGNSINF, SAMPLE_CGNSINF, SIM_TRANSCRIPT_CAPACITY, SimConfig,
    SimControl, SimModem, SimReply, SimUart, SimXtraFile,
};
use crate::state::StateKind;
use crate::timing;

fn line(body: &str) -> String {
    format!("+CGNSINF: {body}")
}

/// 2026-12-14T14:30:00Z.
const SAMPLE_TIME: u32 = 1_797_258_600;

// `+CGNSINF` bodies in the full, 21-field layout. The simulator answers with
// the 18 fields of a real SIM7080G, so the parser gets these directly.
const FULL_ENGINE_OFF: &str = "0,,,,,,,,,,,,,,,,,,,,";
const FULL_NO_FIX: &str = "1,0,19800106000050.000,,,,,,,,,,,,0,0,,,,,";
const FULL_FIX: &str =
    "1,1,20261214143000.000,-34.603700,-58.381600,25.500,4.500,90.0,1,,1.1,1.6,1.2,,12,9,,,38,,";

#[test]
fn parses_a_21_field_fix_exactly() {
    for body in [FULL_ENGINE_OFF, FULL_NO_FIX, FULL_FIX] {
        assert_eq!(field_count(body), 21, "{body}");
        assert_eq!(Layout::of(field_count(body)), Layout::Full);
    }
    let sample = parse_cgnsinf(&line(FULL_FIX)).unwrap();
    assert!(sample.running && sample.fix);
    assert_eq!(sample.utc, Some(UnixTime::from_secs(SAMPLE_TIME)));
    assert_eq!(
        sample.coordinates,
        Some(Coordinates::from_microdegrees(-34_603_700, -58_381_600).unwrap())
    );
    assert_eq!(sample.altitude_m, Some(25.5));
    assert_eq!(sample.speed_mps, Some(1.25), "4.5 km/h");
    assert_eq!(sample.course_deg, Some(90.0));
    assert_eq!(sample.fix_mode, Some(1));
    assert_eq!(sample.hdop, Some(1.1));
    assert_eq!(sample.pdop, Some(1.6));
    assert_eq!(sample.vdop, Some(1.2));
    assert_eq!(sample.satellites_in_view, Some(12));
    assert_eq!(sample.satellites_used, Some(9));
    assert_eq!(sample.hpa_m, None);
    assert_eq!(sample.accuracy_m(), Some(1.1 * HDOP_TO_METRES));

    let fix = sample.to_fix().unwrap();
    assert_eq!(fix.recorded_at(), UnixTime::from_secs(SAMPLE_TIME));
    assert_eq!(fix.altitude_m(), Some(25.5));
    assert_eq!(fix.speed_mps(), Some(1.25));
    assert_eq!(fix.accuracy_m(), Some(1.1 * HDOP_TO_METRES));
    assert_eq!(fix.battery(), None);
}

#[test]
fn coordinates_keep_every_digit() {
    let sample = parse_cgnsinf(&line(
        "1,1,20260101000000.000,-34.6037125,58.3816004,0,0,0,1,,1.0,1.0,1.0,,5,5,,,,,",
    ))
    .unwrap();
    let coordinates = sample.coordinates.unwrap();
    assert_eq!(
        coordinates.latitude().get(),
        -34_603_713,
        "rounded half away from zero"
    );
    assert_eq!(coordinates.longitude().get(), 58_381_600);
}

#[test]
fn hpa_takes_precedence_over_hdop() {
    let sample = parse_cgnsinf(&line(
        "1,1,20261214143000.000,1.0,2.0,3.0,0.0,0.0,1,,2.0,2.0,2.0,,8,6,,,40,3.7,5.0",
    ))
    .unwrap();
    assert_eq!(sample.hpa_m, Some(3.7));
    assert_eq!(sample.accuracy_m(), Some(3.7));
}

#[test]
fn no_fix_and_engine_off_are_not_errors() {
    let cold = parse_cgnsinf(&line(FULL_NO_FIX)).unwrap();
    assert!(cold.running && !cold.fix);
    assert_eq!(
        cold.utc, None,
        "the 1980 GPS epoch is dropped without a fix"
    );
    assert_eq!(cold.coordinates, None);
    assert_eq!(cold.to_fix(), Err(FixRejection::NoFix));

    let off = parse_cgnsinf(&line(FULL_ENGINE_OFF)).unwrap();
    assert!(!off.running);
    assert_eq!(off.to_fix(), Err(FixRejection::NotRunning));
}

#[test]
fn utc_validation() {
    let with_time = |utc: &str| {
        parse_cgnsinf(&line(&format!("1,1,{utc},1.0,2.0,,,,1,,1.0,,,,5,5,,,,,")))
            .map(|sample| sample.utc)
    };
    assert_eq!(
        with_time("20280229235959.999"),
        Ok(Some(UnixTime::from_secs(1_835_481_599))),
        "leap day, fraction truncated"
    );
    assert_eq!(
        with_time("20260101000000"),
        Ok(Some(UnixTime::from_secs(MIN_VALID_UNIX_TIME)))
    );
    for bad in [
        "20270229000000.000",
        "20261301000000.000",
        "20261232000000.000",
        "20261214240000.000",
        "20261214236000.000",
        "20261214235960.000",
        "2026121414300.000",
        "202612141430000.000",
        "2026121414300a.000",
        "20261214143000.0x0",
    ] {
        assert_eq!(with_time(bad), Err(GnssParseError::InvalidUtc), "{bad}");
    }
    for junk in [
        "19800106000050.000",
        "20251231235959.000",
        "19700101000000.000",
    ] {
        assert_eq!(
            with_time(junk),
            Err(GnssParseError::ImplausibleUtc),
            "{junk}"
        );
    }
}

#[test]
fn malformed_lines_are_rejected() {
    assert_eq!(
        parse_cgnsinf("+CGNSPWR: 1"),
        Err(GnssParseError::MissingPrefix)
    );
    assert_eq!(
        parse_cgnsinf("+CGNSINF: 1,1,20261214143000.000"),
        Err(GnssParseError::TooFewFields(3))
    );
    let cases = [
        (
            "1,1,20261214143000.000,91.0,0.0,,,,1,,1.0,,,,5,5",
            GnssParseError::InvalidCoordinates(tracker_core::FixError::LatitudeOutOfRange),
        ),
        (
            "1,1,20261214143000.000,0.0,-180.5,,,,1,,1.0,,,,5,5",
            GnssParseError::InvalidCoordinates(tracker_core::FixError::LongitudeOutOfRange),
        ),
        (
            "1,1,20261214143000.000,abc,0.0,,,,1,,1.0,,,,5,5",
            GnssParseError::InvalidField("latitude"),
        ),
        (
            "1,1,20261214143000.000,1.0,,,,,1,,1.0,,,,5,5",
            GnssParseError::InvalidField("longitude"),
        ),
        (
            "1,1,20261214143000.000,,1.0,,,,1,,1.0,,,,5,5",
            GnssParseError::InvalidField("latitude"),
        ),
        (
            "1,2,20261214143000.000,1.0,1.0,,,,1,,1.0,,,,5,5",
            GnssParseError::InvalidField("fix status"),
        ),
        (
            "x,1,20261214143000.000,1.0,1.0,,,,1,,1.0,,,,5,5",
            GnssParseError::InvalidField("run status"),
        ),
        (
            "1,1,20261214143000.000,1.0,1.0,,-3.0,,1,,1.0,,,,5,5",
            GnssParseError::InvalidField("speed"),
        ),
        (
            "1,1,20261214143000.000,1.0,1.0,,,,1,,-1.0,,,,5,5",
            GnssParseError::InvalidField("HDOP"),
        ),
        (
            "1,1,20261214143000.000,1.0,1.0,,,,1,,1.0,,,,5,300",
            GnssParseError::InvalidField("satellites used"),
        ),
        (
            "1,1,20261214143000.000,1.0,1.0,1e3,,,1,,1.0,,,,5,5",
            GnssParseError::InvalidField("altitude"),
        ),
    ];
    for (body, expected) in cases {
        assert_eq!(parse_cgnsinf(&line(body)), Err(expected), "{body}");
    }
}

#[test]
fn quality_gates() {
    let good = parse_cgnsinf(&line(SAMPLE_CGNSINF)).unwrap();
    let criteria = GnssCriteria::DEFAULT;
    assert!(criteria.evaluate(&good).is_ok());

    let poor_hdop = GnssSample {
        hdop: Some(3.6),
        ..good
    };
    assert_eq!(criteria.evaluate(&poor_hdop), Err(FixRejection::PoorHdop));

    let poor_accuracy = GnssSample {
        hpa_m: Some(50.1),
        ..good
    };
    assert_eq!(
        criteria.evaluate(&poor_accuracy),
        Err(FixRejection::PoorAccuracy)
    );

    // The ceilings themselves pass: HDOP 3.5 and 50 m.
    let at_the_ceilings = GnssSample {
        hdop: Some(3.5),
        hpa_m: Some(50.0),
        ..good
    };
    assert!(criteria.evaluate(&at_the_ceilings).is_ok());

    let few_satellites = GnssSample {
        satellites_used: Some(3),
        ..good
    };
    assert_eq!(
        criteria.evaluate(&few_satellites),
        Err(FixRejection::TooFewSatellites)
    );

    let no_accuracy = GnssSample {
        hdop: None,
        hpa_m: None,
        ..good
    };
    assert_eq!(
        criteria.evaluate(&no_accuracy),
        Err(FixRejection::NoAccuracy)
    );

    let unreported_gates = GnssSample {
        hdop: None,
        hpa_m: Some(5.0),
        satellites_used: None,
        ..good
    };
    assert!(criteria.evaluate(&unreported_gates).is_ok());

    let no_time = GnssSample { utc: None, ..good };
    assert_eq!(criteria.evaluate(&no_time), Err(FixRejection::MissingTime));
}

// ---------------------------------------------------------------------------
// Both layouts: the compact 18-field line of a real SIM7080G and the full
// 21-field one.
// ---------------------------------------------------------------------------

// `+CGNSINF` bodies from the outdoor run of a real SIM7080G (`SIMCOM_SIM7080`,
// `Revision:1951B17SIM7080`) on 2026-12-18, `docs/hardware-modem-diagnostic.md`,
// verbatim except for the position: the capture's redacted coordinates are
// replaced by the synthetic sample point. `-38.419999,-63.580000` is the
// engine's own coarse default before it knows where it is.
const REAL_ENGINE_OFF: &str = "0,,,,,,,,,,,,,,,,,";
const REAL_PRE_FIX: &str = "1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004447.8,6000.0";
const REAL_SEARCHING: &str =
    "1,,20261218140844.000,-34.603700,-58.381600,40.616,0.00,,1,,8.4,12.0,8.6,,4,,234.1,280.1";
const REAL_FIX_28S: &str =
    "1,1,20261218140846.000,-34.603700,-58.381600,12.701,0.00,-5.4,0,,1.9,2.2,1.0,,6,,35.8,43.4";
const REAL_FIX_30S: &str =
    "1,1,20261218140848.000,-34.603700,-58.381600,22.054,0.00,-5.4,0,,1.9,2.2,1.0,,6,,22.3,26.9";
const REAL_FIX_32S: &str =
    "1,1,20261218140850.000,-34.603700,-58.381600,21.543,0.00,-5.4,0,,1.9,2.2,1.0,,6,,15.9,19.3";

/// 2026-12-18T14:08:46Z, the first real fix (`REAL_FIX_28S`).
const REAL_FIX_TIME: u32 = 1_797_602_926;

fn sample_point() -> Coordinates {
    Coordinates::from_microdegrees(-34_603_700, -58_381_600).unwrap()
}

fn field_count(body: &str) -> usize {
    body.split(',').count()
}

#[test]
fn real_sim7080g_lines_use_the_18_field_layout() {
    for body in [
        REAL_ENGINE_OFF,
        REAL_PRE_FIX,
        REAL_SEARCHING,
        REAL_FIX_28S,
        REAL_FIX_30S,
        REAL_FIX_32S,
    ] {
        assert_eq!(field_count(body), 18, "{body}");
        assert_eq!(Layout::of(field_count(body)), Layout::Compact);
        let sample = parse_cgnsinf(&line(body)).unwrap();
        assert_eq!(sample.satellites_used, None, "field 15 is reserved: {body}");
    }
}

#[test]
fn real_sim7080g_before_the_fix() {
    let off = parse_cgnsinf(&line(REAL_ENGINE_OFF)).unwrap();
    assert!(!off.running && !off.fix);
    assert_eq!(off.hpa_m, None);
    assert_eq!(off.to_fix(), Err(FixRejection::NotRunning));

    let pre_fix = parse_cgnsinf(&line(REAL_PRE_FIX)).unwrap();
    assert!(pre_fix.running && !pre_fix.fix);
    assert_eq!(pre_fix.utc, None);
    assert_eq!(
        pre_fix.coordinates,
        Some(Coordinates::from_microdegrees(-38_419_999, -63_580_000).unwrap()),
        "the engine's coarse default"
    );
    assert_eq!(pre_fix.hdop, Some(0.1));
    assert_eq!(pre_fix.fix_mode, Some(1));
    assert_eq!(
        pre_fix.hpa_m,
        Some(1_004_447.8),
        "7 integer digits, within the parser's 9"
    );
    assert_eq!(pre_fix.satellites_in_view, None);
    assert_eq!(pre_fix.to_fix(), Err(FixRejection::NoFix));
    assert_eq!(
        GnssCriteria::DEFAULT.evaluate(&pre_fix),
        Err(FixRejection::NoFix)
    );

    let searching = parse_cgnsinf(&line(REAL_SEARCHING)).unwrap();
    assert!(searching.running && !searching.fix);
    assert_eq!(
        searching.utc,
        Some(UnixTime::from_secs(REAL_FIX_TIME - 2)),
        "UTC locked before the fix"
    );
    assert_eq!(searching.satellites_in_view, Some(4));
    assert_eq!(searching.satellites_used, None);
    assert_eq!(searching.hdop, Some(8.4));
    assert_eq!(searching.hpa_m, Some(234.1));
    assert_eq!(searching.course_deg, None);
    assert_eq!(searching.to_fix(), Err(FixRejection::NoFix));
}

#[test]
fn real_sim7080g_first_fix_is_judged_on_its_hpa() {
    let first = parse_cgnsinf(&line(REAL_FIX_28S)).unwrap();
    assert!(first.running && first.fix);
    assert_eq!(first.utc, Some(UnixTime::from_secs(REAL_FIX_TIME)));
    assert_eq!(first.coordinates, Some(sample_point()));
    assert_eq!(first.altitude_m, Some(12.701));
    assert_eq!(first.speed_mps, Some(0.0));
    assert_eq!(first.course_deg, Some(-5.4), "negative course");
    assert_eq!(first.fix_mode, Some(0), "0 with a fix on 1951B17SIM7080");
    assert_eq!(first.hdop, Some(1.9));
    assert_eq!(first.pdop, Some(2.2));
    assert_eq!(first.vdop, Some(1.0));
    assert_eq!(first.satellites_in_view, Some(6));
    assert_eq!(first.satellites_used, None);
    assert_eq!(first.hpa_m, Some(35.8));
    assert_eq!(first.accuracy_m(), Some(35.8));
    let fix = GnssCriteria::DEFAULT.evaluate(&first).unwrap();
    assert_eq!(
        fix.accuracy_m(),
        Some(35.8),
        "within 50 m, and HPA, not HDOP * 5 = 9.5 m"
    );

    // A 25 m ceiling rejects it on its HPA...
    let strict = GnssCriteria {
        max_accuracy_m: 25.0,
        ..GnssCriteria::DEFAULT
    };
    assert_eq!(
        strict.evaluate(&first),
        Err(FixRejection::PoorAccuracy),
        "35.8 m > 25 m"
    );
    // ...but without HPA (the parser before the 18-field layout was known),
    // the HDOP fallback claims 9.5 m and the cold-start jump gets through.
    let hdop_only = GnssSample {
        hpa_m: None,
        ..first
    };
    assert_eq!(hdop_only.accuracy_m(), Some(1.9 * HDOP_TO_METRES));
    assert!(strict.evaluate(&hdop_only).is_ok());
}

#[test]
fn real_sim7080g_converged_fixes_are_accepted_with_their_hpa() {
    for (body, offset, hpa) in [(REAL_FIX_30S, 2, 22.3), (REAL_FIX_32S, 4, 15.9)] {
        let sample = parse_cgnsinf(&line(body)).unwrap();
        assert_eq!(sample.hpa_m, Some(hpa), "{body}");
        let fix = GnssCriteria::DEFAULT.evaluate(&sample).unwrap();
        assert_eq!(
            fix.recorded_at(),
            UnixTime::from_secs(REAL_FIX_TIME + offset)
        );
        assert_eq!(fix.coordinates(), sample_point());
        assert_eq!(fix.accuracy_m(), Some(hpa), "HPA, not HDOP * 5 = 9.5 m");
        assert_eq!(fix.speed_mps(), Some(0.0));
    }
}

#[test]
fn acquisition_on_the_real_sim7080g_sequence() {
    static REPORTS: [&str; 6] = [
        REAL_ENGINE_OFF,
        REAL_PRE_FIX,
        REAL_SEARCHING,
        REAL_FIX_28S,
        REAL_FIX_30S,
        REAL_FIX_32S,
    ];
    // Four polls end on the first fix (35.8 m): the streak is 1 of 2, and
    // the last rejection is the searching sample before it.
    let sim = SimModem::new(SimConfig {
        gnss_reports: &REPORTS,
        ..SimConfig::DEFAULT
    });
    let mut gnss = block_on(idle(&sim).start_gnss()).unwrap();
    assert_eq!(
        block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 4_000)),
        Err(ModemError::NoFix {
            last_rejection: Some(FixRejection::NoFix)
        })
    );

    // Five polls: 35.8 m and 22.3 m complete the streak on the last poll,
    // so the more accurate of the two comes back without a settle poll.
    let sim = SimModem::new(SimConfig {
        gnss_reports: &REPORTS,
        ..SimConfig::DEFAULT
    });
    let mut gnss = block_on(idle(&sim).start_gnss()).unwrap();
    let fix = block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 5_000)).unwrap();
    assert_eq!(fix.recorded_at(), UnixTime::from_secs(REAL_FIX_TIME + 2));
    assert_eq!(fix.accuracy_m(), Some(22.3));

    // Ten polls: engine off, no fix twice, the 35.8 m / 22.3 m streak, then
    // the settle window brings 15.9 m (repeated by the sim to its end).
    let sim = SimModem::new(SimConfig {
        gnss_reports: &REPORTS,
        ..SimConfig::DEFAULT
    });
    let mut gnss = block_on(idle(&sim).start_gnss()).unwrap();
    let fix = block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 10_000)).unwrap();
    assert_eq!(fix.recorded_at(), UnixTime::from_secs(REAL_FIX_TIME + 4));
    assert_eq!(fix.accuracy_m(), Some(15.9));
    assert_eq!(fix.coordinates(), sample_point());
}

// `+CGNSINF` fixes from the terrace run of the same SIM7080G (Run 5 in
// `research/hardware-research.md` §5, 2026-12-18), after `AT+CGNSCOLD`: the
// first fix and its 5 confirming samples, 2 s apart. The capture is not in
// the repository; the satellites in view (4), HDOP (2.8) and HPA (46.0, 41.2,
// 37.4, 34.7, 32.5, 30.9 m) are the run's recorded values, in the 18-field
// layout of `REAL_FIX_28S`. The UTC times are placeholders 2 s apart, the
// position is the synthetic sample point, and the fields the run did not
// record (altitude, course, PDOP, VDOP, VPA) are left empty.
static RUN5_FIXES: [&str; 6] = [
    "1,1,20261218205024.000,-34.603700,-58.381600,,0.00,,0,,2.8,,,,4,,46.0,",
    "1,1,20261218205026.000,-34.603700,-58.381600,,0.00,,0,,2.8,,,,4,,41.2,",
    "1,1,20261218205028.000,-34.603700,-58.381600,,0.00,,0,,2.8,,,,4,,37.4,",
    "1,1,20261218205030.000,-34.603700,-58.381600,,0.00,,0,,2.8,,,,4,,34.7,",
    "1,1,20261218205032.000,-34.603700,-58.381600,,0.00,,0,,2.8,,,,4,,32.5,",
    "1,1,20261218205034.000,-34.603700,-58.381600,,0.00,,0,,2.8,,,,4,,30.9,",
];

/// The recorded Run 5 HPAs, metres, in order.
const RUN5_HPA: [f32; 6] = [46.0, 41.2, 37.4, 34.7, 32.5, 30.9];

/// 2026-12-18T20:50:24Z, the (placeholder) time of the first Run 5 fix.
const RUN5_FIRST_FIX_TIME: u32 = 1_797_627_024;

/// The gates before they were widened for 4-satellite geometry.
const OLD_GATES: GnssCriteria = GnssCriteria {
    max_hdop: 2.5,
    max_accuracy_m: 25.0,
    ..GnssCriteria::DEFAULT
};

#[test]
fn run5_four_satellite_fixes_pass_the_default_gates() {
    assert_eq!(
        GnssCriteria::DEFAULT,
        GnssCriteria {
            max_hdop: 3.5,
            max_accuracy_m: 50.0,
            min_satellites_used: 4,
            min_consecutive_fixes: 2,
            poll_interval_ms: 1_000,
            target_accuracy_m: 12.0,
            settle_polls: 5,
        }
    );
    for (offset, (body, hpa)) in (0_u32..).step_by(2).zip(RUN5_FIXES.iter().zip(RUN5_HPA)) {
        assert_eq!(field_count(body), 18, "{body}");
        let sample = parse_cgnsinf(&line(body)).unwrap();
        assert!(sample.running && sample.fix, "{body}");
        assert_eq!(sample.satellites_in_view, Some(4), "{body}");
        assert_eq!(sample.satellites_used, None, "{body}");
        assert_eq!(sample.hdop, Some(2.8), "{body}");
        assert_eq!(sample.hpa_m, Some(hpa), "{body}");

        let fix = GnssCriteria::DEFAULT.evaluate(&sample).unwrap();
        assert_eq!(fix.accuracy_m(), Some(hpa), "{body}");
        assert_eq!(
            fix.recorded_at(),
            UnixTime::from_secs(RUN5_FIRST_FIX_TIME + offset)
        );
        assert_eq!(fix.coordinates(), sample_point());

        // The old gates rejected every one: HDOP 2.8 > 2.5, and, with HDOP
        // let through, HPA > 25 m.
        assert_eq!(OLD_GATES.evaluate(&sample), Err(FixRejection::PoorHdop));
        let old_accuracy_gate = GnssCriteria {
            max_hdop: 3.5,
            ..OLD_GATES
        };
        assert_eq!(
            old_accuracy_gate.evaluate(&sample),
            Err(FixRejection::PoorAccuracy),
            "{body}"
        );
    }
}

#[test]
fn acquisition_on_the_run5_sequence_settles_to_30_9_m() {
    // 46.0 m and 41.2 m complete the streak; 41.2 m misses the 12 m target,
    // so 5 settle polls follow: 37.4, 34.7, 32.5 and 30.9 m, then 30.9 m
    // again (the sim repeats its last report). The most accurate wins.
    let (result, polls) = acquire(&RUN5_FIXES, &GnssCriteria::DEFAULT, 30_000);
    assert_eq!(polls, 7, "a 2-fix streak, then 5 settle polls");
    let fix = result.unwrap();
    assert_eq!(fix.accuracy_m(), Some(30.9));
    assert_eq!(
        fix.recorded_at(),
        UnixTime::from_secs(RUN5_FIRST_FIX_TIME + 10)
    );
    assert_eq!(fix.coordinates(), sample_point());

    // The same 7 polls with the timeout the wake cycle uses for a cold start
    // (90 s) or a warm one (75 s): the settle window, not the timeout, ends
    // the acquisition.
    for timeout_ms in [75_000, 90_000] {
        let (result, polls) = acquire(&RUN5_FIXES, &GnssCriteria::DEFAULT, timeout_ms);
        assert_eq!(polls, 7, "{timeout_ms}");
        assert_eq!(result.unwrap().accuracy_m(), Some(30.9), "{timeout_ms}");
    }

    // The old gates found no fix in the whole window.
    let (result, polls) = acquire(&RUN5_FIXES, &OLD_GATES, 30_000);
    assert_eq!(polls, 30);
    assert_eq!(
        result,
        Err(ModemError::NoFix {
            last_rejection: Some(FixRejection::PoorHdop)
        })
    );
}

#[test]
fn satellites_in_view_stand_in_for_satellites_used() {
    let criteria = GnssCriteria::DEFAULT;
    let three_in_view = "1,1,20261218140850.000,-34.603700,-58.381600,21.543,0.00,-5.4,0,,1.5,2.2,1.0,,3,,12.0,14.0";
    let sample = parse_cgnsinf(&line(three_in_view)).unwrap();
    assert_eq!(sample.satellites_in_view, Some(3));
    assert_eq!(sample.satellites_used, None);
    assert_eq!(sample.hpa_m, Some(12.0));
    assert_eq!(sample.hdop, Some(1.5));
    assert_eq!(
        criteria.evaluate(&sample),
        Err(FixRejection::TooFewSatellites),
        "fewer than 4 in view means fewer than 4 used"
    );
    let four_in_view = GnssSample {
        satellites_in_view: Some(4),
        ..sample
    };
    assert!(criteria.evaluate(&four_in_view).is_ok());

    // A full-layout line with field 15 empty falls back the same way.
    let full_without_used = parse_cgnsinf(&line(
        "1,1,20261214143000.000,1.0,2.0,3.0,0.0,0.0,1,,1.0,1.0,1.0,,3,,,,40,3.7,5.0",
    ))
    .unwrap();
    assert_eq!(full_without_used.satellites_used, None);
    assert_eq!(
        criteria.evaluate(&full_without_used),
        Err(FixRejection::TooFewSatellites)
    );

    // Satellites used, when reported, decide on their own.
    let used_reported = GnssSample {
        satellites_in_view: Some(3),
        satellites_used: Some(4),
        ..sample
    };
    assert!(criteria.evaluate(&used_reported).is_ok());
    let neither = GnssSample {
        satellites_in_view: None,
        satellites_used: None,
        ..sample
    };
    assert!(criteria.evaluate(&neither).is_ok(), "gate skipped");
}

#[test]
fn both_layouts_side_by_side() {
    let compact = parse_cgnsinf(&line(REAL_FIX_32S)).unwrap();
    let full = parse_cgnsinf(&line(
        "1,1,20261218140850.000,-34.603700,-58.381600,21.543,0.00,-5.4,0,,1.9,2.2,1.0,,6,5,1,,38,15.9,19.3",
    ))
    .unwrap();
    assert_eq!(compact.hpa_m, Some(15.9));
    assert_eq!(full.hpa_m, Some(15.9));
    assert_eq!(compact.satellites_used, None);
    assert_eq!(full.satellites_used, Some(5));
    assert_eq!(
        GnssSample {
            satellites_used: None,
            ..full
        },
        compact,
        "the rest is identical"
    );
    assert_eq!(
        GnssCriteria::DEFAULT.evaluate(&compact),
        GnssCriteria::DEFAULT.evaluate(&full)
    );
}

#[test]
fn the_field_count_decides_where_hpa_is() {
    const HEAD: &str = "1,1,20261214143000.000,1.0,2.0,3.0,0.0,0.0,1,,2.0,2.0,2.0,,8";
    // (fields after field 14, total count, satellites used, HPA)
    let cases: [(&str, usize, Option<u8>, Option<f32>); 7] = [
        (",6", 16, Some(6), None),
        // Field 16 would be HPA in the compact layout and a satellite
        // count in the full one: not trusted.
        (",6,7", 17, Some(6), None),
        // Compact: field 15 reserved, field 16 HPA.
        (",,7.5,9.0", 18, None, Some(7.5)),
        // A truncated full line: field 16 is GLONASS satellites, never HPA.
        (",6,7,,40", 19, Some(6), None),
        (",6,7,,40,3.7", 20, Some(6), Some(3.7)),
        (",6,7,,40,3.7,5.0", 21, Some(6), Some(3.7)),
        // Extra trailing fields are counted, then ignored.
        (",6,7,,40,3.7,5.0,x,1e9,,-1", 25, Some(6), Some(3.7)),
    ];
    for (tail, count, used, hpa) in cases {
        let body = format!("{HEAD}{tail}");
        assert_eq!(field_count(&body), count, "{body}");
        let sample = parse_cgnsinf(&line(&body)).unwrap();
        assert_eq!(sample.satellites_in_view, Some(8), "{body}");
        assert_eq!(sample.satellites_used, used, "{body}");
        assert_eq!(sample.hpa_m, hpa, "{body}");
        let expected = hpa.unwrap_or(2.0 * HDOP_TO_METRES);
        assert_eq!(sample.accuracy_m(), Some(expected), "{body}");
    }
}

#[test]
fn compact_reserved_field_15_is_not_validated() {
    let sample = parse_cgnsinf(&line(
        "1,1,20261218140850.000,-34.603700,-58.381600,21.543,0.00,-5.4,0,,1.9,2.2,1.0,,6,junk,15.9,19.3",
    ))
    .unwrap();
    assert_eq!(sample.satellites_used, None);
    assert_eq!(sample.hpa_m, Some(15.9));
}

#[test]
fn negative_or_malformed_hpa_is_rejected_in_both_layouts() {
    for body in [
        "1,1,20261218140850.000,-34.603700,-58.381600,21.543,0.00,-5.4,0,,1.9,2.2,1.0,,6,,-1.0,19.3",
        "1,1,20261218140850.000,-34.603700,-58.381600,21.543,0.00,-5.4,0,,1.9,2.2,1.0,,6,,abc,19.3",
        "1,1,20261214143000.000,1.0,2.0,3.0,0.0,0.0,1,,2.0,2.0,2.0,,8,6,7,,40,-1.0,5.0",
        "1,1,20261214143000.000,1.0,2.0,3.0,0.0,0.0,1,,2.0,2.0,2.0,,8,6,7,,40,1.0.0,5.0",
    ] {
        assert_eq!(
            parse_cgnsinf(&line(body)),
            Err(GnssParseError::InvalidField("HPA")),
            "{body}"
        );
    }
}

#[test]
fn hpa_ceiling_is_nine_integer_digits() {
    let pre_fix = |hpa: &str| {
        parse_cgnsinf(&line(&format!(
            "1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,{hpa},6000.0"
        )))
    };
    assert_eq!(
        pre_fix("999999999.99").map(|sample| sample.hpa_m),
        Ok(Some(999_999_999.99))
    );
    assert_eq!(
        pre_fix("1000000000.0"),
        Err(GnssParseError::InvalidField("HPA")),
        "10 integer digits: not a distance"
    );

    // During acquisition such a line is one rejected poll, not an abort.
    static REPORTS: [&str; 3] = [
        "1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1000000000.0,6000.0",
        REAL_FIX_30S,
        REAL_FIX_32S,
    ];
    let sim = SimModem::new(SimConfig {
        gnss_reports: &REPORTS,
        ..SimConfig::DEFAULT
    });
    let mut gnss = block_on(idle(&sim).start_gnss()).unwrap();
    let fix = block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 3_000)).unwrap();
    assert_eq!(fix.accuracy_m(), Some(15.9));
}

proptest! {
    #[test]
    fn parser_never_panics_on_arbitrary_text(text in ".{0,200}") {
        let _ = parse_cgnsinf(&text);
        let _ = parse_cgnsinf(&format!("+CGNSINF: {text}"));
    }

    #[test]
    fn parser_never_panics_on_field_soup(
        fields in proptest::collection::vec("[-+0-9.]{0,12}", 0..30),
    ) {
        let _ = parse_cgnsinf(&line(&fields.join(",")));
    }

    #[test]
    fn valid_reports_round_trip_exactly(
        lat in -90_000_000_i32..=90_000_000,
        lon in -180_000_000_i32..=180_000_000,
        secs in MIN_VALID_UNIX_TIME..=u32::MAX,
        speed_milli_kmh in 0_u32..=999_990,
        altitude_mm in -500_000_i32..=9_000_000,
        hdop_centi in 0_u16..=9_999,
        used in 0_u8..=40,
    ) {
        let civil = crate::civil::CivilDateTime::from_unix(UnixTime::from_secs(secs));
        let decimal = |micro: i32| {
            let sign = if micro < 0 { "-" } else { "" };
            let abs = micro.unsigned_abs();
            format!("{sign}{}.{:06}", abs / 1_000_000, abs % 1_000_000)
        };
        let milli = |value: i32| {
            let sign = if value < 0 { "-" } else { "" };
            let abs = value.unsigned_abs();
            format!("{sign}{}.{:03}", abs / 1_000, abs % 1_000)
        };
        let body = format!(
            "1,1,{:04}{:02}{:02}{:02}{:02}{:02}.000,{},{},{},{},0.0,1,,{}.{:02},,,,{},{},,,,,",
            civil.year, civil.month, civil.day, civil.hour, civil.minute, civil.second,
            decimal(lat), decimal(lon), milli(altitude_mm),
            milli(i32::try_from(speed_milli_kmh).unwrap()),
            hdop_centi / 100, hdop_centi % 100, used + 2, used,
        );
        let sample = parse_cgnsinf(&line(&body)).unwrap();
        let coordinates = sample.coordinates.unwrap();
        prop_assert_eq!(coordinates.latitude().get(), lat);
        prop_assert_eq!(coordinates.longitude().get(), lon);
        prop_assert_eq!(sample.utc, Some(UnixTime::from_secs(secs)));
        prop_assert_eq!(sample.satellites_used, Some(used));
        let speed = sample.speed_mps.unwrap();
        let expected = speed_milli_kmh as f32 / 3_600.0;
        prop_assert!((speed - expected).abs() <= expected * 1e-6 + 1e-6);
        prop_assert!(sample.to_fix().is_ok());
    }

    #[test]
    fn hpa_follows_the_layout(
        hpa_centi in 0_u64..=99_999_999_999,
        in_view in 0_u8..=40,
        used in 0_u8..=40,
    ) {
        let hpa = format!("{}.{:02}", hpa_centi / 100, hpa_centi % 100);
        let expected = Some(hpa_centi as f32 / 100.0);
        let head = "1,1,20261218140850.000,-34.603700,-58.381600,21.543,0.00,-5.4,0,,1.9,2.2,1.0,";

        let compact = parse_cgnsinf(&line(&format!("{head},{in_view},,{hpa},19.3"))).unwrap();
        prop_assert_eq!(compact.hpa_m, expected);
        prop_assert_eq!(compact.satellites_in_view, Some(in_view));
        prop_assert_eq!(compact.satellites_used, None);

        let full =
            parse_cgnsinf(&line(&format!("{head},{in_view},{used},3,,40,{hpa},19.3"))).unwrap();
        prop_assert_eq!(full.hpa_m, expected);
        prop_assert_eq!(full.satellites_used, Some(used));

        // 19 fields: the same text in fields 16 and 18 is never HPA.
        let truncated =
            parse_cgnsinf(&line(&format!("{head},{in_view},{used},{hpa},,{hpa}"))).unwrap();
        prop_assert_eq!(truncated.hpa_m, None);
        prop_assert_eq!(truncated.accuracy_m(), Some(1.9 * HDOP_TO_METRES));
    }
}

// ---------------------------------------------------------------------------
// Transitions and acquisition on the simulated modem.
// ---------------------------------------------------------------------------

fn idle<'a>(sim: &'a SimModem<'a>) -> Modem<SimUart<'a>, SimControl<'a>, Idle> {
    block_on(Modem::new(sim.uart(), sim.control()).power_on()).unwrap()
}

fn transcript(sim: &SimModem) -> String {
    let mut buf = [0_u8; SIM_TRANSCRIPT_CAPACITY];
    let len = sim.transcript(&mut buf);
    String::from_utf8_lossy(&buf[..len]).into_owned()
}

const POOR_HDOP: &str =
    "1,1,20261214143001.000,-34.600000,-58.300000,25.000,0.000,0.0,0,,4.5,5.0,3.0,,12,,35.8,43.4";
const GOOD_1: &str =
    "1,1,20261214143002.000,-34.603700,-58.381600,25.500,4.500,0.0,0,,1.1,1.6,1.2,,12,,22.3,26.9";
const GOOD_2: &str =
    "1,1,20261214143003.000,-34.603702,-58.381601,25.400,4.500,0.0,0,,1.0,1.6,1.2,,12,,15.9,19.3";

#[test]
fn start_gnss_turns_cellular_rf_off_then_powers_the_antenna_and_the_engine() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let modem = idle(&sim);
    assert_eq!(sim.snapshot().cfun, 1, "boots with cellular RF on");
    sim.clear_transcript();

    // The simulated `AT+CFUN=0` prints `+CPIN: NOT READY` before `OK`, like
    // a real SIM7080G; the transition must not take it for an error.
    let gnss = block_on(modem.start_gnss()).unwrap();
    assert_eq!(gnss.state(), StateKind::GnssActive);
    let snapshot = sim.snapshot();
    assert!(snapshot.antenna && snapshot.gnss_on);
    assert_eq!(snapshot.cfun, 0, "cellular RF off");
    // Cellular RF off first, then the best-effort engine set-up
    // (constellations, the XTRA check), as `bench-modem-test` orders it.
    assert_eq!(
        transcript(&sim),
        "AT+CFUN=0\nAT+CGNSMOD?\nAT+CGNSXTRA\nAT+CGNSPWR=1\n"
    );
    let stats = sim.stats();
    assert_eq!(stats.antenna_on_events, 1);
    assert_eq!(
        stats.antenna_on_with_cellular_rf, 0,
        "BLDO2 switched on only after AT+CFUN=0"
    );
}

#[test]
fn failed_start_gnss_switches_the_antenna_back_off() {
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+CGNSPWR=1", SimReply::Error)],
        ..SimConfig::DEFAULT
    });
    let failed = block_on(idle(&sim).start_gnss()).unwrap_err();
    assert_eq!(failed.error, ModemError::CommandFailed);
    assert_eq!(failed.modem.state(), StateKind::Idle);
    assert!(!sim.snapshot().antenna);
    assert_eq!(sim.stats().antenna_on_events, 1);
    assert_eq!(
        sim.snapshot().cfun,
        0,
        "cellular RF stays off until the next attach"
    );
}

#[test]
fn failed_cellular_rf_off_never_powers_the_antenna() {
    const CASES: [(&[(&str, SimReply)], ModemError); 3] = [
        (&[("AT+CFUN=0", SimReply::Error)], ModemError::CommandFailed),
        (&[("AT+CFUN=0", SimReply::Cme(4))], ModemError::CmeError(4)),
        (&[("AT+CFUN=0", SimReply::Silent)], ModemError::Timeout),
    ];
    for (faults, expected) in CASES {
        let sim = SimModem::new(SimConfig {
            faults,
            ..SimConfig::DEFAULT
        });
        let modem = idle(&sim);
        let before = sim.snapshot().now_ms;
        let failed = block_on(modem.start_gnss()).unwrap_err();
        assert_eq!(failed.error, expected);
        assert_eq!(failed.modem.state(), StateKind::Idle);
        let snapshot = sim.snapshot();
        assert!(!snapshot.antenna && !snapshot.gnss_on, "{expected:?}");
        assert_eq!(snapshot.cfun, 1, "{expected:?}");
        assert_eq!(sim.stats().antenna_on_events, 0, "{expected:?}");
        assert!(!sim.transcript_contains("AT+CGNSPWR=1"), "{expected:?}");
        assert!(
            !sim.transcript_contains("AT+CGNSMOD") && !sim.transcript_contains("AT+CGNSXTRA"),
            "no engine set-up with cellular RF possibly on: {expected:?}"
        );
        if expected == ModemError::Timeout {
            assert_eq!(
                snapshot.now_ms - before,
                u64::from(timing::CFUN_TIMEOUT_MS),
                "AT+CFUN gets the manual's 10 s, not the 5 s command deadline"
            );
        }

        // The modem came back `Idle` and usable: a retry works.
        sim.configure(|config| config.faults = &[]);
        let gnss = block_on(failed.modem.start_gnss()).unwrap();
        assert_eq!(gnss.state(), StateKind::GnssActive);
        assert_eq!(sim.snapshot().cfun, 0);
        assert_eq!(sim.stats().antenna_on_with_cellular_rf, 0);
    }
}

#[test]
fn cellular_rf_starves_the_simulated_gnss_receiver() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut gnss = block_on(idle(&sim).start_gnss()).unwrap();
    assert!(block_on(gnss.read_gnss()).unwrap().fix);

    // Cellular RF back on during the GNSS window: what the driver did
    // before it sent `AT+CFUN=0`.
    block_on(gnss.exec_ok(b"AT+CFUN=1")).unwrap();
    let snapshot = sim.snapshot();
    assert!(snapshot.gnss_on && snapshot.antenna && snapshot.cfun == 1);
    assert!(sim.set_gnss_report(SAMPLE_CGNSINF));
    let sample = block_on(gnss.read_gnss()).unwrap();
    assert!(sample.running && !sample.fix, "engine runs, never fixes");
    assert_eq!(
        block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 5_000)),
        Err(ModemError::NoFix {
            last_rejection: Some(FixRejection::NoFix)
        })
    );
    assert_eq!(sim.stats().starved_gnss_polls, 1 + 5);

    block_on(gnss.exec_ok(b"AT+CFUN=0")).unwrap();
    assert!(block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 5_000)).is_ok());
    assert_eq!(sim.stats().starved_gnss_polls, 6, "no starvation once off");
}

#[test]
fn stop_gnss_cuts_the_antenna_even_when_the_modem_is_silent() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let gnss = block_on(idle(&sim).start_gnss()).unwrap();
    sim.configure(|config| config.faults = &[("AT+CGNSPWR=0", SimReply::Silent)]);
    let failed = block_on(gnss.stop_gnss()).unwrap_err();
    assert_eq!(failed.error, ModemError::Timeout);
    assert_eq!(
        failed.modem.state(),
        StateKind::GnssActive,
        "RF owner unknown"
    );
    assert!(!sim.snapshot().antenna, "BLDO2 is off regardless");

    sim.configure(|config| config.faults = &[]);
    let idle = block_on(failed.modem.stop_gnss()).unwrap();
    assert_eq!(idle.state(), StateKind::Idle);
    assert!(!sim.snapshot().gnss_on);
}

#[test]
fn acquisition_waits_for_consecutive_good_fixes() {
    static REPORTS: [&str; 5] = [NO_FIX_CGNSINF, POOR_HDOP, GOOD_1, NO_FIX_CGNSINF, GOOD_2];
    static THEN: [&str; 2] = [GOOD_1, GOOD_2];
    let sim = SimModem::new(SimConfig {
        gnss_reports: &REPORTS,
        ..SimConfig::DEFAULT
    });
    let mut gnss = block_on(idle(&sim).start_gnss()).unwrap();
    // Not enough polls for two consecutive good fixes.
    let error = block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 5_000)).unwrap_err();
    assert_eq!(
        error,
        ModemError::NoFix {
            last_rejection: Some(FixRejection::NoFix)
        }
    );
    sim.configure(|config| config.gnss_reports = &THEN);
    // The sim keeps its report index: the last report (GOOD_2) repeats.
    let fix = block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 5_000)).unwrap();
    assert_eq!(fix.recorded_at(), UnixTime::from_secs(SAMPLE_TIME + 3));
    assert_eq!(fix.coordinates().latitude().get(), -34_603_702);
}

#[test]
fn acquisition_reports_the_last_rejection_and_survives_bad_polls() {
    static REPORTS: [&str; 1] = [POOR_HDOP];
    let sim = SimModem::new(SimConfig {
        gnss_reports: &REPORTS,
        faults: &[("AT+CGNSINF", SimReply::Silent)],
        ..SimConfig::DEFAULT
    });
    let mut gnss = block_on(idle(&sim).start_gnss()).unwrap();
    assert_eq!(
        block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 3_000)),
        Err(ModemError::NoFix {
            last_rejection: None
        }),
        "timed-out polls are skipped, not fatal"
    );
    sim.configure(|config| config.faults = &[]);
    assert_eq!(
        block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 3_000)),
        Err(ModemError::NoFix {
            last_rejection: Some(FixRejection::PoorHdop)
        })
    );
    let lenient = GnssCriteria {
        max_hdop: 5.0,
        min_consecutive_fixes: 1,
        ..GnssCriteria::DEFAULT
    };
    assert!(block_on(gnss.acquire_fix(&lenient, 1_000)).is_ok());
}

#[test]
fn read_gnss_without_antenna_reports_no_fix() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let mut gnss = block_on(idle(&sim).start_gnss()).unwrap();
    // Simulate a PMU glitch that dropped BLDO2 behind the driver's back.
    block_on(crate::platform::ModemControl::set_gnss_antenna_power(
        &mut sim.control(),
        false,
    ))
    .unwrap();
    let sample = block_on(gnss.read_gnss()).unwrap();
    assert!(sample.running && !sample.fix);
}

// ---------------------------------------------------------------------------
// Constellations (`AT+CGNSMOD`) and XTRA (`AT+CGNSXTRA`).
// ---------------------------------------------------------------------------

#[test]
fn cgnsmod_lines_parse_and_format() {
    let presets = [
        (GnssConstellations::GPS_ONLY, "1,0,0,0,0", 1),
        (GnssConstellations::GPS_GLONASS, "1,1,0,0,0", 2),
        (GnssConstellations::ALL_BUT_QZSS, "1,1,1,1,0", 4),
        (GnssConstellations::ALL, "1,1,1,1,1", 5),
    ];
    for (mode, text, count) in presets {
        assert_eq!(mode.to_string(), text);
        assert_eq!(mode.count(), count, "{text}");
        assert_eq!(parse_cgnsmod(&format!("+CGNSMOD: {text}")), Some(mode));
    }
    assert_eq!(
        parse_cgnsmod("  +CGNSMOD:1, 0 ,1,0 ,0  "),
        Some(GnssConstellations {
            beidou: true,
            ..GnssConstellations::GPS_ONLY
        })
    );
    // Every combination round-trips through `AT+CGNSMOD=` and back.
    for bits in 0_u8..16 {
        let mode = GnssConstellations {
            glonass: bits & 1 != 0,
            beidou: bits & 2 != 0,
            galileo: bits & 4 != 0,
            qzss: bits & 8 != 0,
        };
        assert_eq!(parse_cgnsmod(&format!("+CGNSMOD: {mode}")), Some(mode));
        assert_eq!(mode.count(), 1 + bits.count_ones() as u8);
    }
    for bad in [
        "+CGNSMOD: 0,1,0,0,0",
        "+CGNSMOD: 1,1,0,0",
        "+CGNSMOD: 1,1,0,0,0,0",
        "+CGNSMOD: 1,2,0,0,0",
        "+CGNSMOD: 1,,0,0,0",
        "+CGNSMOD: (1),(0,1),(0,1),(0,1),(0,1)",
        // `AT+CGNSMOD=?` on `1951B17SIM7080`.
        "+CGNSMOD: 1,(0-1),(0-1),(0-1),(0-1)",
        "+CGNSMOD:",
        "1,1,0,0,0",
        "+CGNSINF: 1,1,0,0,0",
    ] {
        assert_eq!(parse_cgnsmod(bad), None, "{bad}");
    }
    // Only what `1951B17SIM7080` accepts: it refuses `ALL` and
    // `ALL_BUT_QZSS`, which would cost a refused write on every wake.
    assert_eq!(
        GnssConstellations::PREFERRED,
        GnssConstellations::GPS_GLONASS
    );
}

#[test]
fn cgnsxtra_validity_lines() {
    let valid = parse_cgnsxtra("+CGNSXTRA: 2,168,\"2026/12/18,12:00:00\"").unwrap();
    assert_eq!(
        valid,
        XtraStatus::Valid {
            age_hours: 2,
            validity_hours: 168
        }
    );
    assert_eq!(valid.remaining_hours(), Some(166));

    for (line, expected) in [
        (
            "+CGNSXTRA: 168,168,2026/12/11 12:00:00",
            XtraStatus::Expired {
                age_hours: 168,
                validity_hours: 168,
            },
        ),
        (
            "+CGNSXTRA: 200,72",
            XtraStatus::Expired {
                age_hours: 200,
                validity_hours: 72,
            },
        ),
        (
            "+CGNSXTRA: -1,168,\"1980/01/06,00:00:00\"",
            XtraStatus::AgeUnknown {
                validity_hours: 168,
            },
        ),
        (
            " +CGNSXTRA: 0 , 72 ",
            XtraStatus::Valid {
                age_hours: 0,
                validity_hours: 72,
            },
        ),
    ] {
        assert_eq!(parse_cgnsxtra(line), Some(expected), "{line}");
    }
    let expired = parse_cgnsxtra("+CGNSXTRA: 200,72").unwrap();
    assert_eq!(expired.remaining_hours(), None);
    let unknown = XtraStatus::AgeUnknown {
        validity_hours: 168,
    };
    assert_eq!(unknown.remaining_hours(), None);
    assert_eq!(XtraStatus::Missing.remaining_hours(), None);

    for bad in [
        "+CGNSXTRA: 1",
        // `1951B17SIM7080` after `AT+CGNSCPY`: no validity field.
        "+CGNSXTRA: -2",
        "+CGNSXTRA: (0-1)",
        "+CGNSXTRA: x,168",
        "+CGNSXTRA: 2,-1",
        "+CGNSXTRA: -x,168",
        "+CGNSXTRA: 2,",
        "+CGNSXTRA:",
        "2,168,0",
        "+CGNSMOD: 2,168",
    ] {
        assert_eq!(parse_cgnsxtra(bad), None, "{bad}");
    }
}

#[test]
fn start_gnss_on_gps_glonass_writes_no_constellations() {
    // `SimConfig::DEFAULT` allows one constellation besides GPS and has
    // GPS + GLONASS set, like `1951B17SIM7080`. Nothing richer is tried,
    // so the constellations cost one read and not a single refused write.
    // The XTRA check is one more read (no file: `ERROR`, no cold start).
    // Both follow `AT+CFUN=0`.
    let sim = SimModem::new(SimConfig::DEFAULT);
    let idle = idle(&sim);
    sim.clear_transcript();
    let gnss = block_on(idle.start_gnss()).unwrap();
    assert_eq!(gnss.state(), StateKind::GnssActive);
    let log = transcript(&sim);
    assert_eq!(log, "AT+CFUN=0\nAT+CGNSMOD?\nAT+CGNSXTRA\nAT+CGNSPWR=1\n");
    assert!(!log.contains("AT+CGNSMOD="), "no NVRAM write, no refusal");
    let stats = sim.stats();
    assert_eq!(stats.gnss_mode_writes, 0);
    let snapshot = sim.snapshot();
    assert_eq!(
        snapshot.gnss_constellations,
        GnssConstellations::GPS_GLONASS
    );
    assert!(snapshot.gnss_on && snapshot.antenna);
}

#[test]
fn start_gnss_keeps_assistance_data_without_the_stalled_answer() {
    // `1951B17SIM7080` refuses `AT+CGNSXTRA=1` (`+CME ERROR: operation not
    // allowed`), and loading a file (`AT+CGNSCPY`) left its engine at
    // `+CGNSXTRA: -2` with no satellites in view. `start_gnss` only reads
    // the XTRA status. No file (`ERROR`) and a file that is valid, expired
    // or of unknown age send no `AT+CGNSCOLD`, so a warm or hot start
    // keeps its assistance data; nothing else touches XTRA either.
    for xtra_file in [
        None,
        Some(SimXtraFile {
            age_hours: 2,
            validity_hours: 168,
        }),
        Some(SimXtraFile {
            age_hours: 200,
            validity_hours: 168,
        }),
        Some(SimXtraFile {
            age_hours: -1,
            validity_hours: 72,
        }),
        // A negative age with a validity is the manual's "time is invalid"
        // form, not the lone `-2`.
        Some(SimXtraFile {
            age_hours: -2,
            validity_hours: 168,
        }),
    ] {
        let sim = SimModem::new(SimConfig {
            xtra_file,
            ..SimConfig::DEFAULT
        });
        let idle = idle(&sim);
        sim.clear_transcript();
        let gnss = block_on(idle.start_gnss()).unwrap();
        assert_eq!(gnss.state(), StateKind::GnssActive);
        let log = transcript(&sim);
        assert_eq!(
            log, "AT+CFUN=0\nAT+CGNSMOD?\nAT+CGNSXTRA\nAT+CGNSPWR=1\n",
            "{xtra_file:?}"
        );
        for command in ["AT+CGNSXTRA=", "AT+CGNSCPY", "AT+HTTPTOFS", "AT+CGNSCOLD"] {
            assert!(!log.contains(command), "{command} in {log:?}");
        }
        assert_eq!(sim.stats().gnss_cold_starts, 0);
        assert_eq!(sim.snapshot().xtra_file, xtra_file, "the file is untouched");
    }

    // Answers that are not the lone `-2` (another lone value, the enable
    // flag's form, garbage) do not cold-start either.
    for answer in [
        "+CGNSXTRA: 1",
        "+CGNSXTRA: -1",
        "+CGNSXTRA: -2x",
        "+CGNSXTRA:",
    ] {
        let faults = [("AT+CGNSXTRA", SimReply::Answer(answer))];
        let sim = SimModem::new(SimConfig {
            faults: &faults,
            ..SimConfig::DEFAULT
        });
        let idle = idle(&sim);
        sim.clear_transcript();
        let gnss = block_on(idle.start_gnss()).unwrap();
        assert_eq!(gnss.state(), StateKind::GnssActive);
        assert!(!transcript(&sim).contains("AT+CGNSCOLD"), "{answer}");
        assert_eq!(sim.stats().gnss_cold_starts, 0, "{answer}");
    }
}

#[test]
fn start_gnss_cold_starts_a_stalled_xtra_engine() {
    // The stalled state, once from the sim's model and once as the raw
    // answer `1951B17SIM7080` gave: `AT+CGNSCOLD` follows `AT+CGNSPWR=1`.
    let raw: &[(&str, SimReply)] = &[("AT+CGNSXTRA", SimReply::Answer("+CGNSXTRA: -2"))];
    for (xtra_stalled, faults) in [(true, &[][..]), (false, raw)] {
        let sim = SimModem::new(SimConfig {
            xtra_stalled,
            faults,
            ..SimConfig::DEFAULT
        });
        let idle = idle(&sim);
        sim.clear_transcript();
        let gnss = block_on(idle.start_gnss()).unwrap();
        assert_eq!(gnss.state(), StateKind::GnssActive);
        assert_eq!(
            transcript(&sim),
            "AT+CFUN=0\nAT+CGNSMOD?\nAT+CGNSXTRA\nAT+CGNSPWR=1\nAT+CGNSCOLD\n",
            "{faults:?}"
        );
        assert_eq!(
            sim.stats().gnss_cold_starts,
            1,
            "accepted: the engine is on"
        );
        let snapshot = sim.snapshot();
        assert!(snapshot.gnss_on && snapshot.antenna);
        assert_eq!(sim.stats().antenna_on_with_cellular_rf, 0);
    }
}

/// The first GNSS start of a power-on session, on a stalled engine.
const PREPARED_START: &str = "AT+CFUN=0\nAT+CGNSMOD?\nAT+CGNSXTRA\nAT+CGNSPWR=1\nAT+CGNSCOLD\n";

/// Every later one: nothing that discards the engine's ephemeris.
const WARM_START: &str = "AT+CFUN=0\nAT+CGNSPWR=1\n";

/// Starts GNSS and returns the modem with the AT commands that took.
fn start<'a>(
    sim: &'a SimModem<'a>,
    idle: Modem<SimUart<'a>, SimControl<'a>, Idle>,
) -> (Modem<SimUart<'a>, SimControl<'a>, GnssActive>, String) {
    sim.clear_transcript();
    let gnss = block_on(idle.start_gnss()).unwrap();
    let snapshot = sim.snapshot();
    assert!(snapshot.gnss_on && snapshot.antenna && snapshot.cfun == 0);
    (gnss, transcript(sim))
}

#[test]
fn the_engine_is_prepared_once_per_power_on() {
    // `+CGNSXTRA: -2` never goes away, so a check on every start would
    // cold-start every warm Live cycle.
    let sim = SimModem::new(SimConfig {
        xtra_stalled: true,
        ..SimConfig::DEFAULT
    });
    let (mut gnss, mut log) = start(&sim, idle(&sim));
    assert_eq!(log, PREPARED_START);

    // Two warm cycles, each after an upload's attach and detach.
    for _ in 0..2 {
        let idle = block_on(gnss.stop_gnss()).unwrap();
        let config = CellularConfig::new("iot.test");
        let (cellular, _) = block_on(idle.attach_cellular(&config)).unwrap();
        let idle = block_on(cellular.detach_cellular()).unwrap();
        (gnss, log) = start(&sim, idle);
        assert_eq!(log, WARM_START);
        assert!(block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 5_000)).is_ok());
    }
    assert_eq!(sim.stats().gnss_cold_starts, 1);
    assert_eq!(sim.stats().starved_gnss_polls, 0);

    // A new power-on session, after a graceful and after a forced power-off.
    let (off, _) = block_on(block_on(gnss.stop_gnss()).unwrap().power_off());
    let (gnss, log) = start(&sim, block_on(off.power_on()).unwrap());
    assert_eq!(log, PREPARED_START);
    let (off, _) = block_on(gnss.force_power_off());
    let (_gnss, log) = start(&sim, block_on(off.power_on()).unwrap());
    assert_eq!(log, PREPARED_START);
    assert_eq!(sim.stats().gnss_cold_starts, 3);
}

#[test]
fn only_a_recovery_that_reboots_the_modem_prepares_the_engine_again() {
    for (hang, level, expected) in [
        (Hang::None, RecoveryLevel::SoftAt, WARM_START),
        (
            Hang::UntilPwrkey,
            RecoveryLevel::PwrKeyToggle,
            PREPARED_START,
        ),
        (
            Hang::UntilPowerCycle,
            RecoveryLevel::HardPowerCycle,
            PREPARED_START,
        ),
    ] {
        let sim = SimModem::new(SimConfig {
            xtra_stalled: true,
            ..SimConfig::DEFAULT
        });
        let (gnss, _) = start(&sim, idle(&sim));
        sim.set_hang(hang);
        let (idle, report) = block_on(gnss.recover_to_idle()).unwrap();
        assert_eq!(report.level, level);
        let (_gnss, log) = start(&sim, idle);
        assert_eq!(log, expected, "{level:?}");
    }
}

#[test]
fn a_start_that_never_ran_the_engine_does_not_count_as_prepared() {
    // `AT+CGNSPWR=1` is refused: the next start still has to check for the
    // stall and cold-start.
    let sim = SimModem::new(SimConfig {
        xtra_stalled: true,
        faults: &[("AT+CGNSPWR=1", SimReply::Error)],
        ..SimConfig::DEFAULT
    });
    let failed = block_on(idle(&sim).start_gnss()).unwrap_err();
    assert_eq!(failed.error, ModemError::CommandFailed);
    assert!(!sim.snapshot().antenna);
    sim.configure(|config| config.faults = &[]);
    let (_gnss, log) = start(&sim, failed.modem);
    assert_eq!(log, PREPARED_START);
}

#[test]
fn a_refused_or_silent_cold_start_never_fails_start_gnss() {
    for reply in [SimReply::Error, SimReply::Cme(3), SimReply::Silent] {
        let faults = [("AT+CGNSCOLD", reply)];
        let sim = SimModem::new(SimConfig {
            xtra_stalled: true,
            faults: &faults,
            ..SimConfig::DEFAULT
        });
        let mut gnss = block_on(idle(&sim).start_gnss()).unwrap();
        assert_eq!(gnss.state(), StateKind::GnssActive, "{reply:?}");
        assert!(transcript(&sim).ends_with("AT+CGNSPWR=1\nAT+CGNSCOLD\n"));
        let snapshot = sim.snapshot();
        assert!(snapshot.gnss_on && snapshot.antenna, "{reply:?}");
        assert_eq!(sim.stats().antenna_on_events, 1);
        // The engine runs and the acquisition proceeds as usual.
        sim.configure(|config| config.faults = &[]);
        assert!(block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 5_000)).is_ok());
    }
}

#[test]
fn a_refused_or_silent_xtra_check_never_fails_start_gnss() {
    for reply in [SimReply::Error, SimReply::Cme(4), SimReply::Silent] {
        let faults = [("AT+CGNSXTRA", reply)];
        let sim = SimModem::new(SimConfig {
            xtra_stalled: true,
            faults: &faults,
            ..SimConfig::DEFAULT
        });
        let idle = idle(&sim);
        sim.clear_transcript();
        let gnss = block_on(idle.start_gnss()).unwrap();
        assert_eq!(gnss.state(), StateKind::GnssActive, "{reply:?}");
        assert_eq!(
            transcript(&sim),
            "AT+CFUN=0\nAT+CGNSMOD?\nAT+CGNSXTRA\nAT+CGNSPWR=1\n",
            "no stall seen, no cold start: {reply:?}"
        );
        assert!(sim.snapshot().gnss_on);
    }
}

#[test]
fn a_dead_link_during_the_xtra_check_stops_start_gnss_before_the_antenna() {
    // `AT+CGNSMOD?` is answered, followed by a power-down notice; the XTRA
    // check then gets no answer, which reads as `PoweredDown`.
    let sim = SimModem::new(SimConfig {
        xtra_stalled: true,
        faults: &[
            (
                "AT+CGNSMOD?",
                SimReply::Answer("+CGNSMOD: 1,1,0,0,0\r\nNORMAL POWER DOWN"),
            ),
            ("AT+CGNSXTRA", SimReply::Silent),
        ],
        ..SimConfig::DEFAULT
    });
    let idle = idle(&sim);
    sim.clear_transcript();
    let failed = block_on(idle.start_gnss()).unwrap_err();
    assert_eq!(failed.error, ModemError::PoweredDown);
    assert_eq!(failed.modem.state(), StateKind::Idle);
    assert_eq!(sim.stats().antenna_on_events, 0, "BLDO2 never switched on");
    let log = transcript(&sim);
    assert!(log.starts_with("AT+CFUN=0\nAT+CGNSMOD?\n"), "{log:?}");
    assert!(log.ends_with("AT+CGNSXTRA\n"), "{log:?}");
    assert!(!log.contains("AT+CGNSPWR=1") && !log.contains("AT+CGNSCOLD"));
}

#[test]
fn configure_constellations_writes_gps_glonass_at_most_once() {
    // Even a modem that would take everything is not asked for more than
    // GPS + GLONASS: only read, also across a power cycle.
    let sim = SimModem::new(SimConfig {
        gnss_max_extra_constellations: 4,
        ..SimConfig::DEFAULT
    });
    let mut modem = idle(&sim);
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.configure_constellations()),
        Ok(GnssConstellations::GPS_GLONASS)
    );
    let (off, _) = block_on(modem.power_off());
    let mut modem = block_on(off.power_on()).unwrap();
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.configure_constellations()),
        Ok(GnssConstellations::GPS_GLONASS)
    );
    assert_eq!(transcript(&sim), "AT+CGNSMOD?\n");
    assert_eq!(sim.stats().gnss_mode_writes, 0);

    // GPS alone on a modem that follows the manual: GLONASS is added once
    // (it is in NVRAM), then only read.
    let sim = SimModem::new(SimConfig {
        gnss_constellations: GnssConstellations::GPS_ONLY,
        ..SimConfig::DEFAULT
    });
    let mut modem = idle(&sim);
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.configure_constellations()),
        Ok(GnssConstellations::GPS_GLONASS)
    );
    assert_eq!(transcript(&sim), "AT+CGNSMOD?\nAT+CGNSMOD=1,1,0,0,0\n");
    assert_eq!(sim.stats().gnss_mode_writes, 1);
    assert_eq!(
        sim.snapshot().gnss_constellations,
        GnssConstellations::GPS_GLONASS
    );
    let (off, _) = block_on(modem.power_off());
    let mut modem = block_on(off.power_on()).unwrap();
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.configure_constellations()),
        Ok(GnssConstellations::GPS_GLONASS)
    );
    assert_eq!(transcript(&sim), "AT+CGNSMOD?\n");
    assert_eq!(sim.stats().gnss_mode_writes, 1);

    // A richer set already in NVRAM (another firmware that accepts it) is
    // kept, never narrowed.
    let sim = SimModem::new(SimConfig {
        gnss_constellations: GnssConstellations::ALL,
        gnss_max_extra_constellations: 4,
        ..SimConfig::DEFAULT
    });
    let mut modem = idle(&sim);
    assert_eq!(
        block_on(modem.configure_constellations()),
        Ok(GnssConstellations::ALL)
    );
    assert_eq!(sim.stats().gnss_mode_writes, 0);

    // A modem that refuses even GLONASS (`+CME ERROR: 3`, as
    // `1951B17SIM7080` refuses `1,1,1,1,1`) stays on GPS alone.
    let sim = SimModem::new(SimConfig {
        gnss_constellations: GnssConstellations::GPS_ONLY,
        gnss_max_extra_constellations: 0,
        ..SimConfig::DEFAULT
    });
    let mut modem = idle(&sim);
    assert_eq!(
        block_on(modem.configure_constellations()),
        Ok(GnssConstellations::GPS_ONLY)
    );
    assert_eq!(sim.stats().gnss_mode_writes, 0);
    assert_eq!(
        block_on(modem.exec_fmt(format_args!(
            "AT+CGNSMOD={}",
            GnssConstellations::GPS_GLONASS
        ))),
        Err(ModemError::CmeError(3))
    );

    // Another set that tracks as many is kept.
    let gps_beidou = GnssConstellations {
        beidou: true,
        ..GnssConstellations::GPS_ONLY
    };
    let sim = SimModem::new(SimConfig {
        gnss_constellations: gps_beidou,
        ..SimConfig::DEFAULT
    });
    let mut modem = idle(&sim);
    assert_eq!(block_on(modem.configure_constellations()), Ok(gps_beidou));
    assert_eq!(sim.stats().gnss_mode_writes, 0);
}

#[test]
fn an_unreadable_constellation_setting_is_rewritten() {
    for reply in [
        SimReply::Error,
        SimReply::Cme(4),
        SimReply::Answer("+CGNSMOD: 0,1,0,0,0"),
    ] {
        let faults = [("AT+CGNSMOD?", reply)];
        let sim = SimModem::new(SimConfig {
            faults: &faults,
            ..SimConfig::DEFAULT
        });
        let mut modem = idle(&sim);
        assert_eq!(
            block_on(modem.configure_constellations()),
            Ok(GnssConstellations::GPS_GLONASS),
            "{reply:?}"
        );
        assert_eq!(sim.stats().gnss_mode_writes, 1, "{reply:?}");
    }
}

#[test]
fn refused_or_silent_engine_set_up_never_fails_start_gnss() {
    // Everything refused.
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+CGNSMOD", SimReply::Error)],
        ..SimConfig::DEFAULT
    });
    let mut modem = idle(&sim);
    assert_eq!(
        block_on(modem.configure_constellations()),
        Err(ModemError::CommandFailed)
    );
    let gnss = block_on(modem.start_gnss()).unwrap();
    assert_eq!(gnss.state(), StateKind::GnssActive);
    assert!(sim.snapshot().gnss_on);

    // A silent read stops the search: no writes into a modem that does not
    // answer, but GNSS still starts.
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+CGNSMOD?", SimReply::Silent)],
        ..SimConfig::DEFAULT
    });
    let mut modem = idle(&sim);
    sim.clear_transcript();
    assert_eq!(
        block_on(modem.configure_constellations()),
        Err(ModemError::Timeout)
    );
    assert!(!transcript(&sim).contains("AT+CGNSMOD="));
    let gnss = block_on(modem.start_gnss()).unwrap();
    assert_eq!(gnss.state(), StateKind::GnssActive);
    assert!(sim.snapshot().gnss_on);
}

#[test]
fn a_dead_link_stops_start_gnss_before_the_antenna() {
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+CGNSMOD?", SimReply::Silent)],
        ..SimConfig::DEFAULT
    });
    let modem = idle(&sim);
    // The modem announces a power-down, then never answers.
    sim.inject(b"\r\nNORMAL POWER DOWN\r\n");
    sim.clear_transcript();
    let failed = block_on(modem.start_gnss()).unwrap_err();
    assert_eq!(failed.error, ModemError::PoweredDown);
    assert_eq!(failed.modem.state(), StateKind::Idle);
    assert_eq!(sim.stats().antenna_on_events, 0, "BLDO2 never switched on");
    assert!(!transcript(&sim).contains("AT+CGNSPWR=1"));
}

// ---------------------------------------------------------------------------
// The settle window.
// ---------------------------------------------------------------------------

/// How a table case of [`Acquisition`] ends after its polls.
#[derive(Debug, PartialEq)]
enum End {
    /// Over on the last poll, with the fix of that poll index.
    Fix(usize),
    /// Still going; the poll index of the fix confirmed so far.
    Going(Option<usize>),
}

#[test]
fn acquisition_decisions_without_the_modem() {
    use End::{Fix, Going};
    const NO_FIX: FixRejection = FixRejection::NoFix;
    const POOR: FixRejection = FixRejection::PoorHdop;
    /// What, consecutive fixes needed, settle polls, one entry per poll
    /// (`Ok`: the accuracy of a qualifying fix; `None`: no sample), how it
    /// ends, and the last rejection.
    type Case = (
        &'static str,
        u8,
        u8,
        &'static [Option<Result<f32, FixRejection>>],
        End,
        Option<FixRejection>,
    );
    let cases: [Case; 14] = [
        ("no poll", 2, 5, &[], Going(None), None),
        ("a streak of 1", 2, 5, &[Some(Ok(35.8))], Going(None), None),
        (
            "a rejection restarts the streak",
            2,
            5,
            &[Some(Ok(35.8)), Some(Err(NO_FIX)), Some(Ok(22.3))],
            Going(None),
            Some(NO_FIX),
        ),
        (
            "so does a missing sample, which keeps the last rejection",
            2,
            5,
            &[Some(Err(POOR)), Some(Ok(35.8)), None, Some(Ok(22.3))],
            Going(None),
            Some(POOR),
        ),
        (
            "a complete streak settles",
            2,
            5,
            &[Some(Ok(35.8)), Some(Ok(22.3))],
            Going(Some(1)),
            None,
        ),
        (
            "at the target it does not",
            2,
            5,
            &[Some(Ok(9.0)), Some(Ok(11.0))],
            Fix(0),
            None,
        ),
        (
            "the target never cuts the streak short",
            3,
            5,
            &[Some(Ok(5.0)), Some(Ok(20.0))],
            Going(None),
            None,
        ),
        (
            "no settle polls",
            2,
            0,
            &[Some(Ok(35.8)), Some(Ok(22.3))],
            Fix(1),
            None,
        ),
        (
            "0 fixes needed means 1",
            0,
            0,
            &[Some(Ok(35.8))],
            Fix(0),
            None,
        ),
        (
            "the settle window runs out",
            2,
            2,
            &[
                Some(Ok(35.8)),
                Some(Ok(22.3)),
                Some(Ok(15.9)),
                Some(Ok(14.0)),
            ],
            Fix(3),
            None,
        ),
        (
            "bad polls use it up, and are not a last rejection",
            2,
            2,
            &[Some(Ok(35.8)), Some(Ok(22.3)), None, Some(Err(NO_FIX))],
            Fix(1),
            None,
        ),
        (
            "the target ends it early",
            2,
            5,
            &[Some(Ok(35.8)), Some(Ok(22.3)), Some(Ok(12.0))],
            Fix(2),
            None,
        ),
        (
            "a tie goes to the newer fix",
            2,
            5,
            &[Some(Ok(20.0)), Some(Ok(20.0)), Some(Ok(20.0))],
            Going(Some(2)),
            None,
        ),
        (
            "a worse fix never replaces a better one",
            2,
            1,
            &[Some(Ok(22.3)), Some(Ok(35.8)), Some(Ok(40.0))],
            Fix(0),
            None,
        ),
    ];
    // The fix of poll `index` is recorded at second `index`.
    let index_of = |fix: TelemetryFix| usize::try_from(fix.recorded_at().as_secs()).unwrap();
    for (what, min_consecutive_fixes, settle_polls, polls, end, last_rejection) in cases {
        let criteria = GnssCriteria {
            min_consecutive_fixes,
            settle_polls,
            ..GnssCriteria::DEFAULT
        };
        let mut acquisition = Acquisition::new(&criteria);
        let mut done = None;
        for (index, poll) in polls.iter().enumerate() {
            assert_eq!(done, None, "{what}: over before poll {index}");
            let time = UnixTime::from_secs(u32::try_from(index).unwrap());
            done = acquisition.step(match *poll {
                Some(Ok(accuracy_m)) => Poll::Qualified(Candidate {
                    fix: TelemetryFix::new(sample_point(), time),
                    accuracy_m,
                }),
                Some(Err(rejection)) => Poll::Rejected(rejection),
                None => Poll::NoSample,
            });
        }
        let actual = done.map_or_else(
            || Going(acquisition.confirmed().map(index_of)),
            |fix| Fix(index_of(fix)),
        );
        assert_eq!(actual, end, "{what}");
        assert_eq!(acquisition.last_rejection, last_rejection, "{what}");
    }
}

/// A compact (18-field) fix like the real ones, `offset` seconds after
/// `REAL_FIX_28S`, with HPA `hpa`.
fn fix_at(offset: u32, hpa: &str) -> String {
    let second = 46 + offset;
    assert!(second < 60);
    format!(
        "1,1,202612181408{second:02}.000,-34.603700,-58.381600,21.543,0.00,-5.4,0,,1.9,2.2,1.0,,6,,{hpa},19.3"
    )
}

/// A `+CGNSINF` body longer than the driver's line buffer.
fn overlong_report() -> String {
    format!("1,1,{}", "9".repeat(crate::at::LINE_BUF_LEN))
}

/// Runs `acquire_fix` over `gnss_reports`; returns the result and the
/// number of `AT+CGNSINF` polls it made.
fn acquire(
    gnss_reports: &[&str],
    criteria: &GnssCriteria,
    timeout_ms: u32,
) -> (Result<TelemetryFix, ModemError>, u32) {
    let sim = SimModem::new(SimConfig {
        gnss_reports,
        ..SimConfig::DEFAULT
    });
    let mut gnss = block_on(idle(&sim).start_gnss()).unwrap();
    let before = sim.stats().commands;
    let result = block_on(gnss.acquire_fix(criteria, timeout_ms));
    (result, sim.stats().commands - before)
}

fn assert_fix(result: Result<TelemetryFix, ModemError>, offset: u32, accuracy: f32) {
    let fix = result.unwrap();
    assert_eq!(
        fix.recorded_at(),
        UnixTime::from_secs(REAL_FIX_TIME + offset)
    );
    assert_eq!(fix.accuracy_m(), Some(accuracy));
    assert_eq!(fix.coordinates(), sample_point());
}

#[test]
fn the_simulator_answers_like_a_real_sim7080g() {
    for body in [ENGINE_OFF_CGNSINF, NO_FIX_CGNSINF, SAMPLE_CGNSINF] {
        assert_eq!(field_count(body), 18, "{body}");
    }
    let criteria = GnssCriteria::DEFAULT;
    let (result, polls) = acquire(SimConfig::DEFAULT.gnss_reports, &criteria, 30_000);
    assert_eq!(
        result.unwrap().accuracy_m(),
        Some(15.9),
        "HPA, not 5 m per HDOP"
    );
    assert_eq!(
        polls,
        u32::from(criteria.min_consecutive_fixes) + u32::from(criteria.settle_polls),
        "15.9 m misses the target, so the settle window runs to its end"
    );
}

#[test]
fn settle_picks_the_most_accurate_fix_of_the_window() {
    // The real 35.8 -> 22.3 -> 15.9 m sequence, then more fixes.
    let gnss_reports = [
        REAL_FIX_28S,
        REAL_FIX_30S,
        REAL_FIX_32S,
        &fix_at(6, "12.5"),
        &fix_at(7, "14.0"),
        &fix_at(8, "13.1"),
        &fix_at(9, "12.9"),
        &fix_at(10, "12.6"),
        &fix_at(11, "3.0"),
    ];
    let (result, polls) = acquire(&gnss_reports, &GnssCriteria::DEFAULT, 30_000);
    assert_eq!(
        polls, 7,
        "35.8 and 22.3 m complete the streak, 5 settle polls"
    );
    assert_fix(result, 6, 12.5);
}

#[test]
fn settle_stops_at_the_target_accuracy() {
    // 12.0 m is the target: the window ends there.
    let gnss_reports = [
        REAL_FIX_28S,
        REAL_FIX_30S,
        REAL_FIX_32S,
        &fix_at(6, "12.5"),
        &fix_at(7, "12.0"),
        &fix_at(8, "3.0"),
    ];
    let (result, polls) = acquire(&gnss_reports, &GnssCriteria::DEFAULT, 30_000);
    assert_eq!(polls, 5);
    assert_fix(result, 7, 12.0);

    // A streak that already reaches the target returns without settling,
    // with the more accurate of its two fixes.
    let gnss_reports: [&str; 3] = [&fix_at(0, "9.0"), &fix_at(1, "11.0"), &fix_at(2, "3.0")];
    let (result, polls) = acquire(&gnss_reports, &GnssCriteria::DEFAULT, 30_000);
    assert_eq!(polls, 2);
    assert_fix(result, 0, 9.0);

    // But never before the streak is complete.
    let gnss_reports: [&str; 3] = [&fix_at(0, "5.0"), &fix_at(1, "20.0"), &fix_at(2, "3.0")];
    let (result, polls) = acquire(
        &gnss_reports,
        &GnssCriteria {
            min_consecutive_fixes: 3,
            ..GnssCriteria::DEFAULT
        },
        30_000,
    );
    assert_eq!(polls, 3);
    assert_fix(result, 2, 3.0);
}

#[test]
fn settle_ties_go_to_the_newer_fix() {
    let gnss_reports = [
        REAL_FIX_30S,
        REAL_FIX_32S,
        &fix_at(6, "13.0"),
        &fix_at(7, "13.0"),
        &fix_at(8, "14.0"),
        &fix_at(9, "15.0"),
        &fix_at(10, "16.0"),
    ];
    let (result, polls) = acquire(&gnss_reports, &GnssCriteria::DEFAULT, 30_000);
    assert_eq!(polls, 7);
    assert_fix(result, 7, 13.0);
}

#[test]
fn settle_keeps_the_best_fix_through_bad_polls() {
    let gnss_reports = [
        REAL_FIX_30S,
        REAL_FIX_32S,
        REAL_PRE_FIX,
        "1,1,garbled",
        &fix_at(9, "60.0"),
        &overlong_report(),
        REAL_PRE_FIX,
        &fix_at(12, "3.0"),
    ];
    let (result, polls) = acquire(&gnss_reports, &GnssCriteria::DEFAULT, 30_000);
    assert_eq!(polls, 7, "the five bad polls use up the window");
    assert_fix(result, 4, 15.9);
}

#[test]
fn the_timeout_cuts_the_settle_window_short() {
    let gnss_reports = [
        REAL_FIX_30S,
        REAL_FIX_32S,
        &fix_at(6, "14.0"),
        &fix_at(7, "13.5"),
        &fix_at(8, "13.0"),
    ];
    // Four polls: the streak, then two of the five settle polls.
    let (result, polls) = acquire(&gnss_reports, &GnssCriteria::DEFAULT, 4_000);
    assert_eq!(polls, 4);
    assert_fix(result, 7, 13.5);

    // The streak completed on the very last poll: no settle poll at all.
    let (result, polls) = acquire(&gnss_reports, &GnssCriteria::DEFAULT, 2_000);
    assert_eq!(polls, 2);
    assert_fix(result, 4, 15.9);
}

#[test]
fn a_settle_window_of_zero_or_a_loose_target_returns_at_once() {
    let gnss_reports = [REAL_FIX_30S, REAL_FIX_32S, &fix_at(6, "3.0")];
    for criteria in [
        GnssCriteria {
            settle_polls: 0,
            ..GnssCriteria::DEFAULT
        },
        GnssCriteria {
            target_accuracy_m: GnssCriteria::DEFAULT.max_accuracy_m,
            ..GnssCriteria::DEFAULT
        },
    ] {
        let (result, polls) = acquire(&gnss_reports, &criteria, 30_000);
        assert_eq!(polls, 2, "{criteria:?}");
        assert_fix(result, 4, 15.9);
    }
}

#[test]
fn a_dead_modem_during_the_settle_window_keeps_the_fix() {
    // The third answer carries a fix and then a power-down notice; the next
    // poll fails, which now reads as `PoweredDown`.
    let dying = format!("{}\r\nNORMAL POWER DOWN", fix_at(6, "13.0"));
    let overlong = overlong_report();
    let gnss_reports = [REAL_FIX_30S, REAL_FIX_32S, &dying, &overlong];
    let (result, polls) = acquire(&gnss_reports, &GnssCriteria::DEFAULT, 30_000);
    assert_eq!(polls, 4);
    assert_fix(result, 6, 13.0);

    // Before the streak is complete, the same failure is an error.
    let dying_first = format!("{REAL_FIX_30S}\r\nNORMAL POWER DOWN");
    let gnss_reports: [&str; 2] = [&dying_first, &overlong];
    let (result, polls) = acquire(&gnss_reports, &GnssCriteria::DEFAULT, 30_000);
    assert_eq!(polls, 2);
    assert_eq!(result, Err(ModemError::PoweredDown));
}

proptest! {
    #[test]
    fn engine_set_up_parsers_never_panic(text in ".{0,80}") {
        let _ = parse_cgnsmod(&text);
        let _ = parse_cgnsmod(&format!("+CGNSMOD: {text}"));
        let _ = parse_cgnsxtra(&text);
        let _ = parse_cgnsxtra(&format!("+CGNSXTRA: {text}"));
    }

    #[test]
    fn settle_returns_the_most_accurate_qualifying_fix(
        hpas in proptest::collection::vec(0_u32..=5_000, 2..=8),
    ) {
        // Centimetre HPAs, all within the 50 m gate: a streak of 2, then
        // up to 5 settle polls.
        let lines: Vec<String> = hpas
            .iter()
            .enumerate()
            .map(|(offset, centi)| {
                fix_at(u32::try_from(offset).unwrap(), &format!("{}.{:02}", centi / 100, centi % 100))
            })
            .collect();
        let gnss_reports: Vec<&str> = lines.iter().map(String::as_str).collect();
        let (result, polls) = acquire(&gnss_reports, &GnssCriteria::DEFAULT, 30_000);
        let fix = result.unwrap();
        let accuracy = fix.accuracy_m().unwrap();
        let seen = usize::try_from(polls).unwrap();
        prop_assert!(seen >= 2);
        let observed: Vec<f32> = (0..seen)
            .map(|index| *hpas.get(index).unwrap_or_else(|| hpas.last().unwrap()) as f32 / 100.0)
            .collect();
        let best = observed.iter().copied().fold(f32::INFINITY, f32::min);
        prop_assert_eq!(accuracy, best);
        // It stopped early only at the target, or when the window ran out.
        let streak_best = observed[0].min(observed[1]);
        if streak_best <= 12.0 {
            prop_assert_eq!(seen, 2);
        } else {
            prop_assert!(seen == 7 || accuracy <= 12.0);
        }
    }
}
