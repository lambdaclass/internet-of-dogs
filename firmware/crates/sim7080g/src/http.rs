//! The SIM7080G built-in HTTP(S) client (`AT+SH*`) and TLS configuration.
//!
//! One telemetry upload ([`Modem::http_post_json`]):
//!
//! ```text
//! AT+SHDISC                                  (best effort: clear a stale session)
//! AT+SHCONF="URL","https://api.example.com"
//! AT+SHCONF="BODYLEN",1024
//! AT+SHCONF="HEADERLEN",350
//! AT+CSSLCFG="sslversion",1,3                (TLS 1.2; HTTPS only)
//! AT+CSSLCFG="sni",1,"api.example.com"       (best effort; HTTPS only)
//! AT+SHSSL=1,"<ca>"                          (or AT+SHSSL=0,"" for plain HTTP, best effort)
//! AT+SHCONN
//! AT+SHCHEAD
//! AT+SHAHEAD="Content-Type","application/json"
//! AT+SHAHEAD="Authorization","Bearer <token>"   (optional; wiped from RAM after use)
//! AT+SHBOD=<len>,10000   > <body>   OK
//! AT+SHREQ="<path>",3    OK   +SHREQ: "POST",<status>,<len>
//! AT+SHREAD=0,512        OK   +SHREAD: 512 <bytes>     (as many chunks as
//! AT+SHREAD=512,512      OK   +SHREAD: 512 <bytes>      the BodySink wants)
//! ...
//! AT+SHDISC                                  (always attempted)
//! ```
//!
//! A download ([`Modem::http_get_with`], e.g. a firmware image) runs the
//! same session set-up without the `Content-Type` header and body, then
//! `AT+SHREQ="<path>",1` (`+SHREQ: "GET",<status>,<len>`), refuses a body
//! longer than the caller's `max_bytes` before reading any of it, and reads
//! the whole body in [`SHREAD_CHUNK_BYTES`] blocks into a [`DownloadSink`],
//! with no [`MAX_RESPONSE_SCAN_BYTES`] cap.
//!
//! # Reading the response
//!
//! The modem keeps the whole response body and hands it out with
//! `AT+SHREAD=<offset>,<len>`. A `201` batch answer echoes every stored
//! telemetry row, the geofence status and any alerts **before** the
//! piggybacked `"config"`, so it is routinely several KiB. Instead of one
//! buffer, the body is streamed in [`SHREAD_CHUNK_BYTES`] chunks into a
//! [`BodySink`] (e.g. [`crate::config_json::ConfigExtractor`], which keeps
//! only the `"config"` object), straight out of the 128-byte UART receive
//! buffer. The sink decides how much it wants from the status and length,
//! and can stop early; at most [`MAX_RESPONSE_SCAN_BYTES`] are read. A
//! plain `&mut [u8]` buffer works through [`SliceSink`].
//!
//! A [`DownloadSink`] gets each block **between** two AT commands instead,
//! once the block has been read completely, and may `.await` (program
//! flash, feed a watchdog) for as long as it needs: the modem sends nothing
//! until the next `AT+SHREAD`, so nothing can overrun the UART receive
//! buffer meanwhile. Every [`BodySink`] is also a [`DownloadSink`].
//!
//! Every caller-provided string (URL, path, token, certificate name) is
//! validated before the first byte is sent, so no input can inject a quote,
//! CR or LF into an AT command or an HTTP header.

use tracker_core::UploadOutcome;

use crate::at::{CMD_BUF_LEN, CmdBuf, Prompt, check_quoted_arg};
use crate::cell::CellInfo;
use crate::error::ModemError;
use crate::modem::Modem;
use crate::platform::{ModemControl, Transport};
use crate::state::{Booted, CellularActive};
use crate::timing;

/// Largest request body the modem accepts: the ceiling of
/// `AT+SHCONF="BODYLEN",<len>` and of `AT+SHBOD`.
pub const MAX_HTTP_BODY_BYTES: usize = 1024;

/// Body budget for one telemetry batch.
///
/// Batches are assembled up to this size, leaving 64 bytes below
/// [`MAX_HTTP_BODY_BYTES`] for the framing added around the encoded fixes
/// (JSON array/object delimiters, separators, a trailing envelope), so a
/// maximal batch can never trip the modem limit.
pub const SAFE_BATCH_BODY_BYTES: usize = 960;

const _: () = assert!(SAFE_BATCH_BODY_BYTES < MAX_HTTP_BODY_BYTES);

/// Header budget configured with `AT+SHCONF="HEADERLEN"` (modem maximum).
pub const HTTP_HEADER_LEN: usize = 350;

