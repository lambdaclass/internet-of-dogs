//! The HTTP(S) client (`AT+SH*`) and the certificate store (`AT+CFS*`).

use super::SIM_BODY_CAPACITY;
use super::core::{Input, SimCore};
use crate::http::HttpMethod;

/// First byte of every generated [`SimBody::Image`] (the ESP app image
/// magic).
pub const SIM_IMAGE_MAGIC: u8 = 0xE9;

/// Bytes planted at offset 1 of every 4 KiB of a [`SimBody::Image`]: AT
/// framing that a driver parsing the body as text instead of by its
/// announced length would trip over.
const SIM_IMAGE_TRAP: &[u8] = b"\r\nOK\r\n\r\nERROR\r\n+SHREAD: 4\r\n+APP PDP: 0,DEACTIVE\r\n";

/// Byte `index` of the generated image [`SimBody::Image`]`{ seed, .. }`:
/// [`SIM_IMAGE_MAGIC`] first, AT framing planted at offset 1 of every
/// 4 KiB, pseudo-random bytes elsewhere. Pure, so tests can hash the
/// expected image without storing it.
#[must_use]
pub fn sim_image_byte(seed: u32, index: usize) -> u8 {
    if index == 0 {
        return SIM_IMAGE_MAGIC;
    }
    if let Some(&byte) = (index % 4096)
        .checked_sub(1)
        .and_then(|trap| SIM_IMAGE_TRAP.get(trap))
    {
        return byte;
    }
    // A 32-bit avalanche mix of (seed, index); `index` wraps above 4 GiB,
    // far beyond any simulated image.
    let mut x = seed ^ (index as u32).wrapping_mul(0x9E37_79B9);
    x ^= x >> 16;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    x = x.wrapping_mul(0xC2B2_AE35);
    x ^= x >> 16;
    x.to_le_bytes()[0]
}

/// The body the simulated modem serves to `GET` requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SimBody<'a> {
    /// These bytes.
    Static(&'a [u8]),
    /// `len` bytes of [`sim_image_byte`]`(seed, ..)`, generated on the fly.
    Image {
        /// Image length, bytes.
        len: u32,
        /// Generator seed.
        seed: u32,
    },
}

impl SimBody<'_> {
    /// Length, bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Static(bytes) => bytes.len(),
            Self::Image { len, .. } => usize::try_from(*len).unwrap_or(usize::MAX),
        }
    }

    /// `true` for an empty body.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Byte `index`, `None` past the end.
    #[must_use]
    pub fn byte(&self, index: usize) -> Option<u8> {
        match self {
            Self::Static(bytes) => bytes.get(index).copied(),
            Self::Image { seed, .. } => (index < self.len()).then(|| sim_image_byte(*seed, index)),
        }
    }
}

/// Session settings accepted as they come.
const ACCEPTED_SETTINGS: [&str; 4] = ["AT+SHCONF=", "AT+CSSLCFG=", "AT+SHSSL=", "AT+SHAHEAD="];

