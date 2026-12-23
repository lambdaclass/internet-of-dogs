//! AT engine tests over a scripted byte stream.

use std::collections::VecDeque;
use std::string::{String, ToString};
use std::vec::Vec;

use embassy_futures::block_on;
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use proptest::prelude::*;

use super::*;

/// Serves pre-recorded modem output in chunks of at most `chunk` bytes and
/// records what the engine writes. An exhausted script reads as a transport
/// error, so a test can never hang.
struct Script {
    rx: VecDeque<u8>,
    chunk: usize,
    written: Vec<u8>,
}

impl Script {
    fn new(rx: &[u8], chunk: usize) -> Self {
        Self {
            rx: rx.iter().copied().collect(),
            chunk,
            written: Vec::new(),
        }
    }

    fn written(&self) -> String {
        String::from_utf8_lossy(&self.written).into_owned()
    }
}

impl ErrorType for Script {
    type Error = ErrorKind;
}

impl Read for Script {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, ErrorKind> {
        if self.rx.is_empty() {
            return Err(ErrorKind::TimedOut);
        }
        let count = buf.len().min(self.chunk).min(self.rx.len());
        for slot in &mut buf[..count] {
            *slot = self.rx.pop_front().unwrap();
        }
        Ok(count)
    }
}

impl Write for Script {
    async fn write(&mut self, buf: &[u8]) -> Result<usize, ErrorKind> {
        self.written.extend_from_slice(buf);
        Ok(buf.len())
    }

    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

fn run(
    engine: &mut AtEngine,
    script: &mut Script,
    command: &str,
    info: Info<'_>,
) -> (Result<(), ModemError>, Vec<String>) {
    let mut lines = Vec::new();
    let result = block_on(
        engine.command(script, command.as_bytes(), info, &mut |line| {
            lines.push(line.to_string())
        }),
    );
    (result, lines)
}

#[test]
fn final_result_codes() {
    assert_eq!(FinalResult::parse("OK"), Some(FinalResult::Ok));
    assert_eq!(FinalResult::parse(" ERROR "), Some(FinalResult::Error));
    assert_eq!(
        FinalResult::parse("+CME ERROR: 10"),
        Some(FinalResult::CmeError(10))
    );
    assert_eq!(
        FinalResult::parse("+CMS ERROR: 500"),
        Some(FinalResult::CmsError(500))
    );
    assert_eq!(
        FinalResult::parse("+CME ERROR: SIM not inserted"),
        Some(FinalResult::CmeError(FinalResult::NON_NUMERIC))
    );
    assert_eq!(FinalResult::parse("OKAY"), None);
    assert_eq!(FinalResult::parse("+CSQ: 1,2"), None);
    assert_eq!(FinalResult::Ok.into_result(), Ok(()));
    assert_eq!(
        FinalResult::CmeError(3).into_result(),
        Err(ModemError::CmeError(3))
    );
}

#[test]
fn classifies_lines() {
    assert_eq!(classify(b""), Line::Empty);
    assert_eq!(classify(b" \r\t"), Line::Empty);
    assert_eq!(classify(b"AT+CSQ\r"), Line::Echo);
    assert_eq!(classify(b"OK\r"), Line::Final(FinalResult::Ok));
    assert_eq!(classify(b"+CSQ: 1,2"), Line::Text("+CSQ: 1,2"));
    assert_eq!(classify(&[0xFF, 0xFE]), Line::Empty);
}

#[test]
fn simple_command_round_trip() {
    let mut engine = AtEngine::new();
    let mut script = Script::new(b"\r\nOK\r\n", 64);
    let (result, lines) = run(&mut engine, &mut script, "AT", Info::Ignore);
    assert_eq!(result, Ok(()));
    assert!(lines.is_empty());
    assert_eq!(script.written(), "AT\r");
    assert!(!engine.is_stale());
}

#[test]
fn info_lines_are_delivered_byte_by_byte() {
    for chunk in [1, 2, 3, 7, 128] {
        let mut engine = AtEngine::new();
        let mut script = Script::new(b"\r\n+CSQ: 20,99\r\n\r\nOK\r\n", chunk);
        let (result, lines) = run(&mut engine, &mut script, "AT+CSQ", Info::Prefixed("+CSQ:"));
        assert_eq!(result, Ok(()), "chunk {chunk}");
        assert_eq!(lines, ["+CSQ: 20,99"], "chunk {chunk}");
    }
}

#[test]
fn interleaved_urcs_are_captured_without_corrupting_the_response() {
    let mut engine = AtEngine::new();
    let mut script = Script::new(
        b"\r\n+APP PDP: 0,DEACTIVE\r\n\r\n+CSQ: 20,99\r\nRDY\r\n+CEREG: 5\r\n\r\nOK\r\n",
        5,
    );
    let (result, lines) = run(&mut engine, &mut script, "AT+CSQ", Info::Prefixed("+CSQ:"));
    assert_eq!(result, Ok(()));
    assert_eq!(lines, ["+CSQ: 20,99"]);
    assert!(engine.urcs().pdp_deactivated);
}

#[test]
fn prefixed_info_wins_over_urc_classification() {
    // `+CEREG:` is both a URC and the answer to `AT+CEREG?`.
    let mut engine = AtEngine::new();
    let mut script = Script::new(b"\r\n+CEREG: 0,1\r\n\r\nOK\r\n", 64);
    let (result, lines) = run(
        &mut engine,
        &mut script,
        "AT+CEREG?",
        Info::Prefixed("+CEREG:"),
    );
    assert_eq!(result, Ok(()));
    assert_eq!(lines, ["+CEREG: 0,1"]);
}

#[test]
fn cfun0_sim_power_down_line_before_ok_is_dropped() {
    // A real SIM7080G (`1951B17SIM7080`) answering `AT+CFUN=0`, then the
    // `+CEREG: 0` URC that followed it, and the next command's `OK`.
    for chunk in [1, 3, 64] {
        let mut engine = AtEngine::new();
        let mut script = Script::new(
            b"\r\n+CPIN: NOT READY\r\n\r\nOK\r\n\r\n+CEREG: 0\r\n\r\nOK\r\n",
            chunk,
        );
        let (result, lines) = run(&mut engine, &mut script, "AT+CFUN=0", Info::Ignore);
        assert_eq!(result, Ok(()), "chunk {chunk}");
        assert!(lines.is_empty(), "chunk {chunk}");
        assert!(!engine.is_stale());

        // The late URC does not disturb the next command.
        let (result, _) = run(&mut engine, &mut script, "AT+CGNSPWR=1", Info::Ignore);
        assert_eq!(result, Ok(()), "chunk {chunk}");
    }
    // Not to be mistaken for the `+CPIN: READY` URC.
    assert_eq!(Urc::parse("+CPIN: NOT READY"), None);
}

#[test]
fn echo_and_boot_garbage_are_dropped() {
    let mut engine = AtEngine::new();
    let mut script = Script::new(
        b"\0\xFF\xFE\x80\0garbage\r\nAT+CSQ\r\r\n+CSQ: 5,0\r\n\r\nOK\r\n",
        3,
    );
    let (result, lines) = run(&mut engine, &mut script, "AT+CSQ", Info::Prefixed("+CSQ:"));
    assert_eq!(result, Ok(()));
    assert_eq!(lines, ["+CSQ: 5,0"]);
}

#[test]
fn error_finals_map_to_typed_errors() {
    for (response, expected) in [
        (&b"\r\nERROR\r\n"[..], ModemError::CommandFailed),
        (b"\r\n+CME ERROR: 10\r\n", ModemError::CmeError(10)),
        (b"\r\n+CMS ERROR: 500\r\n", ModemError::CmsError(500)),
    ] {
        let mut engine = AtEngine::new();
        let mut script = Script::new(response, 64);
        let (result, _) = run(&mut engine, &mut script, "AT+X", Info::Ignore);
        assert_eq!(result, Err(expected));
        assert!(!engine.is_stale(), "a final result resynchronises");
    }
}

#[test]
fn leftover_bytes_stay_buffered_for_the_next_command() {
    let mut engine = AtEngine::new();
    let mut script = Script::new(b"\r\nOK\r\n\r\n+CSQ: 1,1\r\n\r\nOK\r\n", 128);
    assert_eq!(run(&mut engine, &mut script, "AT", Info::Ignore).0, Ok(()));
    let (result, lines) = run(&mut engine, &mut script, "AT+CSQ", Info::Prefixed("+CSQ:"));
    assert_eq!(result, Ok(()));
    assert_eq!(lines, ["+CSQ: 1,1"]);
}

#[test]
fn overlong_line_is_drained_and_reported() {
    let mut engine = AtEngine::new();
    let mut rx = b"\r\n".to_vec();
    rx.extend(std::iter::repeat_n(b'X', LINE_BUF_LEN + 100));
    rx.extend_from_slice(b"\r\n\r\nOK\r\n");
    let mut script = Script::new(&rx, 16);
    let (result, _) = run(&mut engine, &mut script, "AT+X", Info::Ignore);
    assert_eq!(result, Err(ModemError::LineTooLong));
    assert!(engine.is_stale(), "the final result is still in flight");
    // The stream stays line-synchronised: the late OK reads as a line.
    assert_eq!(
        block_on(engine.read_event(&mut script, None)),
        Ok(Event::Line)
    );
    assert_eq!(classify(engine.current()), Line::Empty);
    assert_eq!(
        block_on(engine.read_event(&mut script, None)),
        Ok(Event::Line)
    );
    assert_eq!(classify(engine.current()), Line::Final(FinalResult::Ok));
}

#[test]
fn line_of_exactly_the_buffer_size_fits() {
    let mut engine = AtEngine::new();
    let mut rx = b"\r\n".to_vec();
    rx.extend(std::iter::repeat_n(b'Y', LINE_BUF_LEN));
    rx.extend_from_slice(b"\n\r\nOK\r\n");
    let mut script = Script::new(&rx, 64);
    let (result, lines) = run(&mut engine, &mut script, "AT+X", Info::Prefixed("Y"));
    assert_eq!(result, Ok(()));
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].len(), LINE_BUF_LEN);
}

