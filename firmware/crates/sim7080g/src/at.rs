//! Async AT command engine with interleaved-URC capture.
//!
//! [`AtEngine`] turns the modem's byte stream into lines and routes each one:
//!
//! - **final result codes** (`OK`, `ERROR`, `+CME ERROR: <n>`,
//!   `+CMS ERROR: <n>`) end the command in flight;
//! - **information responses** matching the command's prefix (e.g.
//!   `+CSQ:` for `AT+CSQ`) go to the caller;
//! - **URCs** ([`Urc`]) are folded into [`UrcState`] instead of being
//!   mistaken for the response; any other line is dropped;
//! - command **echo** (before `ATE0`), blank lines, `\0` and non-ASCII boot
//!   garbage are dropped.
//!
//! Lines may arrive split across any number of `read()` calls, down to one
//! byte each; unconsumed bytes after a final result stay buffered for the next
//! command. Data prompts (`> ` for `AT+SHBOD`, `DOWNLOAD` for `AT+CFSWFILE`)
//! are detected without waiting for a line terminator.
//!
//! The engine has fixed buffers and never allocates or panics. A line longer
//! than [`LINE_BUF_LEN`] is drained up to its newline and reported as
//! [`ModemError::LineTooLong`].
//!
//! A [`LineTap`] ([`AtEngine::set_tap`]) shows a diagnostic every line the
//! modem sends, without a second AT parser next to this one.
//!
//! Deadlines are applied by the caller (see [`crate::platform::AsyncTimeout`]).
//! Every command marks the engine *stale* until its final result arrives, so a
//! command cancelled by its deadline leaves a flag behind and the modem driver
//! drains late output before issuing the next command.

use core::fmt;

use embedded_io_async::{Read, Write};

use crate::error::ModemError;
use crate::platform::Transport;
use crate::urc::{Urc, UrcState};

/// Longest response line kept, excluding the line terminator.
pub const LINE_BUF_LEN: usize = 512;

/// Size of the receive chunk buffer.
pub const RX_BUF_LEN: usize = 128;

/// Longest AT command line this driver formats.
pub const CMD_BUF_LEN: usize = 320;

/// A final result code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FinalResult {
    /// `OK`
    Ok,
    /// `ERROR`
    Error,
    /// `+CME ERROR: <code>`; [`FinalResult::NON_NUMERIC`] for verbose text.
    CmeError(u16),
    /// `+CMS ERROR: <code>`; [`FinalResult::NON_NUMERIC`] for verbose text.
    CmsError(u16),
}

impl FinalResult {
    /// Error code reported for verbose (`AT+CMEE=2`) error text.
    pub const NON_NUMERIC: u16 = u16::MAX;

    /// Recognises a final result code line.
    #[must_use]
    pub fn parse(line: &str) -> Option<Self> {
        let line = line.trim();
        match line {
            "OK" => Some(Self::Ok),
            "ERROR" => Some(Self::Error),
            _ => {
                if let Some(code) = line.strip_prefix("+CME ERROR:") {
                    Some(Self::CmeError(error_code(code)))
                } else {
                    line.strip_prefix("+CMS ERROR:")
                        .map(|code| Self::CmsError(error_code(code)))
                }
            }
        }
    }

    /// `Ok(())` for `OK`, the matching [`ModemError`] otherwise.
    ///
    /// # Errors
    ///
    /// [`ModemError::CommandFailed`], [`ModemError::CmeError`] or
    /// [`ModemError::CmsError`].
    pub const fn into_result(self) -> Result<(), ModemError> {
        match self {
            Self::Ok => Ok(()),
            Self::Error => Err(ModemError::CommandFailed),
            Self::CmeError(code) => Err(ModemError::CmeError(code)),
            Self::CmsError(code) => Err(ModemError::CmsError(code)),
        }
    }
}

fn error_code(text: &str) -> u16 {
    crate::parse::u16_dec(text.trim()).unwrap_or(FinalResult::NON_NUMERIC)
}

/// A data-entry prompt the modem prints without a line terminator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Prompt {
    /// `> `: `AT+SHBOD` is ready for the request body.
    Data,
    /// `DOWNLOAD`: `AT+CFSWFILE` is ready for the file contents.
    Download,
}