/// Longest base URL (`scheme://host[:port]`) accepted.
pub const MAX_URL_LEN: usize = 128;

/// Longest request path accepted.
pub const MAX_PATH_LEN: usize = 128;

/// Longest bearer token accepted.
pub const MAX_TOKEN_LEN: usize = 200;

/// Longest certificate file name accepted.
pub const MAX_CERT_NAME_LEN: usize = 32;

// The longest command that carries each of these fits the command buffer.
const _: () = {
    assert!("AT+SHCONF=\"URL\",\"\"".len() + MAX_URL_LEN <= CMD_BUF_LEN);
    assert!("AT+SHREQ=\"\",3".len() + MAX_PATH_LEN <= CMD_BUF_LEN);
    assert!("AT+SHAHEAD=\"Authorization\",\"Bearer \"".len() + MAX_TOKEN_LEN <= CMD_BUF_LEN);
    assert!("AT+CFSWFILE=3,\"\",0,10240,10000".len() + MAX_CERT_NAME_LEN <= CMD_BUF_LEN);
};

/// Largest certificate `AT+CFSWFILE` writes in one go.
pub const MAX_CA_CERT_BYTES: usize = 10_240;

/// SSL context used for HTTPS.
pub const SSL_CONTEXT: u8 = 1;

/// `AT+CFSWFILE` directory index of `/customer/`, where certificates live.
pub const CUSTOMER_DIR: u8 = 3;

/// Timeout argument of `AT+SHBOD` and `AT+CFSWFILE`, milliseconds.
const DATA_INPUT_TIMEOUT_MS: u32 = 10_000;

/// Request method codes of `AT+SHREQ=<url>,<type>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum HttpMethod {
    /// `GET`
    Get = 1,
    /// `POST`, used for telemetry uploads.
    Post = 3,
}

impl HttpMethod {
    /// The numeric `<type>` argument of `AT+SHREQ`.
    #[must_use]
    pub const fn shreq_code(self) -> u8 {
        self as u8
    }

    /// The method name, as the modem reports it in `+SHREQ: "<method>",..`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
        }
    }
}

/// Backend telemetry ingestion path (`POST`, one `TelemetryRequest` object).
pub const TELEMETRY_PATH: &str = "/api/v1/telemetry";

/// Backend batch ingestion path (`POST`,
/// `{"device_id":"<uuid>","points":[...]}`, see
/// [`crate::json::encode_telemetry_batch_json`]).
pub const TELEMETRY_BATCH_PATH: &str = "/api/v1/telemetry/batch";

/// Bytes requested per `AT+SHREAD=<offset>,<len>`: about 45 ms of UART time
/// at 115200 baud, well inside one command deadline.
pub const SHREAD_CHUNK_BYTES: usize = 512;

/// Most response bytes read for one request, whatever the sink wants
/// (~1.5 s of UART time at 115200 baud). A `"config"` that starts beyond it
/// is reported as truncated rather than read forever.
pub const MAX_RESPONSE_SCAN_BYTES: usize = 16 * 1024;

/// Where the response body goes, chunk by chunk (see the module docs).
pub trait BodySink {
    /// Called once the status is known: how many bytes of the
    /// `content_length`-byte body to read from offset 0 (`0` skips the
    /// body). Clamped to `content_length` and [`MAX_RESPONSE_SCAN_BYTES`].
    fn wanted(&mut self, status: u16, content_length: usize) -> usize;

    /// The next bytes of the body, in order. Return `false` to stop reading:
    /// the current `AT+SHREAD` block is still drained, but no further chunk
    /// is requested.
    fn consume(&mut self, chunk: &[u8]) -> bool;
}

/// Where a downloaded body goes, block by block ([`Modem::http_get_with`];
/// see the module docs for how it differs from [`BodySink`]).
#[allow(
    async_fn_in_trait,
    reason = "single-core Embassy executor: futures never cross threads, so no Send bound is needed"
)]
pub trait DownloadSink {
    /// Called once the status is known and the length is within the
    /// caller's limit: how many bytes of the `content_length`-byte body to
    /// read from offset 0 (`0` skips the body). Clamped to `content_length`.
    fn begin(&mut self, status: u16, content_length: usize) -> usize;

    /// The next block of the body (at most [`SHREAD_CHUNK_BYTES`] bytes),
    /// in order. Return `false` to stop: no further block is requested.
    async fn write_block(&mut self, block: &[u8]) -> bool;
}

impl<B: BodySink + ?Sized> DownloadSink for B {
    fn begin(&mut self, status: u16, content_length: usize) -> usize {
        self.wanted(status, content_length)
    }

