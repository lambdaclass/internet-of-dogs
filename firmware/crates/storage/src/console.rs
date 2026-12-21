//! A line-oriented provisioning console over any byte stream.
//!
//! The board serves it on USB-Serial-JTAG (unprovisioned bench mode, and a
//! field-safe maintenance window on a provisioned collar); the host tests
//! drive the very same code with byte slices. It is `no_std`, allocation-free
//! and `unsafe`-free.
//!
//! [`ProvisioningConsole::feed`] takes whatever bytes arrived, assembles
//! lines (`\n`, `\r` or `\r\n`; backspace and DEL edit the line; lines longer
//! than [`LINE_CAPACITY`] bytes are discarded with an error), runs each
//! command against a [`ConfigStore`] and writes the replies to any
//! [`fmt::Write`]. Every reply line starts with `OK:` or `ERR:` (details are
//! indented), and ends with `\r\n`.
//!
//! | Command                | Effect                                                         |
//! | ---------------------- | -------------------------------------------------------------- |
//! | `help`                 | Command summary.                                               |
//! | `status`               | Stored and staged values (token always redacted).              |
//! |                        | Also the caller's firmware line, if it set one.                |
//! | `set-device <uuid>`    | Stage the device UUID.                                         |
//! | `set-token <ptk_...>`  | Stage the bearer token (never echoed).                         |
//! | `set-url <url>`        | Stage `https://host[:port]` or `http://host[:port]`.           |
//! | `set-apn <apn>`        | Stage the APN; `set-apn -` for network-assigned.               |
//! | `set-ca-name <name>`   | Stage the CA file name; `set-ca-name -` clears it (HTTP only). |
//! | `begin-ca`             | Paste a PEM certificate; ends at `-----END CERTIFICATE-----`.  |
//! | `discard`              | Drop every staged value.                                       |
//! | `save`                 | Merge staged values over the stored record, validate, persist. |
//! | `wipe confirm`         | Erase the whole `config` partition.                            |
//! | `reboot`               | Ask the caller to reset ([`ConsoleAction::Reboot`]).           |
//!
//! Command verbs are case-insensitive; arguments are taken verbatim.
//!
//! # No secret ever leaves
//!
//! Input is **not echoed**. The token is only ever rendered as
//! `<redacted, 68 chars>`; rejected input is never repeated back; accepted
//! non-secret values are confirmed, and those fields refuse anything that
//! looks like a token ([`crate::provisioning::looks_like_token`]). So
//! nothing typed into the console, in any command or by mistake, can come
//! back out of it.
//!
//! # Memory
//!
//! The console itself is small (the 256-byte line, the staged fields). The
//! [`MAX_STORED_CA_PEM_BYTES`] capture buffer is lent by the caller
//! ([`ProvisioningConsole::new`]), so the board decides where those 3 KiB
//! live instead of every future that holds a console carrying them.

use core::fmt;

use embedded_storage_async::nor_flash::MultiwriteNorFlash;
use tracker_core::{format_uuid, parse_uuid};

use crate::ca_cert::{Hex, MAX_STORED_CA_PEM_BYTES, PEM_BEGIN, PEM_END, validate_pem};
use crate::provisioning::{
    DEVICE_TOKEN_LEN, MAX_APN_LEN, MAX_BACKEND_URL_LEN, MAX_CA_CERT_NAME_LEN, ProvisioningData,
    ProvisioningError, ProvisioningField, Redacted, is_device_token, validate_apn,
    validate_backend_url, validate_ca_cert_name,
};
use crate::sha256::sha256;
use crate::{CaSyncStatus, ConfigStore};

/// Longest accepted input line, bytes (without the line terminator).
pub const LINE_CAPACITY: usize = 256;

/// What the caller should do after [`ProvisioningConsole::feed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConsoleAction {
    /// Keep feeding input.
    Continue,
    /// `reboot` was entered: flush the output and reset the chip. Input
    /// after the `reboot` line was not processed.
    Reboot,
}

