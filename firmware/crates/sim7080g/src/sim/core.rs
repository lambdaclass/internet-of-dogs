//! The simulated modem's state, its UART line handling, power and faults,
//! and the basic commands.

use core::fmt::{self, Write as _};

use super::{
    Hang, SIM_BODY_CAPACITY, SIM_GNSS_REPORT_CAPACITY, SIM_RESPONSE_CAPACITY, SIM_RX_CAPACITY,
    SIM_TRANSCRIPT_CAPACITY, SimConfig, SimControlError, SimReply, SimSnapshot, SimStats,
    SimXtraFile,
};
use crate::gnss::GnssConstellations;
use crate::http::HttpMethod;

/// Longest command line the simulated modem accepts.
const CMD_CAPACITY: usize = 384;

/// PWRKEY hold time that boots the modem.
const PWRKEY_ON_MS: u64 = 1_000;
/// PWRKEY hold time that switches a running modem off.
const PWRKEY_OFF_MS: u64 = 1_200;

/// What the bytes the host writes are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Input {
    Command,
    Body { remaining: usize },
    File { remaining: usize },
}

/// Modem-to-host byte queue.
pub(super) struct RxQueue {
    buf: [u8; SIM_RX_CAPACITY],
    head: usize,
    len: usize,
    overflow: bool,
}

impl RxQueue {
    pub(super) const fn new() -> Self {
        Self {
            buf: [0; SIM_RX_CAPACITY],
            head: 0,
            len: 0,
            overflow: false,
        }
    }

    pub(super) fn push(&mut self, bytes: &[u8]) {
        for byte in bytes {
            if self.len >= SIM_RX_CAPACITY {
                self.overflow = true;
                return;
            }
            let index = (self.head + self.len) % SIM_RX_CAPACITY;
            if let Some(slot) = self.buf.get_mut(index) {
                *slot = *byte;
            }
            self.len += 1;
        }
    }

    pub(super) fn pop(&mut self, out: &mut [u8], max: usize) -> usize {
        let count = out.len().min(self.len).min(max.max(1));
        for slot in out.iter_mut().take(count) {
            *slot = self.buf.get(self.head).copied().unwrap_or(0);
            self.head = (self.head + 1) % SIM_RX_CAPACITY;
            self.len -= 1;
        }
        count
    }

    const fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }
}

impl fmt::Write for RxQueue {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push(text.as_bytes());
        Ok(())
    }
}

/// The simulated modem's state.
pub(super) struct SimCore<'a> {
    pub(super) config: SimConfig<'a>,
    pub(super) now_ms: u64,
    dc3: bool,
    pub(super) antenna: bool,
    pwrkey: bool,
    pwrkey_since_ms: u64,
    pub(super) running: bool,
    pub(super) hung: bool,
    echo: bool,
    pub(super) gnss_on: bool,
    /// `+CFUN: <fun>`.
    pub(super) cfun: u8,
    /// Virtual time from which `AT+CPIN?` answers `READY` again after
    /// `AT+CFUN=1`.
    pub(super) sim_ready_at_ms: u64,
    /// `AT+CPIN?` polls answered "not ready" since the last `AT+CFUN=1`.
    pub(super) sim_busy_polls: u32,
    pub(super) pdp_active: bool,
    pub(super) http_connected: bool,
    /// `AT+CGNSMOD` setting (persistent).
    pub(super) gnss_mode: GnssConstellations,
    /// The XTRA file in the GNSS engine (persistent).
    pub(super) xtra_file: Option<SimXtraFile>,
    /// The stalled `+CGNSXTRA: -2` state (persistent).
    pub(super) xtra_stalled: bool,
    /// Method of the last answered `AT+SHREQ`.
    pub(super) http_method: Option<HttpMethod>,
    pub(super) cereg_polls: u32,
    /// `AT+CSQ` queries since the last boot or `AT+CFUN=0`.
    pub(super) csq_polls: u32,
    /// Engineering mode (`AT+CENG=1,1`).
    pub(super) ceng_on: bool,
    /// Virtual time at which engineering mode was switched on.
    pub(super) ceng_since_ms: u64,
    /// `AT+CENG?` queries since the last boot or `AT+CFUN=0`.
    pub(super) ceng_polls: u32,
    /// `AT+CPSI?` queries since the last boot or `AT+CFUN=0`.
    pub(super) cpsi_polls: u32,
    pub(super) gnss_index: usize,
    pub(super) input: Input,
    pub(super) rx: RxQueue,
    cmd: [u8; CMD_CAPACITY],
    cmd_len: usize,
    cmd_overflow: bool,
    pub(super) body: [u8; SIM_BODY_CAPACITY],
    pub(super) body_len: usize,
    /// Response set at run time; `None`: use the configured one.
    pub(super) response_status: Option<u16>,
    pub(super) response: [u8; SIM_RESPONSE_CAPACITY],
    pub(super) response_len: usize,
    /// `+CGNSINF` body set at run time; `None`: use the configured reports.
    pub(super) gnss_report: Option<usize>,
    pub(super) gnss_buf: [u8; SIM_GNSS_REPORT_CAPACITY],
    pub(super) transcript: [u8; SIM_TRANSCRIPT_CAPACITY],
    pub(super) transcript_len: usize,
    pub(super) stats: SimStats,
}