    async fn write_block(&mut self, block: &[u8]) -> bool {
        self.consume(block)
    }
}

/// A [`BodySink`] that copies the start of the body into a buffer and
/// stops once the buffer is full. An empty buffer skips the body.
#[derive(Debug)]
pub struct SliceSink<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> SliceSink<'a> {
    /// A sink filling `buf` from its start.
    #[must_use]
    pub const fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, len: 0 }
    }

    /// Bytes copied so far.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// `true` if nothing was copied.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl BodySink for SliceSink<'_> {
    fn wanted(&mut self, _status: u16, content_length: usize) -> usize {
        content_length.min(self.buf.len())
    }

    fn consume(&mut self, chunk: &[u8]) -> bool {
        if let Some(free) = self.buf.get_mut(self.len..) {
            let take = chunk.len().min(free.len());
            if let (Some(dst), Some(src)) = (free.get_mut(..take), chunk.get(..take)) {
                dst.copy_from_slice(src);
                self.len += take;
            }
        }
        self.len < self.buf.len()
    }
}

/// Transport security of an endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TlsConfig<'a> {
    /// Plain HTTP, for local development only.
    PlainHttp,
    /// HTTPS with TLS 1.2, verifying the server against a CA certificate
    /// stored in the modem with [`Modem::provision_ca_cert`].
    Tls12 {
        /// File name of the CA certificate in the modem's `/customer/` dir.
        ca_cert_name: &'a str,
    },
}

/// Where uploads go.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct HttpEndpoint<'a> {
    /// `https://host[:port]` (or `http://` with [`TlsConfig::PlainHttp`]),
    /// without a path.
    pub base_url: &'a str,
    /// Transport security; must match the URL scheme.
    pub tls: TlsConfig<'a>,
    /// Device bearer token sent as `Authorization: Bearer <token>`.
    pub bearer_token: Option<&'a str>,
}

impl core::fmt::Debug for HttpEndpoint<'_> {
    /// Never prints the bearer token.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("HttpEndpoint")
            .field("base_url", &self.base_url)
            .field("tls", &self.tls)
            .field("bearer_token", &self.bearer_token.map(|_| "<redacted>"))
            .finish()
    }
}

impl HttpEndpoint<'_> {
    /// Validates every field (see the module docs).
    ///
    /// # Errors
    ///
    /// [`ModemError::InvalidArgument`] naming the offending field.
    pub fn validate(&self) -> Result<(), ModemError> {
        let (scheme_ok, authority) = match (self.tls, self.base_url.split_once("://")) {
            (TlsConfig::Tls12 { .. }, Some(("https", authority))) => (true, authority),
            (TlsConfig::PlainHttp, Some(("http", authority))) => (true, authority),
            _ => (false, ""),
        };
        check_quoted_arg("base_url", self.base_url, MAX_URL_LEN)?;
        let authority_ok = !authority.is_empty()
            && authority
                .bytes()
                .all(|byte| !matches!(byte, b'/' | b'?' | b'#' | b'@' | b' '));
        if !scheme_ok || !authority_ok {
            return Err(ModemError::InvalidArgument("base_url"));
        }
        if let TlsConfig::Tls12 { ca_cert_name } = self.tls {
            check_file_name(ca_cert_name)?;
        }
        if let Some(token) = self.bearer_token {
            check_quoted_arg("bearer_token", token, MAX_TOKEN_LEN)?;
            if token.is_empty() || token.contains(' ') {
                return Err(ModemError::InvalidArgument("bearer_token"));
            }
        }
        Ok(())
    }

    /// The host part of the URL (for TLS SNI).
    fn host(&self) -> &str {
        let authority = self
            .base_url
            .split_once("://")
            .map_or(self.base_url, |(_, authority)| authority);
        authority
            .rsplit_once(':')
            .filter(|(_, port)| port.bytes().all(|byte| byte.is_ascii_digit()))
            .map_or(authority, |(host, _)| host)
    }
}

/// Checks a request path: starts with `/`, visible ASCII without `"` or `\`.
///
/// # Errors
///
/// [`ModemError::InvalidArgument`].
pub fn check_path(path: &str) -> Result<(), ModemError> {
    check_quoted_arg("path", path, MAX_PATH_LEN)?;
    if !path.starts_with('/') || path.contains(' ') {
        return Err(ModemError::InvalidArgument("path"));
    }
    Ok(())
}