/// Help text, one command per line.
const HELP: [&str; 12] = [
    "  help                 this summary",
    "  status               stored and staged values (the token is never shown)",
    "  set-device <uuid>    device UUID from POST /api/v1/devices",
    "  set-token <ptk_...>  its bearer token (not echoed)",
    "  set-url <url>        https://host[:port] (or http://host[:port], development only)",
    "  set-apn <apn>        access point name; `set-apn -` for network-assigned",
    "  set-ca-name <name>   CA file name in the modem (required with https://); `-` clears",
    "  begin-ca             paste the PEM CA certificate; ends at -----END CERTIFICATE-----",
    "  discard              drop every staged value",
    "  save                 merge staged values over the stored ones, validate, persist",
    "  wipe confirm         erase configuration, credentials and CA certificate",
    "  reboot               restart the collar (applies saved values)",
];

/// A staged text value in a fixed buffer.
#[derive(Clone, Copy)]
struct StrBuf<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> StrBuf<N> {
    fn new(text: &str) -> Option<Self> {
        let mut bytes = [0_u8; N];
        bytes
            .get_mut(..text.len())?
            .copy_from_slice(text.as_bytes());
        Some(Self {
            bytes,
            len: text.len(),
        })
    }

    fn as_str(&self) -> &str {
        self.bytes
            .get(..self.len)
            .and_then(|bytes| core::str::from_utf8(bytes).ok())
            .unwrap_or_default()
    }
}

/// Values entered but not saved yet. `Some("")` for the APN and the CA
/// name means "explicitly cleared".
#[derive(Clone, Copy)]
struct Staged {
    device_id: Option<[u8; 16]>,
    token: Option<[u8; DEVICE_TOKEN_LEN]>,
    url: Option<StrBuf<MAX_BACKEND_URL_LEN>>,
    apn: Option<StrBuf<MAX_APN_LEN>>,
    ca_name: Option<StrBuf<MAX_CA_CERT_NAME_LEN>>,
}

impl Staged {
    const NONE: Self = Self {
        device_id: None,
        token: None,
        url: None,
        apn: None,
        ca_name: None,
    };

    const fn is_empty(&self) -> bool {
        self.device_id.is_none()
            && self.token.is_none()
            && self.url.is_none()
            && self.apn.is_none()
            && self.ca_name.is_none()
    }
}

/// The PEM capture buffer's state.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pem {
    /// Nothing captured.
    Empty,
    /// `begin-ca` is collecting lines; `begun` once the BEGIN line arrived.
    Capturing { len: usize, begun: bool },
    /// A validated certificate of `len` bytes awaits `save`.
    Staged { len: usize },
}

/// Commands, matched case-insensitively.
#[derive(Clone, Copy)]
enum Command {
    Help,
    Status,
    SetDevice,
    SetToken,
    SetUrl,
    SetApn,
    SetCaName,
    BeginCa,
    Discard,
    Save,
    Wipe,
    Reboot,
}

const COMMANDS: [(&str, Command); 12] = [
    ("help", Command::Help),
    ("status", Command::Status),
    ("set-device", Command::SetDevice),
    ("set-token", Command::SetToken),
    ("set-url", Command::SetUrl),
    ("set-apn", Command::SetApn),
    ("set-ca-name", Command::SetCaName),
    ("begin-ca", Command::BeginCa),
    ("discard", Command::Discard),
    ("save", Command::Save),
    ("wipe", Command::Wipe),
    ("reboot", Command::Reboot),
];

/// Writes one reply line (`\r\n`-terminated). Output errors are ignored: a
/// console nobody reads must not stop the collar.
fn line<W: fmt::Write>(out: &mut W, args: fmt::Arguments<'_>) {
    let _ = out.write_fmt(args);
    let _ = out.write_str("\r\n");
}

/// The single argument of a command: present and without inner spaces.
fn one_arg(args: &str) -> Option<&str> {
    (!args.is_empty() && !args.contains(|c: char| c.is_ascii_whitespace())).then_some(args)
}