impl<'a> SimCore<'a> {
    pub(super) const fn new(config: SimConfig<'a>) -> Self {
        Self {
            config,
            now_ms: 0,
            dc3: config.start_running,
            antenna: false,
            pwrkey: false,
            pwrkey_since_ms: 0,
            running: config.start_running,
            hung: config.start_running && !matches!(config.hang, Hang::None),
            echo: true,
            gnss_on: false,
            cfun: 1,
            sim_ready_at_ms: 0,
            sim_busy_polls: 0,
            pdp_active: false,
            http_connected: false,
            gnss_mode: config.gnss_constellations,
            xtra_file: config.xtra_file,
            xtra_stalled: config.xtra_stalled,
            http_method: None,
            cereg_polls: 0,
            csq_polls: 0,
            ceng_on: false,
            ceng_since_ms: 0,
            ceng_polls: 0,
            cpsi_polls: 0,
            gnss_index: 0,
            input: Input::Command,
            rx: RxQueue::new(),
            cmd: [0; CMD_CAPACITY],
            cmd_len: 0,
            cmd_overflow: false,
            body: [0; SIM_BODY_CAPACITY],
            body_len: 0,
            response_status: None,
            response: [0; SIM_RESPONSE_CAPACITY],
            response_len: 0,
            gnss_report: None,
            gnss_buf: [0; SIM_GNSS_REPORT_CAPACITY],
            transcript: [0; SIM_TRANSCRIPT_CAPACITY],
            transcript_len: 0,
            stats: SimStats {
                boots: 0,
                pwrkey_pulses: 0,
                dc3_on_events: 0,
                dc3_off_events: 0,
                antenna_on_events: 0,
                antenna_on_with_cellular_rf: 0,
                starved_gnss_polls: 0,
                commands: 0,
                http_requests: 0,
                cert_bytes: 0,
                http_reads: 0,
                http_get_requests: 0,
                http_get_bytes: 0,
                gnss_mode_writes: 0,
                gnss_cold_starts: 0,
                rx_overflow: false,
            },
        }
    }

    pub(super) fn snapshot(&self) -> SimSnapshot {
        SimSnapshot {
            dc3: self.dc3,
            antenna: self.antenna,
            pwrkey: self.pwrkey,
            running: self.running,
            hung: self.hung,
            gnss_on: self.gnss_on,
            cfun: self.cfun,
            pdp_active: self.pdp_active,
            http_connected: self.http_connected,
            engineering_mode: self.ceng_on,
            gnss_constellations: self.gnss_mode,
            xtra_file: self.xtra_file,
            xtra_stalled: self.xtra_stalled,
            now_ms: self.now_ms,
        }
    }