/// Checks a modem file name: `[A-Za-z0-9._-]{1,32}`.
///
/// # Errors
///
/// [`ModemError::InvalidArgument`].
pub fn check_file_name(name: &str) -> Result<(), ModemError> {
    let safe = !name.is_empty()
        && name.len() <= MAX_CERT_NAME_LEN
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    if safe {
        Ok(())
    } else {
        Err(ModemError::InvalidArgument("ca_cert_name"))
    }
}

/// The backend's answer to one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HttpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Response body length reported by the modem, bytes.
    pub content_length: u32,
    /// Bytes of the body handed to the caller's buffer, [`BodySink`] or
    /// [`DownloadSink`].
    pub body_len: usize,
    /// `AT+SHREAD` commands issued.
    pub reads: u16,
    /// What the status means for the upload queue.
    pub outcome: UploadOutcome,
}

impl<T: Transport, C: ModemControl, S: Booted> Modem<T, C, S> {
    /// Stores a PEM CA certificate in the modem file system and converts it
    /// for TLS: `AT+CFSINIT`, `AT+CFSWFILE=3,"<name>",0,<len>,10000`
    /// (`DOWNLOAD` prompt, raw bytes, `OK`), `AT+CFSTERM`,
    /// `AT+CSSLCFG="convert",2,"<name>"`.
    ///
    /// Needs no network; typically run once at provisioning.
    ///
    /// # Errors
    ///
    /// [`ModemError::InvalidArgument`] for an unsafe name or an empty
    /// certificate, [`ModemError::BodyTooLarge`] above
    /// [`MAX_CA_CERT_BYTES`], or the failing AT command.
    pub async fn provision_ca_cert(&mut self, name: &str, pem: &[u8]) -> Result<(), ModemError> {
        check_file_name(name)?;
        if pem.is_empty() {
            return Err(ModemError::InvalidArgument("pem"));
        }
        if pem.len() > MAX_CA_CERT_BYTES {
            return Err(ModemError::BodyTooLarge {
                len: pem.len(),
                max: MAX_CA_CERT_BYTES,
            });
        }
        self.exec_ok(b"AT+CFSINIT").await?;
        let written = match CmdBuf::format(format_args!(
            "AT+CFSWFILE={CUSTOMER_DIR},\"{name}\",0,{},{DATA_INPUT_TIMEOUT_MS}",
            pem.len()
        )) {
            Ok(command) => {
                self.exec_payload(
                    command.as_bytes(),
                    Prompt::Download,
                    pem,
                    timing::COMMAND_TIMEOUT_MS + DATA_INPUT_TIMEOUT_MS,
                )
                .await
            }
            Err(error) => Err(error),
        };
        // The file system session is closed even if the write failed.
        let closed = self.exec_ok(b"AT+CFSTERM").await;
        written?;
        closed?;
        self.exec_fmt(
            timing::COMMAND_TIMEOUT_MS,
            format_args!("AT+CSSLCFG=\"convert\",2,\"{name}\""),
        )
        .await
    }
}

/// What [`Modem::http_post_json_encoded_with`] asks the modem once the HTTP
/// session is open, because the attach could not tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LateReads {
    /// The signal strength.
    pub(crate) rssi: bool,
    /// The serving cell.
    pub(crate) cell: bool,
}

/// The answers to [`LateReads`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LateAnswers {
    /// `AT+CSQ`, dBm.
    pub(crate) rssi_dbm: Option<i16>,
    /// The serving cell.
    pub(crate) cell: Option<CellInfo>,
}

impl<T: Transport, C: ModemControl> Modem<T, C, CellularActive> {
    /// POSTs `body` (`application/json`) to `endpoint` + `path` and returns
    /// the status, copying up to `response.len()` bytes of the response body
    /// into `response` (pass `&mut []` to skip reading it).
    ///
    /// `AT+SHDISC` is always attempted before returning, success or not.
    ///
    /// # Errors
    ///
    /// As [`Self::http_post_json_with`].
    pub async fn http_post_json(
        &mut self,
        endpoint: &HttpEndpoint<'_>,
        path: &str,
        body: &[u8],
        response: &mut [u8],
    ) -> Result<HttpResponse, ModemError> {
        self.http_post_json_with(endpoint, path, body, &mut SliceSink::new(response))
            .await
    }