/// The provisioning console. See the module docs.
pub struct ProvisioningConsole<'b> {
    line: [u8; LINE_CAPACITY],
    line_len: usize,
    overflowed: bool,
    after_cr: bool,
    staged: Staged,
    pem: &'b mut [u8; MAX_STORED_CA_PEM_BYTES],
    pem_state: Pem,
    changed: bool,
    /// Caller-provided firmware line for `status` (empty: none).
    firmware: &'b str,
}

impl fmt::Debug for ProvisioningConsole<'_> {
    /// Shows only what is staged, never values.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProvisioningConsole")
            .field("device_id_staged", &self.staged.device_id.is_some())
            .field("token_staged", &self.staged.token.is_some())
            .field("backend_url_staged", &self.staged.url.is_some())
            .field("apn_staged", &self.staged.apn.is_some())
            .field("ca_cert_name_staged", &self.staged.ca_name.is_some())
            .field(
                "ca_pem_staged",
                &matches!(self.pem_state, Pem::Staged { .. }),
            )
            .field("changed", &self.changed)
            .finish_non_exhaustive()
    }
}

impl<'b> ProvisioningConsole<'b> {
    /// A console with nothing staged, capturing certificates into `pem`.
    pub const fn new(pem: &'b mut [u8; MAX_STORED_CA_PEM_BYTES]) -> Self {
        Self {
            line: [0; LINE_CAPACITY],
            line_len: 0,
            overflowed: false,
            after_cr: false,
            staged: Staged::NONE,
            pem,
            pem_state: Pem::Empty,
            changed: false,
            firmware: "",
        }
    }

    /// Adds a firmware line to `status` (e.g. the board's OTA slot and
    /// `otadata` state). The console never interprets it: it only prints
    /// it, so it knows nothing about how the firmware is updated. Must not
    /// contain secrets; an empty line prints nothing.
    #[must_use]
    pub const fn with_firmware_info(mut self, firmware: &'b str) -> Self {
        self.firmware = firmware;
        self
    }

    /// `true` once `save` or `wipe confirm` changed the flash: the caller
    /// should reboot (or re-read the store) before using the credentials.
    #[must_use]
    pub const fn changed(&self) -> bool {
        self.changed
    }

    /// `true` while `begin-ca` is collecting a certificate.
    #[must_use]
    pub const fn capturing(&self) -> bool {
        matches!(self.pem_state, Pem::Capturing { .. })
    }

    /// Writes the greeting.
    pub fn greet<W: fmt::Write>(&self, out: &mut W) {
        line(
            out,
            format_args!(
                "OK: internet-of-dogs provisioning console; type `help` (input is not echoed)"
            ),
        );
    }

    /// Processes `input`: completes lines and runs each one. Returns
    /// [`ConsoleAction::Reboot`] as soon as a `reboot` line is processed.
    pub async fn feed<F, W>(
        &mut self,
        input: &[u8],
        store: &mut ConfigStore<F>,
        out: &mut W,
    ) -> ConsoleAction
    where
        F: MultiwriteNorFlash,
        W: fmt::Write,
    {
        for &byte in input {
            let after_cr = core::mem::replace(&mut self.after_cr, byte == b'\r');
            match byte {
                b'\n' if after_cr => {}
                b'\r' | b'\n' => {
                    if self.end_line(store, out).await == ConsoleAction::Reboot {
                        return ConsoleAction::Reboot;
                    }
                }
                0x08 | 0x7F => self.line_len = self.line_len.saturating_sub(1),
                _ => match self.line.get_mut(self.line_len) {
                    Some(slot) if !self.overflowed => {
                        *slot = byte;
                        self.line_len += 1;
                    }
                    _ => self.overflowed = true,
                },
            }
        }
        ConsoleAction::Continue
    }