#[test]
fn data_prompt_is_detected_without_a_line_terminator() {
    for chunk in [1, 64] {
        let mut engine = AtEngine::new();
        let mut script = Script::new(b"\r\n> \r\nOK\r\n", chunk);
        let result = block_on(engine.command_with_payload(
            &mut script,
            b"AT+SHBOD=7,10000",
            Prompt::Data,
            b"{\"a\":1}",
        ));
        assert_eq!(result, Ok(()));
        assert_eq!(script.written(), "AT+SHBOD=7,10000\r{\"a\":1}");
    }
}

#[test]
fn download_prompt_is_detected() {
    let mut engine = AtEngine::new();
    let mut script = Script::new(b"\r\nDOWNLOAD\r\n\r\nOK\r\n", 3);
    let result = block_on(engine.command_with_payload(
        &mut script,
        b"AT+CFSWFILE=3,\"ca.pem\",0,4,10000",
        Prompt::Download,
        b"-----",
    ));
    assert_eq!(result, Ok(()));
    assert!(script.written().ends_with("\r-----"));
}

#[test]
fn payload_is_never_written_without_a_prompt() {
    for (response, expected) in [
        (&b"\r\nERROR\r\n"[..], ModemError::CommandFailed),
        (b"\r\n+CME ERROR: 3\r\n", ModemError::CmeError(3)),
        (b"\r\nOK\r\n", ModemError::UnexpectedResponse),
    ] {
        let mut engine = AtEngine::new();
        let mut script = Script::new(response, 64);
        let result = block_on(engine.command_with_payload(
            &mut script,
            b"AT+SHBOD=4,10000",
            Prompt::Data,
            b"BODY",
        ));
        assert_eq!(result, Err(expected));
        assert_eq!(script.written(), "AT+SHBOD=4,10000\r");
    }
}