    /// POSTs `body` (`application/json`) to `endpoint` + `path` and streams
    /// the response body into `sink` in [`SHREAD_CHUNK_BYTES`] chunks
    /// (`AT+SHREAD=<offset>,<len>`), as much as [`BodySink::wanted`] asks
    /// for, up to [`MAX_RESPONSE_SCAN_BYTES`].
    ///
    /// `AT+SHDISC` is always attempted before returning, success or not.
    ///
    /// # Errors
    ///
    /// Validation errors before any I/O ([`ModemError::BodyTooLarge`] above
    /// [`MAX_HTTP_BODY_BYTES`], [`ModemError::InvalidArgument`]);
    /// [`ModemError::PdpDeactivated`] when the network dropped the data
    /// session before or during the request; otherwise the failing step.
    pub async fn http_post_json_with<B: BodySink + ?Sized>(
        &mut self,
        endpoint: &HttpEndpoint<'_>,
        path: &str,
        body: &[u8],
        sink: &mut B,
    ) -> Result<HttpResponse, ModemError> {
        if body.len() > MAX_HTTP_BODY_BYTES {
            return Err(ModemError::BodyTooLarge {
                len: body.len(),
                max: MAX_HTTP_BODY_BYTES,
            });
        }
        endpoint.validate()?;
        check_path(path)?;
        if self.pdp_dropped() {
            return Err(ModemError::PdpDeactivated);
        }

        // A session left open by an earlier failure makes SHCONF fail.
        let _ = self.exec_ok(b"AT+SHDISC").await;
        let result = self.post_steps(endpoint, path, body, sink).await;
        let _ = self.exec_ok(b"AT+SHDISC").await;
        match result {
            Err(_) if self.pdp_dropped() => Err(ModemError::PdpDeactivated),
            other => other,
        }
    }