    /// Runs the completed line.
    async fn end_line<F, W>(&mut self, store: &mut ConfigStore<F>, out: &mut W) -> ConsoleAction
    where
        F: MultiwriteNorFlash,
        W: fmt::Write,
    {
        let mut text = [0_u8; LINE_CAPACITY];
        let len = self.line_len;
        if let (Some(dst), Some(src)) = (text.get_mut(..len), self.line.get(..len)) {
            dst.copy_from_slice(src);
        }
        self.line_len = 0;
        let overflowed = core::mem::replace(&mut self.overflowed, false);
        let capturing = self.capturing();

        let decoded = text
            .get(..len)
            .and_then(|bytes| core::str::from_utf8(bytes).ok());
        let Some(text) = decoded.filter(|_| !overflowed) else {
            if capturing {
                self.pem_state = Pem::Empty;
            }
            line(
                out,
                format_args!(
                    "ERR: line discarded ({}){}",
                    if overflowed {
                        "longer than 256 bytes"
                    } else {
                        "not valid UTF-8"
                    },
                    if capturing {
                        "; CA capture aborted, nothing staged"
                    } else {
                        ""
                    }
                ),
            );
            return ConsoleAction::Continue;
        };
        let text = text.trim();

        if capturing {
            self.capture(text, out);
            return ConsoleAction::Continue;
        }
        if text.is_empty() {
            return ConsoleAction::Continue;
        }
        let (verb, args) = text
            .split_once(|c: char| c.is_ascii_whitespace())
            .map_or((text, ""), |(verb, args)| (verb, args.trim()));
        let Some(command) = COMMANDS
            .iter()
            .find(|(name, _)| verb.eq_ignore_ascii_case(name))
            .map(|(_, command)| *command)
        else {
            // The input is not repeated: it might be a misplaced token.
            line(out, format_args!("ERR: unknown command; type `help`"));
            return ConsoleAction::Continue;
        };

        match command {
            Command::Help => {
                line(out, format_args!("OK: commands"));
                for help in HELP {
                    line(out, format_args!("{help}"));
                }
            }
            Command::Status => self.status(store, out).await,
            Command::SetDevice => self.set_device(args, out),
            Command::SetToken => self.set_token(args, out),
            Command::SetUrl => self.set_url(args, out),
            Command::SetApn => self.set_apn(args, out),
            Command::SetCaName => self.set_ca_name(args, out),
            Command::BeginCa => {
                self.pem_state = Pem::Capturing {
                    len: 0,
                    begun: false,
                };
                line(
                    out,
                    format_args!(
                        "OK: paste the PEM certificate (at most {MAX_STORED_CA_PEM_BYTES} bytes); \
                         it ends at {PEM_END}, `cancel` aborts"
                    ),
                );
            }
            Command::Discard => {
                self.staged = Staged::NONE;
                self.pem_state = Pem::Empty;
                line(out, format_args!("OK: staged values discarded"));
            }
            Command::Save => self.save(store, out).await,
            Command::Wipe => self.wipe(args, store, out).await,
            Command::Reboot => {
                if !self.staged.is_empty() || matches!(self.pem_state, Pem::Staged { .. }) {
                    line(
                        out,
                        format_args!("OK: rebooting; staged values were not saved"),
                    );
                } else {
                    line(out, format_args!("OK: rebooting"));
                }
                return ConsoleAction::Reboot;
            }
        }
        ConsoleAction::Continue
    }

    fn set_device<W: fmt::Write>(&mut self, args: &str, out: &mut W) {
        match one_arg(args)
            .and_then(parse_uuid)
            .filter(|id| *id != [0; 16])
        {
            Some(id) => {
                self.staged.device_id = Some(id);
                line(
                    out,
                    format_args!("OK: device_id staged ({})", format_uuid(&id)),
                );
            }
            None => reject(out, ProvisioningError::Invalid(ProvisioningField::DeviceId)),
        }
    }

    fn set_token<W: fmt::Write>(&mut self, args: &str, out: &mut W) {
        let accepted = one_arg(args)
            .filter(|token| is_device_token(token))
            .and_then(|token| <[u8; DEVICE_TOKEN_LEN]>::try_from(token.as_bytes()).ok());
        match accepted {
            Some(token) => {
                self.staged.token = Some(token);
                line(
                    out,
                    format_args!("OK: token staged ({})", Redacted(DEVICE_TOKEN_LEN)),
                );
            }
            None => line(
                out,
                format_args!(
                    "ERR: {}; nothing staged (input {})",
                    ProvisioningError::Invalid(ProvisioningField::DeviceToken),
                    Redacted(args.len())
                ),
            ),
        }
    }