#[test]
fn http_body_read_in_both_orders_stays_in_sync() {
    let responses: [&[u8]; 2] = [
        b"\r\nOK\r\n\r\n+SHREAD: 11\r\nhello\r\nworld\r\n",
        b"\r\n+SHREAD: 11\r\nhello\r\nworld\r\n\r\nOK\r\n",
    ];
    for response in responses {
        for chunk in [1, 4, 128] {
            let mut engine = AtEngine::new();
            let mut rx = response.to_vec();
            rx.extend_from_slice(b"\r\n+CSQ: 9,9\r\n\r\nOK\r\n");
            let mut script = Script::new(&rx, chunk);
            let mut body = Vec::new();
            let read = block_on(engine.read_http_body_with(
                &mut script,
                b"AT+SHREAD=0,11",
                &mut |data| body.extend_from_slice(data),
            ));
            assert_eq!(read, Ok(11));
            assert_eq!(body, b"hello\r\nworl");
            let (result, lines) = run(&mut engine, &mut script, "AT+CSQ", Info::Prefixed("+CSQ:"));
            assert_eq!(result, Ok(()));
            assert_eq!(lines, ["+CSQ: 9,9"]);
        }
    }
}

#[test]
fn http_body_read_errors() {
    let mut engine = AtEngine::new();
    let mut script = Script::new(b"\r\nERROR\r\n", 64);
    assert_eq!(
        block_on(engine.read_http_body_with(&mut script, b"AT+SHREAD=0,8", &mut |_| {})),
        Err(ModemError::CommandFailed)
    );
    let mut engine = AtEngine::new();
    let mut script = Script::new(b"\r\nOK\r\n\r\n+SHREAD: lots\r\n", 64);
    assert_eq!(
        block_on(engine.read_http_body_with(&mut script, b"AT+SHREAD=0,8", &mut |_| {})),
        Err(ModemError::UnexpectedResponse)
    );
}

