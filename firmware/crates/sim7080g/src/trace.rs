//! Line tracer for the AT UART, with bearer-token redaction.
//!
//! [`LineTracer`] turns the bytes that cross a [`Transport`] into printable
//! lines for a log. The board's `bench-at-trace` feature feeds it from the
//! real modem UART, so a serial log shows what the production driver sent
//! and what the modem answered.
//!
//! # Lines
//!
//! A line ends at `\r` or `\n`, after [`TRACE_LINE_LEN`] bytes, or when the
//! traffic changes direction: a prompt without a terminator (`> ` after
//! `AT+SHBOD`) is reported right before the body it asked for. Empty lines
//! are skipped. Printable ASCII is kept and any other byte becomes `.`.
//!
//! # Redaction
//!
//! Always on, in both directions. From `authorization`, `bearer ` or `ptk_`
//! (in any case) to the end of the line, the text is replaced by
//! `<redacted>`:
//!
//! ```text
//! AT+SHAHEAD="Authorization",<redacted>
//! ```
//!
//! The filter runs on each byte before it is stored, so the tracer never
//! holds a token. Its state is kept per direction and only a `\r` or `\n`
//! resets it: neither a full buffer nor a change of direction in the middle
//! of a token, or of a marker, can expose the rest.
//!
//! Nothing else is hidden. A trace contains positions, the device id, the
//! APN, the backend host and the identity of the serving cell (`+CENG`,
//! `+CPSI`), which is a coarse position: redact it before sharing a log.
//!
//! [`Transport`]: crate::platform::Transport

/// Longest line reported at once; the rest of a longer one follows as
/// further lines.
pub const TRACE_LINE_LEN: usize = 256;

/// Stands for the hidden bytes of a line whose start was already reported.
const CONTINUATION: &[u8] = b"<redacted-continuation>";

/// Which way traced bytes travel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// To the modem.
    Tx,
    /// From the modem.
    Rx,
}

/// Text that starts a secret.
#[derive(Debug)]
struct Marker {
    /// Lower case; matched in any case.
    text: &'static [u8],
    /// Whether the marker itself stays visible.
    visible: bool,
    /// Reported instead of everything after it.
    replacement: &'static [u8],
}

/// In order of precedence: the quoted header name also ends with the bare one.
const MARKERS: [Marker; 4] = [
    Marker {
        text: b"\"authorization",
        visible: true,
        replacement: b"\",<redacted>",
    },
    Marker {
        text: b"authorization",
        visible: true,
        replacement: b": <redacted>",
    },
    Marker {
        text: b"bearer ",
        visible: true,
        replacement: b"<redacted>",
    },
    Marker {
        text: b"ptk_",
        visible: false,
        replacement: b"<redacted>",
    },
];

/// Length of the longest [`Marker::text`].
const WINDOW_LEN: usize = 14;

const _: () = {
    let [quoted, bare, bearer, token] = &MARKERS;
    assert!(quoted.text.len() == WINDOW_LEN);
    assert!(bare.text.len() <= WINDOW_LEN);
    assert!(bearer.text.len() <= WINDOW_LEN);
    assert!(token.text.len() <= WINDOW_LEN);
};

/// What to do with one byte of a line.
#[derive(Debug)]
enum Verdict {
    /// Not secret.
    Show,
    /// Completes a marker: everything after it is hidden.
    StartsSecret(&'static Marker),
    /// Part of a secret.
    Hide,
}

/// Finds the secret part of one direction's current line.
#[derive(Debug)]
struct Redactor {
    /// The last bytes of the line, in lower case.
    window: [u8; WINDOW_LEN],
    /// A marker was seen: hide everything up to the end of the line.
    hiding: bool,
}

impl Redactor {
    const fn new() -> Self {
        Self {
            window: [0; WINDOW_LEN],
            hiding: false,
        }
    }

    fn check(&mut self, byte: u8) -> Verdict {
        if self.hiding {
            return Verdict::Hide;
        }
        self.window.rotate_left(1);
        if let Some(last) = self.window.last_mut() {
            *last = byte.to_ascii_lowercase();
        }
        match MARKERS
            .iter()
            .find(|marker| self.window.ends_with(marker.text))
        {
            Some(marker) => {
                self.hiding = true;
                Verdict::StartsSecret(marker)
            }
            None => Verdict::Show,
        }
    }
}

/// Splits UART traffic into printable, redacted lines (see the
/// [module docs](self)). Fixed buffers; never allocates or panics.
#[derive(Debug)]
pub struct LineTracer {
    /// The pending line, already redacted. One buffer serves both
    /// directions, because a change of direction reports the pending line.
    text: [u8; TRACE_LINE_LEN],
    len: usize,
    direction: Direction,
    tx: Redactor,
    rx: Redactor,
}

impl Default for LineTracer {
    fn default() -> Self {
        Self::new()
    }
}

impl LineTracer {
    /// A tracer with no pending line.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            text: [0; TRACE_LINE_LEN],
            len: 0,
            direction: Direction::Tx,
            tx: Redactor::new(),
            rx: Redactor::new(),
        }
    }

    /// Takes the next `bytes` that travelled in `direction` and hands every
    /// line they complete to `emit`.
    pub fn feed(
        &mut self,
        direction: Direction,
        bytes: &[u8],
        mut emit: impl FnMut(Direction, &str),
    ) {
        if bytes.is_empty() {
            return;
        }
        if direction != self.direction {
            self.report(&mut emit);
            self.direction = direction;
        }
        for &byte in bytes {
            if matches!(byte, b'\r' | b'\n') {
                self.report(&mut emit);
                *self.redactor() = Redactor::new();
                continue;
            }
            match self.redactor().check(byte) {
                Verdict::Show => self.push(&[printable(byte)], &mut emit),
                Verdict::StartsSecret(marker) => {
                    if marker.visible {
                        self.push(&[printable(byte)], &mut emit);
                    } else {
                        // Its last byte was not stored.
                        self.len = self.len.saturating_sub(marker.text.len() - 1);
                    }
                    self.push(marker.replacement, &mut emit);
                }
                Verdict::Hide => {
                    if self.len == 0 {
                        self.push(CONTINUATION, &mut emit);
                    }
                }
            }
        }
    }

    const fn redactor(&mut self) -> &mut Redactor {
        match self.direction {
            Direction::Tx => &mut self.tx,
            Direction::Rx => &mut self.rx,
        }
    }

    /// Appends `text` to the pending line, reporting it first if full.
    fn push(&mut self, text: &[u8], emit: &mut impl FnMut(Direction, &str)) {
        if self.len + text.len() > TRACE_LINE_LEN {
            self.report(emit);
        }
        for &byte in text {
            if let Some(slot) = self.text.get_mut(self.len) {
                *slot = byte;
                self.len += 1;
            }
        }
    }

    /// Hands the pending line to `emit`, unless it is empty.
    fn report(&mut self, emit: &mut impl FnMut(Direction, &str)) {
        let line = self.text.get(..self.len).unwrap_or(&[]);
        if let Ok(line) = core::str::from_utf8(line)
            && !line.is_empty()
        {
            emit(self.direction, line);
        }
        self.len = 0;
    }
}

const fn printable(byte: u8) -> u8 {
    if matches!(byte, 0x20..=0x7E) {
        byte
    } else {
        b'.'
    }
}

#[cfg(test)]
mod tests;