    fn set_url<W: fmt::Write>(&mut self, args: &str, out: &mut W) {
        let Some(url) = one_arg(args) else {
            return reject(
                out,
                ProvisioningError::Invalid(ProvisioningField::BackendUrl),
            );
        };
        match validate_backend_url(url).map(|()| StrBuf::new(url)) {
            Ok(Some(buf)) => {
                self.staged.url = Some(buf);
                line(out, format_args!("OK: backend_url staged ({url})"));
                if url.starts_with("http://") {
                    line(
                        out,
                        format_args!("  note: plain HTTP is for development only"),
                    );
                }
            }
            Ok(None) => reject(
                out,
                ProvisioningError::Invalid(ProvisioningField::BackendUrl),
            ),
            Err(error) => reject(out, error),
        }
    }

    fn set_apn<W: fmt::Write>(&mut self, args: &str, out: &mut W) {
        let apn = match one_arg(args) {
            Some("-") => "",
            Some(apn) => apn,
            None => return reject(out, ProvisioningError::Invalid(ProvisioningField::Apn)),
        };
        match validate_apn(apn).map(|()| StrBuf::new(apn)) {
            Ok(Some(buf)) => {
                self.staged.apn = Some(buf);
                if apn.is_empty() {
                    line(out, format_args!("OK: apn staged (network-assigned)"));
                } else {
                    line(out, format_args!("OK: apn staged ({apn})"));
                }
            }
            Ok(None) => reject(out, ProvisioningError::Invalid(ProvisioningField::Apn)),
            Err(error) => reject(out, error),
        }
    }

    fn set_ca_name<W: fmt::Write>(&mut self, args: &str, out: &mut W) {
        let name = match one_arg(args) {
            Some("-") => "",
            Some(name) => name,
            None => {
                return reject(
                    out,
                    ProvisioningError::Invalid(ProvisioningField::CaCertName),
                );
            }
        };
        let checked = if name.is_empty() {
            Ok(())
        } else {
            validate_ca_cert_name(name)
        };
        match checked.map(|()| StrBuf::new(name)) {
            Ok(Some(buf)) => {
                self.staged.ca_name = Some(buf);
                if name.is_empty() {
                    line(out, format_args!("OK: ca_cert_name cleared (http:// only)"));
                } else {
                    line(out, format_args!("OK: ca_cert_name staged ({name})"));
                }
            }
            Ok(None) => reject(
                out,
                ProvisioningError::Invalid(ProvisioningField::CaCertName),
            ),
            Err(error) => reject(out, error),
        }
    }

    /// One line of a `begin-ca` capture.
    fn capture<W: fmt::Write>(&mut self, text: &str, out: &mut W) {
        let Pem::Capturing { len, begun } = self.pem_state else {
            return;
        };
        if text.eq_ignore_ascii_case("cancel") {
            self.pem_state = Pem::Empty;
            line(
                out,
                format_args!("OK: CA capture cancelled, nothing staged"),
            );
            return;
        }
        if !begun && text != PEM_BEGIN {
            // Text before the certificate (e.g. `openssl` headers) is skipped.
            return;
        }
        let end = len + text.len() + 1;
        let Some(dst) = self.pem.get_mut(len..end) else {
            self.pem_state = Pem::Empty;
            line(
                out,
                format_args!(
                    "ERR: certificate exceeds {MAX_STORED_CA_PEM_BYTES} bytes; CA capture aborted, \
                     nothing staged"
                ),
            );
            return;
        };
        let (body, newline) = dst.split_at_mut(text.len());
        body.copy_from_slice(text.as_bytes());
        newline.fill(b'\n');

        if text != PEM_END {
            self.pem_state = Pem::Capturing {
                len: end,
                begun: true,
            };
            return;
        }
        let pem = self.pem.get(..end).unwrap_or_default();
        match validate_pem(pem) {
            Ok(()) => {
                self.pem_state = Pem::Staged { len: end };
                line(
                    out,
                    format_args!(
                        "OK: CA certificate staged ({end} B, sha256 {})",
                        Hex(sha256(pem).first_chunk::<4>().map_or(&[], |head| head))
                    ),
                );
            }
            Err(error) => {
                self.pem_state = Pem::Empty;
                line(out, format_args!("ERR: {error}; nothing staged"));
            }
        }
    }