#[test]
fn wait_urc_skips_other_lines() {
    let mut engine = AtEngine::new();
    let mut script = Script::new(
        b"\r\nOK\r\nnoise\r\n+APP PDP: 0,ACTIVE\r\n+SHREQ: \"POST\",201,2\r\n",
        2,
    );
    let urc =
        block_on(engine.wait_urc(&mut script, &mut |urc| matches!(urc, Urc::HttpResponse(_))));
    assert_eq!(
        urc,
        Ok(Urc::HttpResponse(crate::urc::HttpResult {
            status: 201,
            data_len: 2
        }))
    );
    assert_eq!(engine.urcs().pdp_active, Some(true));
}

#[test]
fn exhausted_transport_is_a_transport_error() {
    let mut engine = AtEngine::new();
    let mut script = Script::new(b"\r\nO", 64);
    let (result, _) = run(&mut engine, &mut script, "AT", Info::Ignore);
    assert_eq!(result, Err(ModemError::Transport));
    assert!(engine.is_stale());
}

#[test]
fn command_buffer_rejects_overflow_and_quoted_args_are_checked() {
    let long = "x".repeat(CMD_BUF_LEN);
    let error = CmdBuf::format(format_args!("AT+{long}")).err().unwrap();
    assert_eq!(
        std::string::ToString::to_string(&error),
        "AT command longer than the 320-byte buffer"
    );
    let cmd = CmdBuf::format(format_args!("AT+CSQ")).unwrap();
    assert_eq!(cmd.as_bytes(), b"AT+CSQ");
    assert_eq!(check_quoted_arg("x", "abc.def-1", 16), Ok(()));
    for bad in ["a\"b", "a\rb", "a\nb", "a\\b", "\u{e9}", "\0"] {
        assert_eq!(
            check_quoted_arg("x", bad, 16),
            Err(ModemError::InvalidArgument("x"))
        );
    }
    assert!(check_quoted_arg("x", "abcdef", 5).is_err());
}

/// A response transcript and the lines/URCs it must yield.
const INTERLEAVED: &[u8] = b"AT+CSQ\r\r\n+APP PDP: 0,ACTIVE\r\n\r\n+CSQ: 17,99\r\n\0\r\n+SHREQ: \"POST\",500,0\r\nSMS Ready\r\n\r\nOK\r\n";

