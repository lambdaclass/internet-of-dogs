//! Serving-cell tests. The captures are from firmware `1951B17SIM7080` with
//! every identity replaced by a synthetic one.

use std::format;
use std::string::{String, ToString};

use embassy_futures::block_on;

use super::*;
use crate::cellular::CellularConfig;
use crate::sim::{SimConfig, SimControl, SimModem, SimReply, SimUart};

const HEADER: &str = "1,1,1,LTE CAT-M1";
/// Bench capture, serving cell only: MNC `07`, unknown transmit power `255`.
const SERVING: &str = r#"0,"9260,69,-103,-67,-20,-11,12345,1000001,722,07,255""#;
/// `AT+CPSI?` once settled.
const CPSI_SETTLED: &str = "LTE CAT-M1,Online,722-07,0x3039,1000001,69,EUTRAN-BAND28,9260,3,3,\
                            -20,-103,-67,-11";
/// `AT+CPSI?` right after the PDP context came up.
const CPSI_UNSETTLED: &str =
    "LTE CAT-M1,Online,722-07,0x3039,1000001,0,EUTRAN-BAND1,9260,3,3,0,0,125,0";

fn signal(rsrp: i16, rsrq: i16, rssi: i16, sinr: i16) -> CellSignal {
    CellSignal::new(Some(rsrp), Some(rsrq), Some(rssi), Some(sinr))
}

/// The cell of every capture above, without measurements.
fn identity() -> CellInfo {
    CellInfo::new(CellRat::LteCatM, 722, 7, 12_345, 1_000_001).unwrap()
}

/// The cell of [`SERVING`] and [`CPSI_SETTLED`].
fn bench_cell() -> CellInfo {
    identity()
        .with_channel(Some(69), Some(9260))
        .with_signal(signal(-103, -20, -67, -11))
}

/// What [`CengReport`] makes of the lines of one answer.
fn report(lines: &[&str]) -> Option<CellInfo> {
    let mut report = CengReport::default();
    for line in lines {
        report.take(line);
    }
    report.cell
}

// `AT+CENG?` ----------------------------------------------------------------------

#[test]
fn ceng_header_names_the_technology() {
    assert_eq!(parse_ceng_header(HEADER), Some((1, CellRat::LteCatM)));
    for (mode, rat) in [
        ("LTE NB-IOT", CellRat::NbIot),
        ("LTE CAT-NB1", CellRat::NbIot),
        ("LTE", CellRat::Lte),
        ("GSM", CellRat::Gsm),
        ("lte cat-m1", CellRat::LteCatM),
    ] {
        assert_eq!(
            parse_ceng_header(&format!("1,1,7,{mode}")),
            Some((7, rat)),
            "{mode}"
        );
    }
}

#[test]
fn ceng_header_without_service_or_cells_is_none() {
    for rest in [
        "1,1,0,NO SERVICE",
        "1,1,1,NO SERVICE",
        "1,1,0,LTE CAT-M1",
        "1,1,1,WCDMA",
        "1,1,1,",
        "1,1,1",
        "1,1,x,LTE CAT-M1",
        "x,1,1,LTE CAT-M1",
        SERVING,
        "",
    ] {
        assert_eq!(parse_ceng_header(rest), None, "{rest:?}");
    }
}

#[test]
fn ceng_serving_reads_the_bench_capture() {
    let cell = parse_ceng_serving(SERVING, CellRat::LteCatM).unwrap();
    assert_eq!(cell, bench_cell());
    // Field by field: the order on the wire is RSRP, RSSI, RSRQ, SINR, and
    // both identifiers are decimal.
    assert_eq!((cell.mcc(), cell.mnc()), (722, 7), "leading zero of 07");
    assert_eq!((cell.tac(), cell.cell_id()), (12_345, 1_000_001));
    assert_eq!((cell.earfcn(), cell.pci()), (Some(9260), Some(69)));
    let signal = cell.signal();
    assert_eq!(
        (signal.rsrp(), signal.rssi(), signal.rsrq(), signal.sinr()),
        (Some(-103), Some(-67), Some(-20), Some(-11))
    );
    assert!(cell.neighbors().is_empty());
}

#[test]
fn ceng_serving_tolerates_hexadecimal_identifiers() {
    let hex = r#"0,"9260,69,-103,-67,-20,-11,0x3039,0XF4241,722,07,255""#;
    assert_eq!(
        parse_ceng_serving(hex, CellRat::LteCatM),
        Some(bench_cell())
    );
}