    async fn status<F, W>(&self, store: &mut ConfigStore<F>, out: &mut W)
    where
        F: MultiwriteNorFlash,
        W: fmt::Write,
    {
        line(out, format_args!("OK: status"));
        if !self.firmware.is_empty() {
            line(out, format_args!("  firmware: {}", self.firmware));
        }
        let stored = match store.load_provisioning().await {
            Ok(Some(data)) => {
                line(out, format_args!("  stored:  {data}"));
                Some(data)
            }
            Ok(None) => {
                line(out, format_args!("  stored:  no provisioning"));
                None
            }
            Err(error) => {
                line(out, format_args!("  stored:  unreadable ({error})"));
                None
            }
        };
        match store.load_ca_cert_meta().await {
            Ok(Some(meta)) => {
                let expected = stored
                    .as_ref()
                    .map(ProvisioningData::ca_cert_name)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(meta.name());
                let modem = match store.ca_sync_status(expected).await {
                    Ok(CaSyncStatus::Synced(_)) => "synced to the modem",
                    Ok(CaSyncStatus::NeedsSync(_)) => "not synced to the modem yet",
                    Ok(CaSyncStatus::OtherName(_)) => "not the CA the provisioning names",
                    Ok(CaSyncStatus::NotStored) | Err(_) => "sync state unknown",
                };
                line(out, format_args!("  stored CA: {meta}, {modem}"));
            }
            Ok(None) => line(out, format_args!("  stored CA: none")),
            Err(error) => line(out, format_args!("  stored CA: unreadable ({error})")),
        }
        match store.load().await {
            Ok(Some(config)) => line(
                out,
                format_args!(
                    "  stored config: v{} {:?} for device {}",
                    config.config_version,
                    config.tracking_mode,
                    config.device_uuid()
                ),
            ),
            Ok(None) => line(out, format_args!("  stored config: defaults")),
            Err(error) => line(out, format_args!("  stored config: unreadable ({error})")),
        }

        let staged = &self.staged;
        let _ = out.write_str("  staged:  device_id ");
        let _ = match staged.device_id {
            Some(id) => write!(out, "{}", format_uuid(&id)),
            None => out.write_str("-"),
        };
        let _ = match staged.token {
            Some(_) => write!(out, ", token {}", Redacted(DEVICE_TOKEN_LEN)),
            None => out.write_str(", token <unset>"),
        };
        line(out, format_args!(""));
        let apn = staged.apn.as_ref().map_or("-", |apn| {
            if apn.len == 0 {
                "(network-assigned)"
            } else {
                apn.as_str()
            }
        });
        let ca_name = staged.ca_name.as_ref().map_or("-", |name| {
            if name.len == 0 {
                "(cleared)"
            } else {
                name.as_str()
            }
        });
        line(
            out,
            format_args!(
                "           backend_url {}, apn {apn}, ca_cert_name {ca_name}",
                staged.url.as_ref().map_or("-", StrBuf::as_str),
            ),
        );
        match self.pem_state {
            Pem::Staged { len } => {
                let pem = self.pem.get(..len).unwrap_or_default();
                line(
                    out,
                    format_args!(
                        "           CA PEM {len} B, sha256 {}",
                        Hex(sha256(pem).first_chunk::<4>().map_or(&[], |head| head))
                    ),
                );
            }
            Pem::Capturing { .. } | Pem::Empty => {
                line(out, format_args!("           CA PEM -"));
            }
        }
    }