proptest! {
    #[test]
    fn any_chunking_yields_the_same_result(chunk in 1_usize..=200) {
        let mut engine = AtEngine::new();
        let mut script = Script::new(INTERLEAVED, chunk);
        let (result, lines) = run(&mut engine, &mut script, "AT+CSQ", Info::Prefixed("+CSQ:"));
        prop_assert_eq!(result, Ok(()));
        prop_assert_eq!(lines, ["+CSQ: 17,99"]);
        let urcs = engine.urcs();
        prop_assert_eq!(urcs.pdp_active, Some(true));
        prop_assert_eq!(urcs.http_response.map(|r| r.status), Some(500));
    }

    #[test]
    fn arbitrary_garbage_before_ok_never_panics_and_resyncs(
        garbage in proptest::collection::vec(any::<u8>().prop_filter("no newline", |b| *b != b'\n'), 0..400),
        chunk in 1_usize..=64,
    ) {
        let mut rx = garbage.clone();
        rx.extend_from_slice(b"\r\nOK\r\n");
        let mut engine = AtEngine::new();
        let mut script = Script::new(&rx, chunk);
        let (result, _) = run(&mut engine, &mut script, "AT", Info::Ignore);
        let kept: Vec<u8> = garbage.iter().copied().filter(|b| is_text_byte(*b)).collect();
        let expected = match classify(&kept) {
            Line::Final(code) => code.into_result(),
            _ => Ok(()),
        };
        prop_assert_eq!(result, expected);
    }

    #[test]
    fn random_streams_never_panic(
        stream in proptest::collection::vec(any::<u8>(), 0..2048),
        chunk in 1_usize..=128,
    ) {
        let mut engine = AtEngine::new();
        let mut script = Script::new(&stream, chunk);
        let _ = run(&mut engine, &mut script, "AT", Info::Prefixed("+"));
        let mut script = Script::new(&stream, chunk);
        let _ = block_on(engine.read_http_body_with(&mut script, b"AT+SHREAD=0,16", &mut |_| {}));
        let mut script = Script::new(&stream, chunk);
        let _ = block_on(engine.command_with_payload(&mut script, b"AT+SHBOD=1,1", Prompt::Data, b"x"));
    }
}

// ---------------------------------------------------------------------------
// The line tap
// ---------------------------------------------------------------------------