impl Prompt {
    fn matches(self, partial_line: &[u8]) -> bool {
        let text = partial_line.trim_ascii();
        match self {
            Self::Data => text == b">",
            Self::Download => text == b"DOWNLOAD",
        }
    }
}

/// How a complete line reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line<'a> {
    /// Blank (or whitespace only).
    Empty,
    /// Echo of a command line (`AT...`), seen before `ATE0`.
    Echo,
    /// A final result code.
    Final(FinalResult),
    /// Anything else: an information response or a URC.
    Text(&'a str),
}

/// Classifies one complete line (terminator already removed).
#[must_use]
pub fn classify(line: &[u8]) -> Line<'_> {
    let Ok(text) = core::str::from_utf8(line) else {
        // Unreachable through the engine, which keeps only printable ASCII.
        return Line::Empty;
    };
    let text = text.trim();
    if text.is_empty() {
        Line::Empty
    } else if let Some(result) = FinalResult::parse(text) {
        Line::Final(result)
    } else if text.starts_with("AT") || text.starts_with("at") {
        Line::Echo
    } else {
        Line::Text(text)
    }
}

/// Which non-final, non-URC lines a command wants to see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Info<'p> {
    /// None: the command only answers `OK`/`ERROR`.
    Ignore,
    /// Lines starting with this prefix, e.g. `+CSQ:`. They take precedence
    /// over URC classification (`+CEREG:` is both).
    Prefixed(&'p str),
}

/// Which part of the conversation a line shown to a [`LineTap`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineOrigin {
    /// Received while a command waited for its final result code: its answer
    /// or its final result, or a URC interleaved with them.
    Response,
    /// Received with no command in flight.
    Unsolicited,
}

/// A read-only view of the lines the modem sends, for diagnostics.
///
/// It is given every complete line as received (trimmed, so also the verbose
/// text of a `+CME ERROR`), except blank ones and command echo. It never sees
/// what the driver sends: one of those lines carries the bearer token.
pub type LineTap = fn(LineOrigin, &str);

/// Bytes kept in a line: printable ASCII plus `\t` and `\r`. Drops `\0`,
/// other control characters and non-ASCII boot garbage.
const fn is_text_byte(byte: u8) -> bool {
    matches!(byte, 0x20..=0x7E | b'\t' | b'\r')
}

/// What the line reader produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    /// A complete line is in the line buffer.
    Line,
    /// The expected prompt arrived.
    Prompt,
}

/// The line-oriented AT protocol state.
#[derive(Debug)]
pub struct AtEngine {
    rx: [u8; RX_BUF_LEN],
    rx_pos: usize,
    rx_len: usize,
    line: [u8; LINE_BUF_LEN],
    line_len: usize,
    line_done: bool,
    discarding: bool,
    stale: bool,
    urcs: UrcState,
    tap: Option<LineTap>,
}