    async fn save<F, W>(&mut self, store: &mut ConfigStore<F>, out: &mut W)
    where
        F: MultiwriteNorFlash,
        W: fmt::Write,
    {
        let pem_len = match self.pem_state {
            Pem::Staged { len } => Some(len),
            Pem::Capturing { .. } | Pem::Empty => None,
        };
        if self.staged.is_empty() && pem_len.is_none() {
            line(out, format_args!("OK: nothing staged; flash unchanged"));
            return;
        }
        let stored = match store.load_provisioning().await {
            Ok(stored) => stored,
            Err(error) => {
                line(
                    out,
                    format_args!("  note: stored provisioning unreadable ({error}); not merged"),
                );
                None
            }
        };

        let staged = &self.staged;
        let token_buf = staged.token;
        let token = match &token_buf {
            Some(bytes) => core::str::from_utf8(bytes).unwrap_or_default(),
            None => stored.as_ref().map_or("", ProvisioningData::device_token),
        };
        let device_id = staged
            .device_id
            .or(stored.as_ref().map(ProvisioningData::device_id));
        let url = staged
            .url
            .as_ref()
            .map(StrBuf::as_str)
            .or(stored.as_ref().map(ProvisioningData::backend_url));
        let apn = staged
            .apn
            .as_ref()
            .map(StrBuf::as_str)
            .or(stored.as_ref().map(ProvisioningData::apn))
            .unwrap_or("");
        let ca_name = staged
            .ca_name
            .as_ref()
            .map(StrBuf::as_str)
            .or(stored.as_ref().map(ProvisioningData::ca_cert_name))
            .unwrap_or("");

        let missing = if device_id.is_none() {
            Some(ProvisioningField::DeviceId)
        } else if token.is_empty() {
            Some(ProvisioningField::DeviceToken)
        } else if url.is_none() {
            Some(ProvisioningField::BackendUrl)
        } else if pem_len.is_some() && ca_name.is_empty() {
            Some(ProvisioningField::CaCertName)
        } else {
            None
        };
        if let Some(field) = missing {
            line(
                out,
                format_args!(
                    "ERR: cannot save: {}; nothing written",
                    ProvisioningError::Missing(field)
                ),
            );
            return;
        }
        let data = match ProvisioningData::new(
            device_id.unwrap_or_default(),
            token,
            url.unwrap_or_default(),
            apn,
            ca_name,
        ) {
            Ok(data) => data,
            Err(error) => {
                line(
                    out,
                    format_args!("ERR: cannot save: {error}; nothing written"),
                );
                return;
            }
        };

        // The certificate first: credentials that name a CA the flash does
        // not hold would be worse than a CA nobody uses yet.
        if let Some(len) = pem_len {
            let pem = self.pem.get(..len).unwrap_or_default();
            match store.save_ca_cert(data.ca_cert_name(), pem).await {
                Ok(meta) => line(out, format_args!("OK: CA certificate saved ({meta})")),
                Err(error) => {
                    line(
                        out,
                        format_args!(
                            "ERR: CA certificate not saved ({error}); nothing else written"
                        ),
                    );
                    return;
                }
            }
            self.changed = true;
        }
        match store.save_provisioning(&data).await {
            Ok(()) => {
                self.changed = true;
                self.staged = Staged::NONE;
                self.pem_state = Pem::Empty;
                line(out, format_args!("OK: provisioning saved ({data})"));
                line(out, format_args!("  type `reboot` to apply"));
            }
            Err(error) => line(out, format_args!("ERR: provisioning not saved ({error})")),
        }
    }

    async fn wipe<F, W>(&mut self, args: &str, store: &mut ConfigStore<F>, out: &mut W)
    where
        F: MultiwriteNorFlash,
        W: fmt::Write,
    {
        if !args.eq_ignore_ascii_case("confirm") {
            line(
                out,
                format_args!(
                    "ERR: `wipe` erases the configuration, credentials and CA certificate; \
                     type `wipe confirm`"
                ),
            );
            return;
        }
        match store.wipe_all().await {
            Ok(()) => {
                self.changed = true;
                self.staged = Staged::NONE;
                self.pem_state = Pem::Empty;
                line(out, format_args!("OK: config partition wiped"));
            }
            Err(error) => line(out, format_args!("ERR: wipe failed ({error})")),
        }
    }
}

/// Reports a refused value without repeating it.
fn reject<W: fmt::Write>(out: &mut W, error: ProvisioningError) {
    line(out, format_args!("ERR: {error}; nothing staged"));
}

#[cfg(test)]
mod tests;