    /// As [`Self::http_post_json_with`], for a body that needs the signal
    /// strength or the serving cell of the session that carries it: opens
    /// the session first, asks once for what `late` names (`AT+CSQ`, then
    /// [`Self::read_cell_info`]), then calls `encode` with the answers
    /// (`None`: not asked, not known, or the read failed) and POSTs the body
    /// it returns.
    ///
    /// `AT+SHCONN` keeps the LTE bearer busy for seconds (2.8 s for DNS, TCP
    /// and TLS on hardware, `docs/hardware-modem-upload-log.md`), so a modem
    /// that answered `+CSQ: 99,99` during a fast attach gets that long to
    /// measure the signal, at no extra wait. That the answer is known by then
    /// is expected, not yet captured on hardware.
    ///
    /// The outer result is the modem's, with the errors of
    /// [`Self::http_post_json_with`]. The inner one is a failure of `encode`,
    /// or [`ModemError::BodyTooLarge`] for its body: nothing was POSTed, and
    /// the session is closed like any other.
    pub(crate) async fn http_post_json_encoded_with<'b, F, B>(
        &mut self,
        endpoint: &HttpEndpoint<'_>,
        path: &str,
        late: LateReads,
        encode: F,
        sink: &mut B,
    ) -> Result<Result<HttpResponse, ModemError>, ModemError>
    where
        F: FnOnce(LateAnswers) -> Result<&'b [u8], ModemError>,
        B: BodySink + ?Sized,
    {
        endpoint.validate()?;
        check_path(path)?;
        if self.pdp_dropped() {
            return Err(ModemError::PdpDeactivated);
        }

        let _ = self.exec_ok(b"AT+SHDISC").await;
        let result = self
            .encoded_post_steps(endpoint, path, late, encode, sink)
            .await;
        let _ = self.exec_ok(b"AT+SHDISC").await;
        match result {
            Err(_) if self.pdp_dropped() => Err(ModemError::PdpDeactivated),
            other => other,
        }
    }

    /// GETs `endpoint` + `path` and streams the whole response body into
    /// `sink` in [`SHREAD_CHUNK_BYTES`] blocks (`AT+SHREAD=<offset>,<len>`),
    /// as much as [`DownloadSink::begin`] asks for. A body longer than
    /// `max_bytes` is refused from its announced length before any of it is
    /// read. There is no [`MAX_RESPONSE_SCAN_BYTES`] cap: a firmware image
    /// is read to its end. The sink may stop early
    /// ([`DownloadSink::write_block`] returning `false`); the response then
    /// reports the bytes handed over in [`HttpResponse::body_len`].
    ///
    /// `AT+SHDISC` is always attempted before the request (a stale session
    /// makes `AT+SHCONF` fail) and before returning, success or not.
    ///
    /// # Errors
    ///
    /// Validation errors before any I/O ([`ModemError::InvalidArgument`]);
    /// [`ModemError::BodyTooLarge`] if the announced length exceeds
    /// `max_bytes`; [`ModemError::PdpDeactivated`] when the network dropped
    /// the data session before or during the request or the download;
    /// otherwise the failing step.
    pub async fn http_get_with<D: DownloadSink + ?Sized>(
        &mut self,
        endpoint: &HttpEndpoint<'_>,
        path: &str,
        max_bytes: usize,
        sink: &mut D,
    ) -> Result<HttpResponse, ModemError> {
        endpoint.validate()?;
        check_path(path)?;
        if self.pdp_dropped() {
            return Err(ModemError::PdpDeactivated);
        }

        let _ = self.exec_ok(b"AT+SHDISC").await;
        let result = self.get_steps(endpoint, path, max_bytes, sink).await;
        let _ = self.exec_ok(b"AT+SHDISC").await;
        match result {
            // Refused from the announced length: not a network failure.
            Err(error @ ModemError::BodyTooLarge { .. }) => Err(error),
            Err(_) if self.pdp_dropped() => Err(ModemError::PdpDeactivated),
            other => other,
        }
    }

    /// Configures the `AT+SH*` client for `endpoint` (URL, buffer sizes,
    /// TLS), connects, and sets the request headers: `Content-Type` if
    /// given, then the bearer token if any.
    async fn open_session(
        &mut self,
        endpoint: &HttpEndpoint<'_>,
        content_type: Option<&str>,
    ) -> Result<(), ModemError> {
        let timeout_ms = timing::COMMAND_TIMEOUT_MS;
        self.exec_fmt(
            timeout_ms,
            format_args!("AT+SHCONF=\"URL\",\"{}\"", endpoint.base_url),
        )
        .await?;
        self.exec_fmt(
            timeout_ms,
            format_args!("AT+SHCONF=\"BODYLEN\",{MAX_HTTP_BODY_BYTES}"),
        )
        .await?;
        self.exec_fmt(
            timeout_ms,
            format_args!("AT+SHCONF=\"HEADERLEN\",{HTTP_HEADER_LEN}"),
        )
        .await?;
        match endpoint.tls {
            TlsConfig::Tls12 { ca_cert_name } => {
                self.exec_fmt(
                    timeout_ms,
                    format_args!("AT+CSSLCFG=\"sslversion\",{SSL_CONTEXT},3"),
                )
                .await?;
                // SNI is required by most CDN-fronted hosts; older modem
                // firmware lacks the option, so it is best effort.
                let _ = self
                    .exec_fmt(
                        timeout_ms,
                        format_args!("AT+CSSLCFG=\"sni\",{SSL_CONTEXT},\"{}\"", endpoint.host()),
                    )
                    .await;
                self.exec_fmt(
                    timeout_ms,
                    format_args!("AT+SHSSL={SSL_CONTEXT},\"{ca_cert_name}\""),
                )
                .await?;
            }
            TlsConfig::PlainHttp => {
                // The URL scheme already selects plain TCP; clearing the SSL
                // binding is belt and braces and may be rejected.
                let _ = self.exec_ok(b"AT+SHSSL=0,\"\"").await;
            }
        }
        self.exec_fmt(timing::HTTP_CONNECT_TIMEOUT_MS, format_args!("AT+SHCONN"))
            .await?;
        self.exec_ok(b"AT+SHCHEAD").await?;
        if let Some(content_type) = content_type {
            self.exec_fmt(
                timeout_ms,
                format_args!("AT+SHAHEAD=\"Content-Type\",\"{content_type}\""),
            )
            .await?;
        }
        if let Some(token) = endpoint.bearer_token {
            // `CmdBuf` wipes the token from RAM when dropped.
            self.exec_fmt(
                timeout_ms,
                format_args!("AT+SHAHEAD=\"Authorization\",\"Bearer {token}\""),
            )
            .await?;
        }
        Ok(())
    }

    /// Sends `AT+SHREQ="<path>",<method>` and waits for its `+SHREQ` result
    /// (or a PDP drop).
    async fn request(
        &mut self,
        path: &str,
        method: HttpMethod,
    ) -> Result<crate::urc::HttpResult, ModemError> {
        self.at.urcs_mut().http_response = None;
        self.exec_fmt(
            timing::COMMAND_TIMEOUT_MS,
            format_args!("AT+SHREQ=\"{path}\",{}", method.shreq_code()),
        )
        .await?;
        if let Some(result) = self.at.urcs().http_response {
            return Ok(result);
        }
        let urc = self
            .wait_urc(timing::HTTP_REQUEST_TIMEOUT_MS, &mut |urc| {
                matches!(urc, crate::urc::Urc::HttpResponse(_))
                    || *urc == crate::urc::Urc::PdpDeactive { context: 0 }
            })
            .await?;
        match urc {
            crate::urc::Urc::HttpResponse(result) => Ok(result),
            _ => Err(ModemError::PdpDeactivated),
        }
    }

    async fn post_steps<B: BodySink + ?Sized>(
        &mut self,
        endpoint: &HttpEndpoint<'_>,
        path: &str,
        body: &[u8],
        sink: &mut B,
    ) -> Result<HttpResponse, ModemError> {
        self.open_session(endpoint, Some("application/json"))
            .await?;
        self.post_in_session(path, body, sink).await
    }

    async fn encoded_post_steps<'b, F, B>(
        &mut self,
        endpoint: &HttpEndpoint<'_>,
        path: &str,
        late: LateReads,
        encode: F,
        sink: &mut B,
    ) -> Result<Result<HttpResponse, ModemError>, ModemError>
    where
        F: FnOnce(LateAnswers) -> Result<&'b [u8], ModemError>,
        B: BodySink + ?Sized,
    {
        self.open_session(endpoint, Some("application/json"))
            .await?;
        // Diagnostic: a failed read never fails the request.
        let rssi_dbm = if late.rssi {
            self.signal_quality().await.ok().flatten()
        } else {
            None
        };
        let cell = if late.cell {
            self.read_cell_info().await
        } else {
            None
        };
        match encode(LateAnswers { rssi_dbm, cell }) {
            Ok(body) if body.len() > MAX_HTTP_BODY_BYTES => Ok(Err(ModemError::BodyTooLarge {
                len: body.len(),
                max: MAX_HTTP_BODY_BYTES,
            })),
            Ok(body) => self.post_in_session(path, body, sink).await.map(Ok),
            Err(error) => Ok(Err(error)),
        }
    }

    /// Sends the body and the request over an open session, and streams the
    /// response into `sink`.
    async fn post_in_session<B: BodySink + ?Sized>(
        &mut self,
        path: &str,
        body: &[u8],
        sink: &mut B,
    ) -> Result<HttpResponse, ModemError> {
        if !body.is_empty() {
            let command = CmdBuf::format(format_args!(
                "AT+SHBOD={},{DATA_INPUT_TIMEOUT_MS}",
                body.len()
            ))?;
            self.exec_payload(
                command.as_bytes(),
                Prompt::Data,
                body,
                timing::COMMAND_TIMEOUT_MS + DATA_INPUT_TIMEOUT_MS,
            )
            .await?;
        }

        let result = self.request(path, HttpMethod::Post).await?;

        let content_length = usize::try_from(result.data_len).unwrap_or(usize::MAX);
        let wanted = sink
            .wanted(result.status, content_length)
            .min(content_length)
            .min(MAX_RESPONSE_SCAN_BYTES);
        let mut offset = 0;
        let mut handed = 0_usize;
        let mut reads: u16 = 0;
        let mut more = true;
        while more && offset < wanted {
            let len = (wanted - offset).min(SHREAD_CHUNK_BYTES);
            let command = CmdBuf::format(format_args!("AT+SHREAD={offset},{len}"))?;
            let mut delivered = 0_usize;
            let block = self
                .read_body(command.as_bytes(), &mut |chunk: &[u8]| {
                    // Never hand the sink more than was asked for, even if
                    // the modem sends a longer block.
                    let room = len.saturating_sub(delivered);
                    let chunk = chunk.get(..chunk.len().min(room)).unwrap_or(&[]);
                    delivered += chunk.len();
                    if more && !chunk.is_empty() {
                        handed += chunk.len();
                        more = sink.consume(chunk);
                    }
                })
                .await?;
            reads = reads.saturating_add(1);
            offset += delivered;
            if block == 0 || delivered == 0 {
                break;
            }
        }
        Ok(HttpResponse {
            status: result.status,
            content_length: result.data_len,
            body_len: handed,
            reads,
            outcome: UploadOutcome::from_http_status(result.status),
        })
    }

    async fn get_steps<D: DownloadSink + ?Sized>(
        &mut self,
        endpoint: &HttpEndpoint<'_>,
        path: &str,
        max_bytes: usize,
        sink: &mut D,
    ) -> Result<HttpResponse, ModemError> {
        self.open_session(endpoint, None).await?;
        let result = self.request(path, HttpMethod::Get).await?;
        let content_length = usize::try_from(result.data_len).unwrap_or(usize::MAX);
        if content_length > max_bytes {
            return Err(ModemError::BodyTooLarge {
                len: content_length,
                max: max_bytes,
            });
        }
        let wanted = sink
            .begin(result.status, content_length)
            .min(content_length);
        let mut block = [0_u8; SHREAD_CHUNK_BYTES];
        let mut offset = 0_usize;
        let mut reads: u16 = 0;
        while offset < wanted {
            let len = (wanted - offset).min(SHREAD_CHUNK_BYTES);
            let command = CmdBuf::format(format_args!("AT+SHREAD={offset},{len}"))?;
            let mut filled = 0_usize;
            self.read_body(command.as_bytes(), &mut |chunk: &[u8]| {
                // Never more than was asked for, even if the modem sends a
                // longer block.
                let free = block.get_mut(filled..len).unwrap_or(&mut []);
                let take = chunk.len().min(free.len());
                if let (Some(dst), Some(src)) = (free.get_mut(..take), chunk.get(..take)) {
                    dst.copy_from_slice(src);
                    filled += take;
                }
            })
            .await?;
            reads = reads.saturating_add(1);
            if filled == 0 {
                break;
            }
            offset += filled;
            if !sink.write_block(block.get(..filled).unwrap_or(&[])).await {
                break;
            }
        }
        Ok(HttpResponse {
            status: result.status,
            content_length: result.data_len,
            body_len: offset,
            reads,
            outcome: UploadOutcome::from_http_status(result.status),
        })
    }

    async fn read_body(
        &mut self,
        command: &[u8],
        on_data: &mut dyn FnMut(&[u8]),
    ) -> Result<usize, ModemError> {
        let Self {
            transport,
            control,
            at,
            ..
        } = self;
        let result = control
            .with_timeout(
                timing::COMMAND_TIMEOUT_MS,
                at.read_http_body_with(transport, command, on_data),
            )
            .await
            .unwrap_or(Err(ModemError::Timeout));
        self.classify_failure(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shreq_codes_match_the_at_manual() {
        assert_eq!(HttpMethod::Get.shreq_code(), 1);
        assert_eq!(HttpMethod::Post.shreq_code(), 3);
        assert_eq!(HttpMethod::Get.as_str(), "GET");
        assert_eq!(HttpMethod::Post.as_str(), "POST");
    }

    fn https(base_url: &str) -> HttpEndpoint<'_> {
        HttpEndpoint {
            base_url,
            tls: TlsConfig::Tls12 {
                ca_cert_name: "isrg-root-x1.pem",
            },
            bearer_token: Some("tok_abc.123-XYZ"),
        }
    }

    #[test]
    fn endpoint_validation() {
        assert_eq!(https("https://api.example.com").validate(), Ok(()));
        assert_eq!(https("https://api.example.com:8443").validate(), Ok(()));
        for bad in [
            "http://api.example.com",
            "https://",
            "https://api.example.com/v1",
            "https://user@api.example.com",
            "https://api.example.com\r\nX: y",
            "https://api\".example.com",
            "ftp://api.example.com",
            "api.example.com",
        ] {
            assert_eq!(
                https(bad).validate(),
                Err(ModemError::InvalidArgument("base_url")),
                "{bad:?}"
            );
        }
        let plain = HttpEndpoint {
            base_url: "http://192.168.1.10:8000",
            tls: TlsConfig::PlainHttp,
            bearer_token: None,
        };
        assert_eq!(plain.validate(), Ok(()));

        let mut endpoint = https("https://api.example.com");
        endpoint.bearer_token = Some("abc\r\nX-Evil: 1");
        assert_eq!(
            endpoint.validate(),
            Err(ModemError::InvalidArgument("bearer_token"))
        );
        endpoint.bearer_token = Some("abc\"def");
        assert!(endpoint.validate().is_err());
        endpoint.bearer_token = Some("");
        assert!(endpoint.validate().is_err());
        endpoint.bearer_token = None;
        endpoint.tls = TlsConfig::Tls12 {
            ca_cert_name: "../etc/passwd",
        };
        assert_eq!(
            endpoint.validate(),
            Err(ModemError::InvalidArgument("ca_cert_name"))
        );
    }

    #[test]
    fn host_extraction_for_sni() {
        assert_eq!(https("https://api.example.com").host(), "api.example.com");
        assert_eq!(
            https("https://api.example.com:8443").host(),
            "api.example.com"
        );
    }

    #[test]
    fn path_and_file_name_validation() {
        assert_eq!(check_path(TELEMETRY_PATH), Ok(()));
        for bad in ["api/v1", "/a b", "/a\"b", "/a\r\nb", ""] {
            assert!(check_path(bad).is_err(), "{bad:?}");
        }
        assert_eq!(check_file_name("ca.pem"), Ok(()));
        for bad in ["", "a\"b", "a/b", "a b", "a\r", &"x".repeat(33)] {
            assert!(check_file_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn debug_never_prints_the_token() {
        let rendered = format!("{:?}", https("https://api.example.com"));
        assert!(!rendered.contains("tok_abc"), "{rendered}");
        assert!(rendered.contains("<redacted>"));
    }
}
