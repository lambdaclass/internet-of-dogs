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
}

// ---------------------------------------------------------------------------
// Transitions and acquisition on the simulated modem.
// ---------------------------------------------------------------------------

fn idle(
    sim: &SimModem,
) -> crate::modem::Modem<crate::sim::SimUart<'_>, crate::sim::SimControl<'_>, Idle> {
    block_on(Modem::new(sim.uart(), sim.control()).power_on()).unwrap()
}

const POOR_HDOP: &str =
    "1,1,20261214143001.000,-34.600000,-58.300000,25.000,0.000,0.0,1,,4.5,5.0,3.0,,12,9,,,38,,";
const GOOD_1: &str =
    "1,1,20261214143002.000,-34.603700,-58.381600,25.500,4.500,0.0,1,,1.1,1.6,1.2,,12,9,,,38,,";
const GOOD_2: &str =
    "1,1,20261214143003.000,-34.603702,-58.381601,25.400,4.500,0.0,1,,1.0,1.6,1.2,,12,9,,,38,,";

#[test]
fn start_gnss_powers_the_antenna_and_the_engine() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    let gnss = block_on(idle(&sim).start_gnss()).unwrap();
    assert_eq!(gnss.state(), StateKind::GnssActive);
    let snapshot = sim.snapshot();
    assert!(snapshot.antenna && snapshot.gnss_on);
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
