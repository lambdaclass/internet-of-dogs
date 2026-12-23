//! Line splitting and redaction, over scripted bytes and over the real
//! `ModemSession` on the simulated modem.

use core::cell::RefCell;
use std::string::{String, ToString};
use std::vec::Vec;

use embassy_futures::block_on;
use embedded_io_async::{ErrorType, Read, Write};
use proptest::prelude::*;
use tracker_core::UploadOutcome;
use tracker_core::ports::{PositionSource, TelemetryUplink};

use super::Direction::{Rx, Tx};
use super::*;
use crate::sim::{SimConfig, SimModem, SimUart};
use crate::{
    CellularConfig, HttpEndpoint, Modem, ModemSession, ModemSlot, SessionSettings, TlsConfig,
};

const TOKEN: &str = "ptk_supersecret123456";
/// `TOKEN` without its public prefix.
const SECRET: &str = "supersecret123456";

type Lines = Vec<(Direction, String)>;

/// The lines reported for `chunks`, each one `feed` call.
fn trace<'a>(chunks: impl IntoIterator<Item = (Direction, &'a [u8])>) -> Lines {
    let mut tracer = LineTracer::new();
    let mut lines = Lines::new();
    for (direction, bytes) in chunks {
        tracer.feed(direction, bytes, |direction, line| {
            lines.push((direction, line.to_string()));
        });
    }
    lines
}

/// The one line reported for `line` + `\r`.
fn trace_one(line: &str) -> String {
    let mut lines = trace([(Tx, line.as_bytes()), (Tx, b"\r".as_slice())]);
    assert_eq!(lines.len(), 1, "{lines:?}");
    lines.remove(0).1
}

fn text(lines: &Lines) -> String {
    lines.iter().map(|(_, line)| line.as_str()).collect()
}

#[test]
fn ordinary_traffic_is_verbatim() {
    for line in [
        "AT",
        "AT+CGNSXTRA",
        "+CGNSXTRA: -2",
        "AT+CGNSCOLD",
        "AT+CSQ",
        "+CSQ: 99,99",
        "AT+SHCONN",
        "AT+SHAHEAD=\"Content-Type\",\"application/json\"",
        "AT+SHREQ=\"/api/v1/telemetry/batch\",3",
        "+SHREQ: \"POST\",201,642",
        "AT+SHREAD=0,512",
        "+CGNSINF: 1,1,20261222143000.000,-34.603700,-58.381600,25.500,0.00,,0,,1.2,1.5,0.9,,8,,4.5,6.0",
        "+CME ERROR: 14",
    ] {
        assert_eq!(trace_one(line), line);
    }
}

#[test]
fn lines_end_at_either_terminator_and_empty_ones_are_skipped() {
    let lines = trace([
        (Tx, b"AT+CSQ".as_slice()),
        (Tx, b"\r"),
        (Rx, b"\r\n+CSQ: 2"),
        (Rx, b"0,99\r\n\r\nOK\r\n"),
        (Tx, b"AT\r"),
    ]);
    assert_eq!(
        lines,
        [
            (Tx, "AT+CSQ".to_string()),
            (Rx, "+CSQ: 20,99".to_string()),
            (Rx, "OK".to_string()),
            (Tx, "AT".to_string()),
        ]
    );
}

#[test]
fn a_direction_change_reports_the_prompt_before_the_body() {
    let lines = trace([
        (Tx, b"AT+SHBOD=14,10000\r".as_slice()),
        (Rx, b"\r\n> "),
        // Nothing travelled: not a change of direction.
        (Tx, b""),
        (Tx, b"{\"fixes\":[{}]}"),
        (Rx, b"\r\nOK\r\n"),
    ]);
    assert_eq!(
        lines,
        [
            (Tx, "AT+SHBOD=14,10000".to_string()),
            (Rx, "> ".to_string()),
            (Tx, "{\"fixes\":[{}]}".to_string()),
            (Rx, "OK".to_string()),
        ]
    );
}

#[test]
fn unprintable_bytes_become_dots() {
    let lines = trace([(Rx, b"\0\xFF\x80RDY\tn\xC3\xB1\x7F\r\n".as_slice())]);
    assert_eq!(lines, [(Rx, "...RDY.n...".to_string())]);
}

#[test]
fn a_long_line_is_reported_in_full_buffers() {
    let body = "0123456789abcdef".repeat(40);
    let lines = trace([(Tx, body.as_bytes()), (Tx, b"\r")]);
    let lengths: Vec<usize> = lines.iter().map(|(_, line)| line.len()).collect();
    assert_eq!(lengths, [TRACE_LINE_LEN, TRACE_LINE_LEN, 128]);
    assert_eq!(text(&lines), body);

    // Exactly one buffer: no empty line after it.
    let exact = &body[..TRACE_LINE_LEN];
    assert_eq!(trace_one(exact), exact);
}