impl SimCore<'_> {
    /// The HTTP and certificate commands. `false`: not one of them.
    pub(super) fn respond_http(&mut self, command: &str) -> bool {
        match command {
            "AT+SHCHEAD" | "AT+CFSINIT" | "AT+CFSTERM" => self.ok(),
            "AT+SHCONN" if self.pdp_active => {
                self.http_connected = true;
                self.ok();
            }
            "AT+SHDISC" if self.http_connected => {
                self.http_connected = false;
                self.ok();
            }
            "AT+SHCONN" | "AT+SHDISC" => self.error(),
            _ if ACCEPTED_SETTINGS
                .iter()
                .any(|prefix| command.starts_with(prefix)) =>
            {
                self.ok();
            }
            _ => match command.split_once('=') {
                Some(("AT+SHBOD", args)) => self.shbod(args),
                Some(("AT+SHREQ", args)) => self.shreq(args),
                Some(("AT+SHREAD", args)) => self.shread(args),
                Some(("AT+CFSWFILE", args)) => self.cfswfile(args),
                _ => return false,
            },
        }
        true
    }

    /// `AT+SHBOD=<len>,<timeout>`: prompts for the request body.
    fn shbod(&mut self, args: &str) {
        let len = args
            .split(',')
            .next()
            .and_then(|len| len.parse::<usize>().ok())
            .filter(|len| *len > 0 && *len <= SIM_BODY_CAPACITY);
        match len {
            Some(len) if self.http_connected => {
                self.body_len = 0;
                self.input = Input::Body { remaining: len };
                self.rx.push(b"\r\n> ");
            }
            _ => self.error(),
        }
    }

    /// `AT+CFSWFILE=<dir>,"<name>",<mode>,<len>,<timeout>`: prompts for the
    /// certificate.
    fn cfswfile(&mut self, args: &str) {
        let len = args
            .split(',')
            .nth(3)
            .and_then(|len| len.parse::<usize>().ok())
            .filter(|len| *len > 0);
        match len {
            Some(len) => {
                self.input = Input::File { remaining: len };
                self.rx.push(b"\r\nDOWNLOAD\r\n");
            }
            None => self.error(),
        }
    }

    /// `AT+SHREQ="<path>",<type>`: `GET` (1) and `POST` (3).
    fn shreq(&mut self, args: &str) {
        let method = match args
            .rsplit_once(',')
            .and_then(|(_, code)| code.trim().parse::<u8>().ok())
        {
            Some(1) => HttpMethod::Get,
            Some(3) => HttpMethod::Post,
            _ => {
                self.error();
                return;
            }
        };
        if !self.http_connected {
            self.error();
            return;
        }
        self.stats.http_requests += 1;
        if self.config.drop_pdp_on_request {
            self.drop_pdp();
            return;
        }
        self.http_method = Some(method);
        let status = match method {
            HttpMethod::Get => {
                self.stats.http_get_requests += 1;
                self.config.http_get_status
            }
            HttpMethod::Post => self.response_status.unwrap_or(self.config.http_status),
        };
        let len = self.body_len();
        let name = method.as_str();
        self.ok();
        self.info(format_args!("+SHREQ: \"{name}\",{status},{len}"));
    }

    /// The network drops the data session: the HTTP session goes with it,
    /// the pending command fails.
    fn drop_pdp(&mut self) {
        self.pdp_active = false;
        self.http_connected = false;
        self.info(format_args!("+APP PDP: 0,DEACTIVE"));
        self.error();
    }

    /// The body of the current `POST` response.
    fn response_body(&self) -> &[u8] {
        match self.response_status {
            Some(_) => self.response.get(..self.response_len).unwrap_or(&[]),
            None => self.config.http_body,
        }
    }

    const fn serving_get(&self) -> bool {
        matches!(self.http_method, Some(HttpMethod::Get))
    }

    /// Length of the current response body.
    fn body_len(&self) -> usize {
        if self.serving_get() {
            self.config.http_get_body.len()
        } else {
            self.response_body().len()
        }
    }

    /// Byte `index` of the current response body, as sent.
    fn body_byte(&self, index: usize) -> Option<u8> {
        if !self.serving_get() {
            return self.response_body().get(index).copied();
        }
        let byte = self.config.http_get_body.byte(index)?;
        let corrupt = self
            .config
            .get_corrupt_at
            .and_then(|at| usize::try_from(at).ok())
            == Some(index);
        Some(if corrupt { byte ^ 0x01 } else { byte })
    }

    /// `AT+SHREAD=<offset>,<len>`: up to `len` bytes from `offset`. Like the
    /// SIM7080G, an offset past the end or a zero length is an `ERROR`.
    fn shread(&mut self, args: &str) {
        let mut fields = args
            .split(',')
            .map(|field| field.trim().parse::<usize>().ok());
        let (Some(Some(offset)), Some(Some(requested)), None) =
            (fields.next(), fields.next(), fields.next())
        else {
            self.error();
            return;
        };
        let total = self.body_len();
        if !self.http_connected || requested == 0 || offset >= total {
            self.error();
            return;
        }
        let len = requested.min(total - offset);
        if self.serving_get() {
            let drop_at = self
                .config
                .get_drop_pdp_at
                .and_then(|at| usize::try_from(at).ok());
            if drop_at.is_some_and(|at| (offset..offset + len).contains(&at)) {
                self.config.get_drop_pdp_at = None;
                self.drop_pdp();
                return;
            }
            self.stats.http_get_bytes += len;
        }
        // Copied out first: the response and the RX queue are both fields of
        // `self`.
        let mut chunk = [0_u8; 512];
        let mut sent = 0;
        if !self.config.shread_before_ok {
            self.ok();
        }
        self.info(format_args!("+SHREAD: {len}"));
        while sent < len {
            let start = offset + sent;
            let step = (len - sent).min(chunk.len());
            let mut copied = 0;
            for (index, slot) in (start..start + step).zip(chunk.iter_mut()) {
                let Some(byte) = self.body_byte(index) else {
                    break;
                };
                *slot = byte;
                copied += 1;
            }
            self.rx.push(chunk.get(..copied).unwrap_or(&[]));
            if copied == 0 {
                break;
            }
            sent += copied;
        }
        self.rx.push(b"\r\n");
        if self.config.shread_before_ok {
            self.ok();
        }
        self.stats.http_reads += 1;
    }
}