    pub(super) fn stats(&self) -> SimStats {
        SimStats {
            rx_overflow: self.rx.overflow,
            ..self.stats
        }
    }

    const fn reset_volatile(&mut self) {
        self.echo = true;
        self.gnss_on = false;
        self.cfun = 1;
        self.sim_ready_at_ms = 0;
        self.sim_busy_polls = 0;
        self.pdp_active = false;
        self.http_connected = false;
        self.cereg_polls = 0;
        self.csq_polls = 0;
        self.ceng_on = false;
        self.ceng_polls = 0;
        self.cpsi_polls = 0;
        self.input = Input::Command;
        self.cmd_len = 0;
        self.cmd_overflow = false;
    }

    fn boot(&mut self) {
        self.running = true;
        self.hung = matches!(self.config.hang, Hang::Forever);
        self.reset_volatile();
        self.stats.boots += 1;
        if self.config.boot_garbage {
            self.rx.push(b"\0\xFF\xFE\x80boot\0\r\n");
        }
        self.rx.push(b"\r\nRDY\r\n");
    }

    pub(super) fn set_pwrkey(&mut self, asserted: bool) {
        if asserted && !self.pwrkey {
            self.pwrkey = true;
            self.pwrkey_since_ms = self.now_ms;
        } else if !asserted && self.pwrkey {
            self.pwrkey = false;
            self.stats.pwrkey_pulses += 1;
            let held = self.now_ms.saturating_sub(self.pwrkey_since_ms);
            self.on_pwrkey_pulse(held);
        }
    }

    fn on_pwrkey_pulse(&mut self, held_ms: u64) {
        if !self.dc3 || held_ms < PWRKEY_ON_MS {
            return;
        }
        if self.running && self.hung {
            if matches!(self.config.hang, Hang::UntilPwrkey) {
                self.config.hang = Hang::None;
                self.boot();
            }
        } else if !self.running {
            self.boot();
        } else if held_ms >= PWRKEY_OFF_MS {
            self.power_down();
        }
    }

    fn power_down(&mut self) {
        self.rx.push(b"\r\nNORMAL POWER DOWN\r\n");
        self.running = false;
    }

    pub(super) fn set_modem_power(&mut self, enabled: bool) {
        if enabled && !self.dc3 {
            self.dc3 = true;
            self.stats.dc3_on_events += 1;
        } else if !enabled && self.dc3 {
            self.dc3 = false;
            self.running = false;
            self.hung = false;
            if matches!(self.config.hang, Hang::UntilPowerCycle) {
                self.config.hang = Hang::None;
            }
            self.reset_volatile();
            self.rx.clear();
            self.stats.dc3_off_events += 1;
        }
    }

    pub(super) fn set_antenna(&mut self, enabled: bool) -> Result<(), SimControlError> {
        if self.config.antenna_control_fails {
            return Err(SimControlError);
        }
        if enabled && !self.antenna {
            self.stats.antenna_on_events += 1;
            if self.running && self.cfun != 0 {
                self.stats.antenna_on_with_cellular_rf += 1;
            }
        }
        self.antenna = enabled;
        Ok(())
    }

    pub(super) fn receive(&mut self, byte: u8) {
        if !self.running || self.hung {
            return;
        }
        match self.input {
            Input::Body { remaining } => {
                if let Some(slot) = self.body.get_mut(self.body_len) {
                    *slot = byte;
                    self.body_len += 1;
                }
                self.finish_input(remaining);
            }
            Input::File { remaining } => {
                self.stats.cert_bytes += 1;
                self.finish_input(remaining);
            }
            Input::Command => match byte {
                b'\r' => self.execute(),
                b'\n' => {}
                _ => {
                    if let Some(slot) = self.cmd.get_mut(self.cmd_len) {
                        *slot = byte;
                        self.cmd_len += 1;
                    } else {
                        self.cmd_overflow = true;
                    }
                }
            },
        }
    }