#[test]
fn secrets_are_replaced_to_the_end_of_the_line() {
    for (line, expected) in [
        (
            std::format!("AT+SHAHEAD=\"Authorization\",\"Bearer {TOKEN}\""),
            "AT+SHAHEAD=\"Authorization\",<redacted>",
        ),
        (
            std::format!("at+shahead=\"AUTHORIZATION\",\"BEARER {TOKEN}\""),
            "at+shahead=\"AUTHORIZATION\",<redacted>",
        ),
        (
            std::format!("authorization: Basic {SECRET}"),
            "authorization: <redacted>",
        ),
        (std::format!("x BeArEr {SECRET} y"), "x BeArEr <redacted>"),
        (std::format!("token={TOKEN}, more"), "token=<redacted>"),
        (std::format!("PTK_{SECRET}"), "<redacted>"),
        // A failed match must not hide the start of the real one.
        (std::format!("ptptk_{SECRET}"), "pt<redacted>"),
        (
            std::format!("authorizauthorization{SECRET}"),
            "authorizauthorization: <redacted>",
        ),
    ] {
        assert_eq!(trace_one(&line), expected, "{line}");
        // The modem may echo it.
        let echoed = trace([(Rx, line.as_bytes()), (Rx, b"\r\n")]);
        assert_eq!(echoed, [(Rx, expected.to_string())], "{line}");
    }
}

#[test]
fn the_line_after_a_secret_is_shown() {
    let header = std::format!("AT+SHAHEAD=\"Authorization\",\"Bearer {TOKEN}\"\r");
    let lines = trace([
        (Tx, header.as_bytes()),
        (Rx, b"\r\nOK\r\n"),
        (Tx, b"AT+SHBOD=2,10000\r"),
    ]);
    assert_eq!(
        lines,
        [
            (Tx, "AT+SHAHEAD=\"Authorization\",<redacted>".to_string()),
            (Rx, "OK".to_string()),
            (Tx, "AT+SHBOD=2,10000".to_string()),
        ]
    );
}

/// Every alignment of a secret against the end of the buffer.
#[test]
fn a_full_buffer_never_exposes_a_secret() {
    for secret in [
        std::format!("\"Authorization\",\"Bearer {TOKEN}\""),
        std::format!("Bearer {SECRET}"),
        TOKEN.to_string(),
    ] {
        for padding in 0..=TRACE_LINE_LEN + 1 {
            // Longer than the buffer by itself, whatever the padding.
            let line = "x".repeat(padding) + &secret + &SECRET.repeat(20);
            let lines = trace([(Tx, line.as_bytes()), (Tx, b"\r")]);
            let shown = text(&lines);
            assert!(shown.starts_with(&"x".repeat(padding)), "{shown}");
            assert!(shown.ends_with("<redacted>"), "{padding}: {shown}");
            assert!(!shown.contains("super"), "{padding}: {shown}");
        }
    }
}

/// A command cut short by its deadline: the modem speaks, then the rest of
/// the line (or the next command, on the same line for the modem) follows.
#[test]
fn a_direction_change_never_exposes_the_rest_of_a_secret() {
    for (line, marker) in [
        (
            std::format!("AT+SHAHEAD=\"Authorization\",\"Bearer {TOKEN}\""),
            "Authorization",
        ),
        (std::format!("x Bearer {SECRET}"), "Bearer "),
        (std::format!("x{TOKEN}"), "ptk_"),
    ] {
        let marker_end = line.find(marker).unwrap() + marker.len();
        for cut in 1..line.len() {
            let (head, tail) = line.split_at(cut);
            let lines = trace([
                (Tx, head.as_bytes()),
                (Rx, b"\r\nRDY\r\n"),
                (Tx, tail.as_bytes()),
                (Tx, b"\rAT\r"),
            ]);
            let shown = text(&lines);
            assert!(!shown.contains("super"), "{shown}");
            assert!(!shown.contains("secret"), "{shown}");
            assert!(shown.contains("<redacted"), "{shown}");
            assert_eq!(lines.last(), Some(&(Tx, "AT".to_string())), "{shown}");
            if cut >= marker_end {
                assert_eq!(lines[2], (Tx, "<redacted-continuation>".to_string()));
            }
        }
    }
}