impl Default for AtEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AtEngine {
    /// An engine with empty buffers.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            rx: [0; RX_BUF_LEN],
            rx_pos: 0,
            rx_len: 0,
            line: [0; LINE_BUF_LEN],
            line_len: 0,
            line_done: false,
            discarding: false,
            stale: false,
            urcs: UrcState {
                powered_down: false,
                pdp_active: None,
                pdp_deactivated: false,
                http_response: None,
            },
            tap: None,
        }
    }

    /// Shows every line received from now on to `tap` (`None`: to nobody,
    /// the default).
    pub const fn set_tap(&mut self, tap: Option<LineTap>) {
        self.tap = tap;
    }

    /// URC-derived state.
    #[must_use]
    pub const fn urcs(&self) -> &UrcState {
        &self.urcs
    }

    /// Mutable URC-derived state (to clear flags before an operation).
    pub const fn urcs_mut(&mut self) -> &mut UrcState {
        &mut self.urcs
    }

    /// `true` after a command was cut short (deadline, transport error,
    /// overlong line): late output may still be in flight.
    #[must_use]
    pub const fn is_stale(&self) -> bool {
        self.stale
    }

    /// Forgets any partial line and clears the stale flag, after the caller
    /// drained the input.
    pub const fn resync(&mut self) {
        self.line_len = 0;
        self.line_done = false;
        self.discarding = false;
        self.stale = false;
    }

    /// Forgets everything, including buffered bytes and URC state: the modem
    /// was power-cycled. Only the tap stays.
    pub(crate) fn reset(&mut self) {
        *self = Self {
            tap: self.tap,
            ..Self::new()
        };
    }

    fn current(&self) -> &[u8] {
        self.line.get(..self.line_len).unwrap_or(&[])
    }

    /// Refills the receive buffer if it is empty.
    async fn fill<T: Read>(&mut self, transport: &mut T) -> Result<(), ModemError> {
        if self.rx_pos >= self.rx_len {
            let read = transport
                .read(&mut self.rx)
                .await
                .map_err(|_| ModemError::Transport)?;
            if read == 0 {
                return Err(ModemError::Transport);
            }
            self.rx_pos = 0;
            self.rx_len = read.min(RX_BUF_LEN);
        }
        Ok(())
    }

    async fn next_byte<T: Read>(&mut self, transport: &mut T) -> Result<u8, ModemError> {
        self.fill(transport).await?;
        let byte = self
            .rx
            .get(self.rx_pos)
            .copied()
            .ok_or(ModemError::Transport)?;
        self.rx_pos += 1;
        Ok(byte)
    }

    /// Reads until a complete line, or until `prompt` (when given) is the
    /// whole of the current partial line.
    pub(crate) async fn read_event<T: Read>(
        &mut self,
        transport: &mut T,
        prompt: Option<Prompt>,
    ) -> Result<Event, ModemError> {
        if self.line_done {
            self.line_len = 0;
            self.line_done = false;
        }
        loop {
            let byte = self.next_byte(transport).await?;
            if byte == b'\n' {
                if self.discarding {
                    self.discarding = false;
                    self.line_len = 0;
                    return Err(ModemError::LineTooLong);
                }
                self.line_done = true;
                return Ok(Event::Line);
            }
            if self.discarding || !is_text_byte(byte) {
                continue;
            }
            if let Some(slot) = self.line.get_mut(self.line_len) {
                *slot = byte;
                self.line_len += 1;
            } else {
                self.discarding = true;
                continue;
            }
            if prompt.is_some_and(|prompt| prompt.matches(self.current())) {
                self.line_len = 0;
                return Ok(Event::Prompt);
            }
        }
    }

    /// Shows the line just read to the tap, if there is one.
    fn show_line(&self) {
        let Some(tap) = self.tap else {
            return;
        };
        let line = self.current();
        if matches!(classify(line), Line::Final(_) | Line::Text(_))
            && let Ok(text) = core::str::from_utf8(line)
        {
            let origin = if self.stale {
                LineOrigin::Response
            } else {
                LineOrigin::Unsolicited
            };
            tap(origin, text.trim());
        }
    }

    /// Routes the line just read. Returns the final result code, if it is one.
    fn dispatch(&mut self, info: Info<'_>, on_info: &mut dyn FnMut(&str)) -> Option<FinalResult> {
        self.show_line();
        let line = self.current();
        match classify(line) {
            Line::Empty | Line::Echo => None,
            Line::Final(result) => Some(result),
            Line::Text(text) => {
                let solicited = match info {
                    Info::Prefixed(prefix) => text.starts_with(prefix),
                    Info::Ignore => false,
                };
                if solicited {
                    on_info(text);
                } else if let Some(urc) = Urc::parse(text) {
                    self.urcs.record(urc);
                }
                None
            }
        }
    }

    async fn send<T: Write>(&mut self, transport: &mut T, bytes: &[u8]) -> Result<(), ModemError> {
        transport
            .write_all(bytes)
            .await
            .map_err(|_| ModemError::Transport)?;
        transport.flush().await.map_err(|_| ModemError::Transport)
    }

    /// Writes `command` and `\r`, marking the engine stale until a final
    /// result is read ([`Self::await_final`]). [`Self::command`] does both.
    ///
    /// # Errors
    ///
    /// [`ModemError::Transport`].
    pub async fn send_command<T: Write>(
        &mut self,
        transport: &mut T,
        command: &[u8],
    ) -> Result<(), ModemError> {
        self.stale = true;
        self.send(transport, command).await?;
        self.send(transport, b"\r").await
    }

    /// Waits for the final result code of the command in flight, as
    /// [`Self::command`] does once it is sent. After an error of the receive
    /// path the command may still be answered: call this again to go on.
    ///
    /// # Errors
    ///
    /// As [`Self::command`].
    pub async fn await_final<T: Read>(
        &mut self,
        transport: &mut T,
        info: Info<'_>,
        on_info: &mut dyn FnMut(&str),
    ) -> Result<(), ModemError> {
        loop {
            self.read_event(transport, None).await?;
            if let Some(result) = self.dispatch(info, on_info) {
                self.stale = false;
                return result.into_result();
            }
        }
    }

    /// Sends `command` (without `\r`) and waits for its final result code.
    /// Information lines selected by `info` are passed to `on_info`; URCs
    /// are recorded.
    ///
    /// # Errors
    ///
    /// The final result as a [`ModemError`], [`ModemError::Transport`] or
    /// [`ModemError::LineTooLong`].
    pub async fn command<T: Transport>(
        &mut self,
        transport: &mut T,
        command: &[u8],
        info: Info<'_>,
        on_info: &mut dyn FnMut(&str),
    ) -> Result<(), ModemError> {
        self.send_command(transport, command).await?;
        self.await_final(transport, info, on_info).await
    }

    /// Sends `command`, waits for `prompt`, writes `payload` and waits for
    /// the final result code (`AT+SHBOD`, `AT+CFSWFILE`).
    ///
    /// # Errors
    ///
    /// As [`Self::command`]; [`ModemError::UnexpectedResponse`] if the
    /// modem answers `OK` without prompting.
    pub async fn command_with_payload<T: Transport>(
        &mut self,
        transport: &mut T,
        command: &[u8],
        prompt: Prompt,
        payload: &[u8],
    ) -> Result<(), ModemError> {
        self.send_command(transport, command).await?;
        loop {
            match self.read_event(transport, Some(prompt)).await? {
                Event::Prompt => break,
                Event::Line => {
                    if let Some(result) = self.dispatch(Info::Ignore, &mut |_| {}) {
                        self.stale = false;
                        result.into_result()?;
                        return Err(ModemError::UnexpectedResponse);
                    }
                }
            }
        }
        self.send(transport, payload).await?;
        self.await_final(transport, Info::Ignore, &mut |_| {}).await
    }

    /// Reads lines until a URC satisfying `wanted` arrives; every URC on the
    /// way is recorded and other lines are dropped.
    ///
    /// # Errors
    ///
    /// [`ModemError::Transport`] or [`ModemError::LineTooLong`].
    pub async fn wait_urc<T: Read>(
        &mut self,
        transport: &mut T,
        wanted: &mut dyn FnMut(&Urc) -> bool,
    ) -> Result<Urc, ModemError> {
        loop {
            self.read_event(transport, None).await?;
            self.show_line();
            if let Line::Text(text) = classify(self.current())
                && let Some(urc) = Urc::parse(text)
            {
                self.urcs.record(urc);
                if wanted(&urc) {
                    return Ok(urc);
                }
            }
        }
    }

    /// Reads one line of unsolicited output, recording it if it is a URC.
    pub(crate) async fn drain_line<T: Read>(
        &mut self,
        transport: &mut T,
    ) -> Result<(), ModemError> {
        self.read_event(transport, None).await?;
        let _ = self.dispatch(Info::Ignore, &mut |_| {});
        Ok(())
    }

    /// Reads exactly `len` raw bytes (no line processing) and hands them to
    /// `on_data` in order, in slices of the receive buffer: no copy, no
    /// extra buffer. The stream stays in sync whatever `on_data` does.
    async fn stream_raw<T: Read>(
        &mut self,
        transport: &mut T,
        len: usize,
        on_data: &mut dyn FnMut(&[u8]),
    ) -> Result<(), ModemError> {
        let mut remaining = len;
        while remaining > 0 {
            self.fill(transport).await?;
            let start = self.rx_pos;
            let end = start.saturating_add(remaining).min(self.rx_len).max(start);
            let chunk = self.rx.get(start..end).ok_or(ModemError::Transport)?;
            if chunk.is_empty() {
                return Err(ModemError::Transport);
            }
            on_data(chunk);
            remaining -= chunk.len();
            self.rx_pos = end;
        }
        Ok(())
    }

    /// Runs `AT+SHREAD=<offset>,<len>` and streams the data block to
    /// `on_data` (in order, possibly in several slices). Accepts both orders
    /// seen on SIM7080G firmware: `OK` then `+SHREAD: <n>\r\n<n bytes>`, or
    /// the data block before `OK`. Returns the block length `<n>` the modem
    /// announced; every one of those bytes was read, so the stream stays in
    /// sync.
    ///
    /// # Errors
    ///
    /// As [`Self::command`]; [`ModemError::UnexpectedResponse`] for a
    /// malformed `+SHREAD:` header.
    pub async fn read_http_body_with<T: Transport>(
        &mut self,
        transport: &mut T,
        command: &[u8],
        on_data: &mut dyn FnMut(&[u8]),
    ) -> Result<usize, ModemError> {
        self.send_command(transport, command).await?;
        let mut ok = false;
        let mut block = None;
        loop {
            self.read_event(transport, None).await?;
            let mut data_len = None;
            let mut malformed = false;
            self.show_line();
            match classify(self.current()) {
                Line::Final(FinalResult::Ok) => ok = true,
                Line::Final(error) => {
                    self.stale = false;
                    error.into_result()?;
                }
                Line::Text(text) => {
                    if let Some(rest) = text.strip_prefix("+SHREAD:") {
                        data_len = crate::parse::u32_dec(rest.trim());
                        malformed = data_len.is_none();
                    } else if let Some(urc) = Urc::parse(text) {
                        self.urcs.record(urc);
                    }
                }
                Line::Empty | Line::Echo => {}
            }
            if malformed {
                return Err(ModemError::UnexpectedResponse);
            }
            if let Some(len) = data_len {
                let len = usize::try_from(len).map_err(|_| ModemError::UnexpectedResponse)?;
                self.stream_raw(transport, len, on_data).await?;
                block = Some(len);
            }
            if ok && let Some(block) = block {
                self.stale = false;
                return Ok(block);
            }
        }
    }
}

