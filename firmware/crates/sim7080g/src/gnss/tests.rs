//! `+CGNSINF` parser, quality gates and acquisition tests.

use std::string::String;

use embassy_futures::block_on;
use proptest::prelude::*;
use tracker_core::{Coordinates, MicroDegrees, UnixTime};

use super::*;
use crate::modem::Modem;
use crate::sim::{NO_FIX_CGNSINF, SAMPLE_CGNSINF, SimConfig, SimModem, SimReply};
use crate::state::StateKind;

fn line(body: &str) -> String {
    format!("+CGNSINF: {body}")
}

/// 2026-12-14T14:30:00Z.
const SAMPLE_TIME: u32 = 1_797_258_600;

#[test]
fn parses_a_full_fix_exactly() {
    let sample = parse_cgnsinf(&line(SAMPLE_CGNSINF)).unwrap();
    assert!(sample.running && sample.fix);
    assert_eq!(sample.utc, Some(UnixTime::from_secs(SAMPLE_TIME)));
    assert_eq!(
        sample.coordinates,
        Some(
            Coordinates::new(
                MicroDegrees::new(-34_603_700),
                MicroDegrees::new(-58_381_600)
            )
            .unwrap()
        )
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
    let cold = parse_cgnsinf(&line(NO_FIX_CGNSINF)).unwrap();
    assert!(cold.running && !cold.fix);
    assert_eq!(
        cold.utc, None,
        "the 1980 GPS epoch is dropped without a fix"
    );
    assert_eq!(cold.coordinates, None);
    assert_eq!(cold.to_fix(), Err(FixRejection::NoFix));

    let off = parse_cgnsinf("+CGNSINF: 0,,,,,,,,,,,,,,,,,,,,").unwrap();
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
        hdop: Some(3.0),
        ..good
    };
    assert_eq!(criteria.evaluate(&poor_hdop), Err(FixRejection::PoorHdop));

    let poor_accuracy = GnssSample {
        hpa_m: Some(40.0),
        ..good
    };
    assert_eq!(
        criteria.evaluate(&poor_accuracy),
        Err(FixRejection::PoorAccuracy)
    );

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
    Coordinates::new(
        MicroDegrees::new(-34_603_700),
        MicroDegrees::new(-58_381_600),
    )
    .unwrap()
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
        Some(
            Coordinates::new(
                MicroDegrees::new(-38_419_999),
                MicroDegrees::new(-63_580_000)
            )
            .unwrap()
        ),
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
fn real_sim7080g_first_fix_is_rejected_on_its_hpa() {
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
    assert_eq!(
        GnssCriteria::DEFAULT.evaluate(&first),
        Err(FixRejection::PoorAccuracy),
        "35.8 m > 25 m"
    );

    // Without HPA (the parser before the 18-field layout was known), the
    // HDOP fallback claims 9.5 m and the cold-start jump gets through.
    let hdop_only = GnssSample {
        hpa_m: None,
        ..first
    };
    assert_eq!(hdop_only.accuracy_m(), Some(1.9 * HDOP_TO_METRES));
    assert!(GnssCriteria::DEFAULT.evaluate(&hdop_only).is_ok());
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
    // Five polls end on the first good fix: the streak is 1 of 2, and the
    // last rejection is the 35.8 m first fix.
    let sim = SimModem::new(SimConfig {
        gnss_reports: &REPORTS,
        ..SimConfig::DEFAULT
    });
    let mut gnss = block_on(idle(&sim).start_gnss()).unwrap();
    assert_eq!(
        block_on(gnss.acquire_fix(&GnssCriteria::DEFAULT, 5_000)),
        Err(ModemError::NoFix {
            last_rejection: Some(FixRejection::PoorAccuracy)
        })
    );

    // Six polls: engine off, no fix twice, 35.8 m rejected, then 22.3 m and
    // 15.9 m in a row.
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

fn idle(
    sim: &SimModem,
) -> crate::modem::Modem<crate::sim::SimUart<'_>, crate::sim::SimControl<'_>, Idle> {
    block_on(Modem::new(sim.uart(), sim.control()).power_on()).unwrap()
}

fn transcript(sim: &SimModem) -> String {
    let mut buf = [0_u8; crate::sim::SIM_TRANSCRIPT_CAPACITY];
    let len = sim.transcript(&mut buf);
    String::from_utf8_lossy(&buf[..len]).into_owned()
}

const POOR_HDOP: &str =
    "1,1,20261214143001.000,-34.600000,-58.300000,25.000,0.000,0.0,1,,4.5,5.0,3.0,,12,9,,,38,,";
const GOOD_1: &str =
    "1,1,20261214143002.000,-34.603700,-58.381600,25.500,4.500,0.0,1,,1.1,1.6,1.2,,12,9,,,38,,";
const GOOD_2: &str =
    "1,1,20261214143003.000,-34.603702,-58.381601,25.400,4.500,0.0,1,,1.0,1.6,1.2,,12,9,,,38,,";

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
    assert_eq!(transcript(&sim), "AT+CFUN=0\nAT+CGNSPWR=1\n");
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
        if expected == ModemError::Timeout {
            assert_eq!(
                snapshot.now_ms - before,
                u64::from(crate::modem::CFUN_TIMEOUT_MS),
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