proptest! {
    #[test]
    fn any_traffic_is_printable_and_leaks_nothing(
        before in proptest::collection::vec(any::<u8>(), 0..600),
        chunk in 1_usize..300,
        prefix in prop_oneof![Just("ptk_"), Just("Bearer "), Just("AUTHORIZATION: ")],
    ) {
        // A secret made of a byte the noise cannot contain.
        let mut wire: Vec<u8> = before.iter().map(|byte| if *byte == b'~' { 0 } else { *byte }).collect();
        wire.extend_from_slice(prefix.as_bytes());
        wire.extend_from_slice(&[b'~'; 300]);
        let mut tracer = LineTracer::new();
        for bytes in wire.chunks(chunk) {
            tracer.feed(Tx, bytes, |_, line| {
                assert!(!line.is_empty() && line.len() <= TRACE_LINE_LEN);
                assert!(line.bytes().all(|byte| matches!(byte, 0x20..=0x7E)), "{line}");
                assert!(!line.contains('~'), "{line}");
            });
            // The tracer itself never holds the secret either.
            assert!(!tracer.text.contains(&b'~') && !tracer.tx.window.contains(&b'~'));
        }
    }
}

/// The board's `TracedUart`, over the simulated UART.
struct TracedSimUart<'a> {
    uart: SimUart<'a>,
    tracer: LineTracer,
    lines: &'a RefCell<Lines>,
}

impl TracedSimUart<'_> {
    fn trace(&mut self, direction: Direction, bytes: &[u8]) {
        self.tracer.feed(direction, bytes, |direction, line| {
            self.lines.borrow_mut().push((direction, line.to_string()));
        });
    }
}

impl<'a> ErrorType for TracedSimUart<'a> {
    type Error = <SimUart<'a> as ErrorType>::Error;
}

impl Read for TracedSimUart<'_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
        let len = self.uart.read(buf).await?;
        self.trace(Rx, &buf[..len]);
        Ok(len)
    }
}

impl Write for TracedSimUart<'_> {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
        let len = self.uart.write(buf).await?;
        self.trace(Tx, &buf[..len]);
        Ok(len)
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        self.uart.flush().await
    }
}

/// A fix and an upload through the production `ModemSession`.
#[test]
fn a_modem_session_trace_is_complete_and_redacted() {
    let sim = SimModem::new(SimConfig {
        xtra_stalled: true,
        ..SimConfig::DEFAULT
    });
    let lines = RefCell::new(Lines::new());
    let uart = TracedSimUart {
        uart: sim.uart(),
        tracer: LineTracer::new(),
        lines: &lines,
    };
    let slot = RefCell::new(ModemSlot::Off(Modem::new(uart, sim.control())));
    let endpoint = HttpEndpoint {
        base_url: "https://api.internet-of-dogs.test",
        tls: TlsConfig::Tls12 {
            ca_cert_name: "ca.pem",
        },
        bearer_token: Some(TOKEN),
    };
    let session = ModemSession::new(
        &slot,
        SessionSettings::new([7; 16], endpoint, CellularConfig::new("iot.test")),
    );
    let fix = block_on(session.position_source().acquire_fix(30)).unwrap();
    let response = block_on(session.uplink().upload(&[fix])).unwrap();
    assert_eq!(response.outcome, UploadOutcome::Accepted);
    assert!(sim.transcript_contains(TOKEN), "the modem got the token");

    let lines = lines.borrow();
    let shown: Vec<&str> = lines.iter().map(|(_, line)| line.as_str()).collect();
    assert!(
        !shown.iter().any(|line| line.contains(SECRET)),
        "{shown:#?}"
    );
    let mut rest = lines.iter();
    for (direction, start) in [
        (Tx, "AT+CGNSXTRA"),
        (Rx, "+CGNSXTRA: -2"),
        (Tx, "AT+CGNSCOLD"),
        (Tx, "AT+CGNSINF"),
        (Rx, "+CGNSINF: 1,1,"),
        (Tx, "AT+CSQ"),
        (Rx, "+CSQ: 20,"),
        (Tx, "AT+SHCONN"),
        (Rx, "OK"),
        (Tx, "AT+SHAHEAD=\"Authorization\",<redacted>"),
        (Rx, "OK"),
        (Tx, "AT+SHBOD="),
        (Rx, ">"),
        (Tx, "{"),
        (Tx, "AT+SHREQ=\"/api/v1/telemetry/batch\",3"),
        (Rx, "+SHREQ: \"POST\",201,"),
        (Tx, "AT+SHREAD=0,"),
        (Rx, "+SHREAD: "),
        (Rx, "{\"status\":\"stored\"}"),
        (Tx, "AT+SHDISC"),
    ] {
        assert!(
            rest.any(|(found, line)| *found == direction && line.starts_with(start)),
            "{direction:?} {start} missing (or out of order) in {shown:#?}"
        );
    }
}