#[test]
fn ceng_serving_drops_unknown_measurements_but_keeps_the_cell() {
    let all_unknown = r#"0,"262144,504,255,255,255,255,12345,1000001,722,07,255""#;
    assert_eq!(
        parse_ceng_serving(all_unknown, CellRat::LteCatM),
        Some(identity())
    );
    // Each one alone, just out of range, malformed or empty.
    for bad in ["-157", "-39", "255", "x", "", "99999999999"] {
        let line = format!(r#"0,"9260,69,{bad},-67,-20,-11,12345,1000001,722,07,255""#);
        let cell = parse_ceng_serving(&line, CellRat::LteCatM).unwrap();
        assert_eq!(cell.signal().rsrp(), None, "{bad:?}");
        assert_eq!(cell.signal().rssi(), Some(-67), "{bad:?}");
        assert_eq!(cell.pci(), Some(69), "{bad:?}");
    }
}

#[test]
fn ceng_serving_needs_a_valid_identity() {
    for rest in [
        // Out of range: TAC, cell id, MCC, MNC.
        r#"0,"9260,69,-103,-67,-20,-11,65536,1000001,722,07,255""#,
        r#"0,"9260,69,-103,-67,-20,-11,12345,268435456,722,07,255""#,
        r#"0,"9260,69,-103,-67,-20,-11,12345,1000001,1000,07,255""#,
        r#"0,"9260,69,-103,-67,-20,-11,12345,1000001,722,1000,255""#,
        // Not numbers, or missing.
        r#"0,"9260,69,-103,-67,-20,-11,-1,1000001,722,07,255""#,
        r#"0,"9260,69,-103,-67,-20,-11,ABCD,1000001,722,07,255""#,
        r#"0,"9260,69,-103,-67,-20,-11,0x,1000001,722,07,255""#,
        r#"0,"9260,69,-103,-67,-20,-11,12345,,722,07,255""#,
        r#"0,"9260,69,-103,-67,-20,-11,12345,1000001,722""#,
        r#"0,"9260,69,-103,-67,-20,-11""#,
        // Not a serving-cell line.
        r#"1,"9260,69,-103,-67,-20,-11,12345,1000001,722,07,255""#,
        "0,9260,69,-103,-67,-20,-11,12345,1000001,722,07,255",
        r#"0,"9260,69,-103,-67,-20,-11,12345,1000001,722,07,255"#,
        r#"0,""#,
        r#"0,"""#,
        HEADER,
        "0",
        "",
    ] {
        assert_eq!(parse_ceng_serving(rest, CellRat::Lte), None, "{rest:?}");
    }
}

#[test]
fn ceng_neighbor_reads_the_same_radio_fields() {
    let neighbor = parse_ceng_neighbor(r#"1,"9260,70,-108,-72,-22,-14""#).unwrap();
    assert_eq!(
        Some(neighbor),
        CellNeighbor::new(9260, 70, signal(-108, -22, -72, -14))
    );
    assert_eq!((neighbor.earfcn(), neighbor.pci()), (9260, 70));
    // Unknown measurements are left out one by one.
    assert_eq!(
        parse_ceng_neighbor(r#"6,"2175,301,255,255,255,255""#),
        CellNeighbor::new(2175, 301, CellSignal::UNKNOWN)
    );
}

#[test]
fn ceng_neighbor_needs_an_index_a_channel_and_a_pci() {
    for rest in [
        r#"0,"9260,70,-108,-72,-22,-14""#,
        r#"7,"9260,70,-108,-72,-22,-14""#,
        r#"1,"262144,70,-108,-72,-22,-14""#,
        r#"1,"9260,504,-108,-72,-22,-14""#,
        r#"1,",70,-108,-72,-22,-14""#,
        r#"1,"9260,70,-108""#,
        "1,9260,70,-108,-72,-22,-14",
        "1",
        "",
    ] {
        assert_eq!(parse_ceng_neighbor(rest), None, "{rest:?}");
    }
}

#[test]
fn a_report_collects_the_serving_cell_and_up_to_six_neighbors() {
    assert_eq!(report(&[HEADER, SERVING]), Some(bench_cell()));

    let neighbors: [String; 8] =
        core::array::from_fn(|i| format!(r#"{},"9260,{},-108,-72,-22,-14""#, i + 1, 70 + i));
    for reported in 1..=neighbors.len() {
        let header = format!("1,1,{},LTE CAT-M1", reported + 1);
        let mut lines = std::vec![header.as_str(), SERVING];
        lines.extend(neighbors[..reported].iter().map(String::as_str));
        let cell = report(&lines).unwrap();
        let kept: std::vec::Vec<u16> = cell.neighbors().iter().map(CellNeighbor::pci).collect();
        let expected: std::vec::Vec<u16> = (70..76).take(reported).collect();
        assert_eq!(kept, expected, "{reported} neighbors reported");
        assert_eq!(cell.summary().neighbors, reported.min(MAX_CELL_NEIGHBORS));
    }
}

#[test]
fn a_report_skips_lines_it_cannot_use() {
    let good = r#"2,"9260,71,-108,-72,-22,-14""#;
    let cell = report(&[HEADER, SERVING, r#"1,"bad""#, good, "", "junk"]).unwrap();
    assert_eq!(cell.neighbors().len(), 1);
    // Nothing without service, a header or a usable serving cell: a neighbor
    // alone has no identity.
    assert_eq!(report(&["1,1,0,NO SERVICE"]), None);
    assert_eq!(report(&["1,1,0,NO SERVICE", SERVING]), None);
    assert_eq!(report(&[SERVING]), None);
    assert_eq!(report(&[HEADER, good]), None);
    assert_eq!(report(&[]), None);
}

#[test]
fn pushing_beyond_six_neighbors_is_ignored() {
    let mut cell = identity();
    for pci in 0..10 {
        cell.push_neighbor(CellNeighbor::new(1, pci, CellSignal::UNKNOWN).unwrap());
    }
    assert_eq!(cell.neighbors().len(), MAX_CELL_NEIGHBORS);
    assert_eq!(cell.neighbors().last().map(CellNeighbor::pci), Some(5));
}

// `AT+CPSI?` ----------------------------------------------------------------------

#[test]
fn cpsi_reads_a_settled_answer_like_ceng() {
    // RSRQ, RSRP, RSSI, SINR on the wire, and a hexadecimal TAC beside a
    // decimal cell id: the same cell as the `+CENG` capture.
    assert_eq!(parse_cpsi(CPSI_SETTLED), Some(bench_cell()));
}

#[test]
fn cpsi_keeps_only_the_identity_of_an_unsettled_answer() {
    let cell = parse_cpsi(CPSI_UNSETTLED).unwrap();
    assert_eq!(cell, identity().with_channel(None, Some(9260)));
    assert_eq!(cell.signal(), &CellSignal::UNKNOWN);
}

#[test]
fn a_cpsi_answer_with_only_some_zeroes_is_not_a_placeholder() {
    // PCI 0 is a real cell; RSRQ 0 dB is within bounds.
    let line = "LTE CAT-M1,Online,722-07,0x3039,1000001,0,EUTRAN-BAND28,9260,3,3,0,-103,-67,0";
    assert_eq!(
        parse_cpsi(line),
        Some(
            identity()
                .with_channel(Some(0), Some(9260))
                .with_signal(signal(-103, 0, -67, 0))
        )
    );
}

#[test]
fn cpsi_needs_service_and_a_valid_identity() {
    for rest in [
        "NO SERVICE,Online",
        "LTE CAT-M1,Online",
        "LTE CAT-M1,Online,72207,0x3039,1000001,69,EUTRAN-BAND28,9260,3,3,-20,-103,-67,-11",
        "LTE CAT-M1,Online,1000-07,0x3039,1000001,69,EUTRAN-BAND28,9260,3,3,-20,-103,-67,-11",
        "LTE CAT-M1,Online,722-07,0x10000,1000001,69,EUTRAN-BAND28,9260,3,3,-20,-103,-67,-11",
        "LTE CAT-M1,Online,722-07,0xZZ,1000001,69,EUTRAN-BAND28,9260,3,3,-20,-103,-67,-11",
        "LTE CAT-M1,Online,722-07,0x3039,268435456,69,EUTRAN-BAND28,9260,3,3,-20,-103,-67,-11",
        "",
    ] {
        assert_eq!(parse_cpsi(rest), None, "{rest:?}");
    }
    // Cut short after the identity: the rest is unknown.
    assert_eq!(
        parse_cpsi("LTE CAT-M1,Online,722-07,0x3039,1000001"),
        Some(identity())
    );
}

// Types ---------------------------------------------------------------------------

#[test]
fn constructors_enforce_the_protocol_bounds() {
    assert!(CellInfo::new(CellRat::Gsm, 999, 999, u16::MAX, 268_435_455).is_some());
    assert!(CellInfo::new(CellRat::Gsm, 1000, 0, 0, 0).is_none());
    assert!(CellInfo::new(CellRat::Gsm, 0, 1000, 0, 0).is_none());
    assert!(CellInfo::new(CellRat::Gsm, 0, 0, 0, 268_435_456).is_none());

    let cell = identity().with_channel(Some(503), Some(262_143));
    assert_eq!((cell.pci(), cell.earfcn()), (Some(503), Some(262_143)));
    let cell = identity().with_channel(Some(504), Some(262_144));
    assert_eq!((cell.pci(), cell.earfcn()), (None, None));

    for (low, high) in [
        (signal(-156, -34, -120, -30), signal(-157, -35, -121, -31)),
        (signal(-40, 3, -20, 40), signal(-39, 4, -19, 41)),
    ] {
        assert!(low.rsrp().is_some() && low.rsrq().is_some());
        assert!(low.rssi().is_some() && low.sinr().is_some());
        assert_eq!(high, CellSignal::UNKNOWN);
    }
}

#[test]
fn logs_never_carry_the_identity() {
    let mut cell = bench_cell();
    let debug = format!("{cell:?}");
    assert!(!debug.contains("12345") && !debug.contains("1000001"));
    assert!(!debug.contains("tac") && !debug.contains("cell_id"));
    assert!(debug.contains("LteCatM"), "{debug}");

    assert_eq!(
        cell.summary().to_string(),
        "lte_cat_m rsrp=-103 neighbors=0"
    );
    cell.push_neighbor(CellNeighbor::new(9260, 70, CellSignal::UNKNOWN).unwrap());
    let cell = cell.with_signal(CellSignal::UNKNOWN);
    assert_eq!(cell.summary().to_string(), "lte_cat_m rsrp=? neighbors=1");
}

// Driver --------------------------------------------------------------------------

type Attached<'a> = Modem<SimUart<'a>, SimControl<'a>, CellularActive>;

fn attached<'a>(sim: &'a SimModem<'a>) -> Attached<'a> {
    let off = Modem::new(sim.uart(), sim.control());
    let idle = block_on(off.power_on()).ok().unwrap();
    let config = CellularConfig::new("iot.test");
    block_on(idle.attach_cellular(&config)).ok().unwrap().0
}

/// Reads the cell; also returns the `AT+CENG`/`AT+CPSI` commands it took.
fn read<'a>(sim: &'a SimModem<'a>) -> (Option<CellInfo>, String) {
    let mut modem = attached(sim);
    let cell = block_on(modem.read_cell_info());
    assert!(!sim.snapshot().engineering_mode, "left on");
    // Usable afterwards.
    assert_eq!(block_on(modem.signal_quality()), Ok(Some(-73)));
    let mut buf = [0_u8; crate::sim::SIM_TRANSCRIPT_CAPACITY];
    let len = sim.transcript(&mut buf);
    let commands = String::from_utf8_lossy(&buf[..len])
        .lines()
        .filter_map(|line| line.strip_prefix("AT+C"))
        .filter(|line| line.starts_with("ENG") || line.starts_with("PSI"))
        .collect::<std::vec::Vec<_>>()
        .join(" ");
    (cell, commands)
}

#[test]
fn read_cell_info_asks_engineering_mode_first() {
    let sim = SimModem::new(SimConfig {
        cell_ceng: Some(&[
            "1,1,2,LTE CAT-M1",
            SERVING,
            r#"1,"9260,70,-108,-72,-22,-14""#,
        ]),
        cell_cpsi: Some(CPSI_UNSETTLED),
        ..SimConfig::DEFAULT
    });
    let (cell, commands) = read(&sim);
    let mut expected = bench_cell();
    expected.push_neighbor(CellNeighbor::new(9260, 70, signal(-108, -22, -72, -14)).unwrap());
    assert_eq!(cell, Some(expected));
    assert_eq!(commands, "ENG=1,1 ENG? ENG=0");
}

#[test]
fn read_cell_info_falls_back_to_cpsi() {
    // No service in the report.
    let sim = SimModem::new(SimConfig {
        cell_cpsi: Some(CPSI_SETTLED),
        ..SimConfig::DEFAULT
    });
    let (cell, commands) = read(&sim);
    assert_eq!(cell, Some(bench_cell()));
    assert_eq!(commands, "ENG=1,1 ENG? ENG=0 PSI?");

    // No such command, or a query that fails: the mode is still turned off.
    for (faults, expected) in [
        (
            &[("AT+CENG", SimReply::Error)] as &'static [_],
            "ENG=1,1 PSI?",
        ),
        (&[("AT+CENG?", SimReply::Error)], "ENG=1,1 ENG? ENG=0 PSI?"),
    ] {
        let sim = SimModem::new(SimConfig {
            cell_ceng: Some(&[HEADER, SERVING]),
            cell_cpsi: Some(CPSI_SETTLED),
            faults,
            ..SimConfig::DEFAULT
        });
        let (cell, commands) = read(&sim);
        assert_eq!(cell, Some(bench_cell()), "{expected}");
        assert_eq!(commands, expected);
    }
}

#[test]
fn read_cell_info_gives_up_on_silence_and_without_service() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    assert_eq!(read(&sim).0, None);

    let sim = SimModem::new(SimConfig {
        cell_cpsi: Some(CPSI_SETTLED),
        faults: &[("AT+CENG?", SimReply::Silent)],
        ..SimConfig::DEFAULT
    });
    let (cell, commands) = read(&sim);
    assert_eq!(cell, None);
    assert_eq!(commands, "ENG=1,1 ENG? ENG=0", "not asked any further");
}