    fn finish_input(&mut self, remaining: usize) {
        let remaining = remaining.saturating_sub(1);
        self.input = match self.input {
            Input::Body { .. } if remaining > 0 => Input::Body { remaining },
            Input::File { .. } if remaining > 0 => Input::File { remaining },
            _ => {
                self.ok();
                Input::Command
            }
        };
    }

    fn record(&mut self, line: &[u8]) {
        let end = self.transcript_len + line.len() + 1;
        if let Some(dst) = self.transcript.get_mut(self.transcript_len..end) {
            if let Some((last, head)) = dst.split_last_mut() {
                head.copy_from_slice(line);
                *last = b'\n';
            }
            self.transcript_len = end;
        }
    }

    fn final_code(&mut self, code: &[u8]) {
        if let Some(urc) = self.config.interleave_urc {
            self.rx.push(b"\r\n");
            self.rx.push(urc.as_bytes());
            self.rx.push(b"\r\n");
        }
        self.rx.push(b"\r\n");
        self.rx.push(code);
        self.rx.push(b"\r\n");
    }

    pub(super) fn ok(&mut self) {
        self.final_code(b"OK");
    }

    pub(super) fn error(&mut self) {
        self.final_code(b"ERROR");
    }

    pub(super) fn info(&mut self, args: fmt::Arguments<'_>) {
        self.rx.push(b"\r\n");
        let _ = self.rx.write_fmt(args);
        self.rx.push(b"\r\n");
    }

    /// An information line, then `OK`.
    pub(super) fn answer(&mut self, args: fmt::Arguments<'_>) {
        self.info(args);
        self.ok();
    }

    fn execute(&mut self) {
        let mut line = [0_u8; CMD_CAPACITY];
        let len = self.cmd_len;
        if let (Some(dst), Some(src)) = (line.get_mut(..len), self.cmd.get(..len)) {
            dst.copy_from_slice(src);
        }
        let overflow = self.cmd_overflow;
        self.cmd_len = 0;
        self.cmd_overflow = false;
        let bytes = line.get(..len).unwrap_or(&[]);
        if bytes.is_empty() {
            return;
        }
        if self.echo {
            self.rx.push(bytes);
            self.rx.push(b"\r");
        }
        self.stats.commands += 1;
        self.record(bytes);
        match core::str::from_utf8(bytes) {
            Ok(text) if !overflow => self.respond(text),
            _ => self.error(),
        }
    }

    /// Runs one command line: the fault configured for it, if any, otherwise
    /// the command family it belongs to. An unknown command is an `ERROR`.
    fn respond(&mut self, command: &str) {
        let faults = self.config.faults;
        if let Some((_, reply)) = faults
            .iter()
            .find(|(prefix, _)| command.starts_with(prefix))
        {
            self.fault(*reply);
            return;
        }
        let known = self.respond_basic(command)
            || self.respond_gnss(command)
            || self.respond_cellular(command)
            || self.respond_http(command);
        if !known {
            self.error();
        }
    }

    fn fault(&mut self, reply: SimReply<'_>) {
        match reply {
            SimReply::Error => self.error(),
            SimReply::Cme(code) => self.info(format_args!("+CME ERROR: {code}")),
            SimReply::Silent => {}
            SimReply::LongLine => {
                self.rx.push(b"\r\n");
                for _ in 0..600 {
                    self.rx.push(b"X");
                }
                self.rx.push(b"\r\n");
                self.ok();
            }
            SimReply::Answer(line) => self.answer(format_args!("{line}")),
            SimReply::PowerDown => self.power_down(),
        }
    }

    /// The commands of no other family. `false`: not one of them.
    fn respond_basic(&mut self, command: &str) -> bool {
        match command {
            "AT" | "AT+CNETLIGHT=0" => self.ok(),
            "ATE0" => {
                self.echo = false;
                self.ok();
            }
            "ATE1" => {
                self.echo = true;
                self.ok();
            }
            "AT+CPOWD=1" => self.power_down(),
            _ if command.starts_with("AT+CMEE=") => self.ok(),
            _ => return false,
        }
        true
    }
}