std::thread_local! {
    /// What [`record_line`] saw: a tap is a plain `fn`, so it cannot capture.
    static TAPPED: std::cell::RefCell<Vec<(LineOrigin, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn record_line(origin: LineOrigin, line: &str) {
    TAPPED.with_borrow_mut(|lines| lines.push((origin, line.to_string())));
}

fn tapped() -> Vec<(LineOrigin, String)> {
    TAPPED.with_borrow_mut(std::mem::take)
}

fn tapped_engine() -> AtEngine {
    let mut engine = AtEngine::new();
    engine.set_tap(Some(record_line));
    engine
}

fn response(line: &str) -> (LineOrigin, String) {
    (LineOrigin::Response, line.to_string())
}

fn unsolicited(line: &str) -> (LineOrigin, String) {
    (LineOrigin::Unsolicited, line.to_string())
}

#[test]
fn the_tap_sees_every_received_line_and_nothing_sent() {
    let mut engine = tapped_engine();
    let mut script = Script::new(
        b"AT+CSQ\r\r\n+CPIN: READY\r\n\r\n+CSQ: 20,99\r\nnot a known line\r\nOK\r\n",
        5,
    );
    let (result, lines) = run(&mut engine, &mut script, "AT+CSQ", Info::Prefixed("+CSQ:"));
    assert_eq!(result, Ok(()));
    // The caller's view is the usual one.
    assert_eq!(lines, ["+CSQ: 20,99"]);
    // No echo, no blank line; the URC and the dropped line included.
    assert_eq!(
        tapped(),
        [
            response("+CPIN: READY"),
            response("+CSQ: 20,99"),
            response("not a known line"),
            response("OK"),
        ]
    );
}

#[test]
fn the_tap_keeps_the_verbose_error_text_the_result_drops() {
    let mut engine = tapped_engine();
    let mut script = Script::new(b"\r\n+CME ERROR: SIM not inserted\r\n", 64);
    let (result, _) = run(&mut engine, &mut script, "AT+CPIN?", Info::Ignore);
    assert_eq!(result, Err(ModemError::CmeError(FinalResult::NON_NUMERIC)));
    assert_eq!(tapped(), [response("+CME ERROR: SIM not inserted")]);
}

#[test]
fn the_tap_tells_unsolicited_lines_from_late_answers() {
    let mut engine = tapped_engine();
    let mut script = Script::new(b"\r\n+APP PDP: 0,ACTIVE\r\n", 64);
    let urc = block_on(engine.wait_urc(&mut script, &mut |_| true));
    assert_eq!(urc, Ok(Urc::PdpActive { context: 0 }));
    assert_eq!(tapped(), [unsolicited("+APP PDP: 0,ACTIVE")]);

    // A command cut short (here by the end of the script) leaves the engine
    // stale: what arrives next is its answer, until the caller resyncs.
    let mut script = Script::new(b"", 64);
    let (result, _) = run(&mut engine, &mut script, "AT+CGMM", Info::Ignore);
    assert_eq!(result, Err(ModemError::Transport));
    let mut script = Script::new(b"SIMCOM_SIM7080G\r\nOK\r\nRDY\r\n", 64);
    block_on(engine.drain_line(&mut script)).unwrap();
    block_on(engine.drain_line(&mut script)).unwrap();
    engine.resync();
    block_on(engine.drain_line(&mut script)).unwrap();
    assert_eq!(
        tapped(),
        [
            response("SIMCOM_SIM7080G"),
            response("OK"),
            unsolicited("RDY"),
        ]
    );
}

#[test]
fn the_tap_sees_the_body_header_but_not_the_body() {
    let mut engine = tapped_engine();
    let mut script = Script::new(b"\r\nOK\r\n\r\n+SHREAD: 6\r\nab\r\ncd\r\n", 3);
    let mut body = Vec::new();
    let read = block_on(
        engine.read_http_body_with(&mut script, b"AT+SHREAD=0,6", &mut |data| {
            body.extend_from_slice(data);
        }),
    );
    assert_eq!((read, body.as_slice()), (Ok(6), &b"ab\r\ncd"[..]));
    assert_eq!(tapped(), [response("OK"), response("+SHREAD: 6")]);
}

#[test]
fn a_power_cycle_keeps_the_tap_and_none_removes_it() {
    let mut engine = tapped_engine();
    engine.reset();
    let mut script = Script::new(b"OK\r\nOK\r\n", 64);
    assert_eq!(run(&mut engine, &mut script, "AT", Info::Ignore).0, Ok(()));
    assert_eq!(tapped(), [response("OK")]);
    engine.set_tap(None);
    assert_eq!(run(&mut engine, &mut script, "AT", Info::Ignore).0, Ok(()));
    assert_eq!(tapped(), []);
}

#[test]
fn a_command_is_resumed_after_a_receive_error() {
    let mut engine = AtEngine::new();
    let mut script = Script::new(b"", 64);
    block_on(engine.send_command(&mut script, b"AT+CSQ")).unwrap();
    let mut lines = Vec::new();
    let mut on_info = |line: &str| lines.push(line.to_string());
    let info = Info::Prefixed("+CSQ:");
    assert_eq!(
        block_on(engine.await_final(&mut script, info, &mut on_info)),
        Err(ModemError::Transport)
    );
    assert!(engine.is_stale());
    script.rx.extend(b"\r\n+CSQ: 9,99\r\nOK\r\n");
    assert_eq!(
        block_on(engine.await_final(&mut script, info, &mut on_info)),
        Ok(())
    );
    assert_eq!(lines, ["+CSQ: 9,99"]);
    assert!(!engine.is_stale());
    assert_eq!(script.written(), "AT+CSQ\r", "sent once");
}