/// Fixed-capacity command line builder. Never allocates; overflow is
/// reported, never truncated silently. The buffer is wiped on drop because
/// it may hold the bearer token.
pub(crate) struct CmdBuf {
    buf: [u8; CMD_BUF_LEN],
    len: usize,
    overflow: bool,
}

impl CmdBuf {
    /// Formats `args` into a new command line.
    pub(crate) fn format(args: fmt::Arguments<'_>) -> Result<Self, ModemError> {
        let mut cmd = Self {
            buf: [0; CMD_BUF_LEN],
            len: 0,
            overflow: false,
        };
        let written = fmt::write(&mut cmd, args);
        if written.is_err() || cmd.overflow {
            return Err(ModemError::CommandTooLong);
        }
        Ok(cmd)
    }

    /// The formatted command.
    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.buf.get(..self.len).unwrap_or(&[])
    }
}

impl fmt::Write for CmdBuf {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.len.checked_add(text.len()).ok_or(fmt::Error)?;
        match self.buf.get_mut(self.len..end) {
            Some(dst) => {
                dst.copy_from_slice(text.as_bytes());
                self.len = end;
                Ok(())
            }
            None => {
                self.overflow = true;
                Err(fmt::Error)
            }
        }
    }
}

impl Drop for CmdBuf {
    fn drop(&mut self) {
        self.buf.fill(0);
        // Keeps the wipe from being optimised away as a dead store.
        core::hint::black_box(&self.buf);
    }
}

/// Checks that `value` can be embedded in a quoted AT string argument:
/// printable ASCII without `"` or `\`, at most `max_len` bytes.
///
/// # Errors
///
/// [`ModemError::InvalidArgument`] naming `name`.
pub fn check_quoted_arg(name: &'static str, value: &str, max_len: usize) -> Result<(), ModemError> {
    let safe = value.len() <= max_len
        && value
            .bytes()
            .all(|byte| matches!(byte, 0x20..=0x7E) && byte != b'"' && byte != b'\\');
    if safe {
        Ok(())
    } else {
        Err(ModemError::InvalidArgument(name))
    }
}

#[cfg(test)]
mod tests;
