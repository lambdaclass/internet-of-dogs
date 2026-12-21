//! A small std-only HTTP/1.1 client over [`TcpStream`], enough to talk to
//! the internet-of-dogs backend (plain `http://`, JSON bodies).
//!
//! One request per connection. The response body is framed by
//! `Content-Length` or `Transfer-Encoding: chunked`; it is never read "to
//! end of stream" when the length is known, because the backend (mist)
//! keeps HTTP/1.1 connections open for 10 s after answering even when the
//! client asks for `Connection: close`.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// Largest response head accepted.
const MAX_HEAD_BYTES: usize = 16 * 1024;
/// Largest response body accepted.
const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// Why a request failed (no status was obtained).
#[derive(Debug)]
pub enum HttpError {
    /// The base URL is not `http://host[:port]`.
    InvalidUrl(String),
    /// Connecting, writing or reading failed.
    Io(io::Error),
    /// The response is not valid HTTP/1.x.
    Malformed(&'static str),
    /// The response exceeds the size limits.
    TooLarge,
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(url) => {
                write!(f, "invalid base URL {url:?} (expected http://host[:port])")
            }
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::Malformed(what) => write!(f, "malformed HTTP response: {what}"),
            Self::TooLarge => f.write_str("HTTP response too large"),
        }
    }
}

impl std::error::Error for HttpError {}

impl From<io::Error> for HttpError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// A complete response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    /// Status code.
    pub status: u16,
    /// Header names (lower case) and values, in order.
    pub headers: Vec<(String, String)>,
    /// The body (de-chunked).
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The first header named `name` (case-insensitive).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The body as (lossy) UTF-8 text.
    #[must_use]
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// A client for one `http://host[:port]` origin.
#[derive(Clone, Debug)]
pub struct HttpClient {
    host: String,
    port: u16,
    timeout: Duration,
}

impl HttpClient {
    /// Parses `base_url` (`http://host[:port]`, an optional trailing `/`).
    ///
    /// # Errors
    ///
    /// [`HttpError::InvalidUrl`].
    pub fn new(base_url: &str) -> Result<Self, HttpError> {
        let invalid = || HttpError::InvalidUrl(base_url.to_owned());
        let authority = base_url
            .strip_prefix("http://")
            .ok_or_else(invalid)?
            .trim_end_matches('/');
        if authority.is_empty() || authority.contains(['/', '?', '#', '@', ' ']) {
            return Err(invalid());
        }
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !host.ends_with(']') || host.starts_with('[') => {
                (host, port.parse::<u16>().map_err(|_| invalid())?)
            }
            _ => (authority, 80),
        };
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() {
            return Err(invalid());
        }
        Ok(Self {
            host: host.to_owned(),
            port,
            timeout: Duration::from_secs(15),
        })
    }

    /// The base URL this client talks to.
    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }

    /// Sends one request on a fresh connection and reads the whole
    /// response. `body`, when given, is sent as `application/json`.
    ///
    /// # Errors
    ///
    /// No status was obtained (see [`HttpError`]).
    pub fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> Result<HttpResponse, HttpError> {
        let mut stream = self.connect()?;
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}:{}\r\nUser-Agent: internet-of-dogs-host-sim\r\n\
             Accept: application/json\r\nConnection: close\r\n",
            self.host, self.port
        );
        for (name, value) in headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        match body {
            Some(body) => head.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            )),
            None if method != "GET" => head.push_str("Content-Length: 0\r\n"),
            None => {}
        }
        head.push_str("\r\n");
        let mut request = head.into_bytes();
        if let Some(body) = body {
            request.extend_from_slice(body);
        }
        stream.write_all(&request)?;
        stream.flush()?;
        read_response(&mut stream, method == "HEAD")
    }

    fn connect(&self) -> Result<TcpStream, HttpError> {
        let mut last = None;
        for addr in (self.host.as_str(), self.port).to_socket_addrs()? {
            match TcpStream::connect_timeout(&addr, Duration::from_secs(5)) {
                Ok(stream) => {
                    stream.set_read_timeout(Some(self.timeout))?;
                    stream.set_write_timeout(Some(self.timeout))?;
                    stream.set_nodelay(true)?;
                    return Ok(stream);
                }
                Err(error) => last = Some(error),
            }
        }
        Err(HttpError::Io(last.unwrap_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "host did not resolve")
        })))
    }
}

/// Buffered reader over the response bytes.
struct Input<'a, R> {
    stream: &'a mut R,
    buf: Vec<u8>,
    pos: usize,
}

impl<R: Read> Input<'_, R> {
    /// Buffered bytes not consumed yet.
    fn pending(&self) -> &[u8] {
        self.buf.get(self.pos..).unwrap_or_default()
    }

    fn fill(&mut self) -> Result<bool, HttpError> {
        if self.pos > 0 {
            self.buf.drain(..self.pos.min(self.buf.len()));
            self.pos = 0;
        }
        let mut chunk = [0_u8; 4096];
        let read = self.stream.read(&mut chunk)?;
        self.buf
            .extend_from_slice(chunk.get(..read).unwrap_or_default());
        Ok(read > 0)
    }

    /// One CRLF- (or LF-) terminated line, without the terminator.
    fn line(&mut self, limit: usize) -> Result<String, HttpError> {
        loop {
            let pending = self.pending();
            if let Some(end) = pending.iter().position(|&b| b == b'\n') {
                let line = pending.get(..end).unwrap_or_default();
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                let text = String::from_utf8(line.to_vec())
                    .map_err(|_| HttpError::Malformed("non-UTF-8 header"))?;
                self.pos += end + 1;
                return Ok(text);
            }
            if pending.len() > limit {
                return Err(HttpError::TooLarge);
            }
            if !self.fill()? {
                return Err(HttpError::Malformed("connection closed in the head"));
            }
        }
    }

    fn exact(&mut self, len: usize, out: &mut Vec<u8>) -> Result<(), HttpError> {
        if out.len().saturating_add(len) > MAX_BODY_BYTES {
            return Err(HttpError::TooLarge);
        }
        while self.pending().len() < len {
            if !self.fill()? {
                return Err(HttpError::Malformed("connection closed in the body"));
            }
        }
        out.extend_from_slice(self.pending().get(..len).unwrap_or_default());
        self.pos += len;
        Ok(())
    }

    fn rest(&mut self, out: &mut Vec<u8>) -> Result<(), HttpError> {
        loop {
            out.extend_from_slice(self.pending());
            self.pos = self.buf.len();
            if out.len() > MAX_BODY_BYTES {
                return Err(HttpError::TooLarge);
            }
            if !self.fill()? {
                return Ok(());
            }
        }
    }
}

/// Reads one response (status line, headers, body).
///
/// # Errors
///
/// See [`HttpError`].
pub fn read_response<R: Read>(stream: &mut R, head_only: bool) -> Result<HttpResponse, HttpError> {
    let mut input = Input {
        stream,
        buf: Vec::new(),
        pos: 0,
    };
    let status_line = input.line(MAX_HEAD_BYTES)?;
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/1.") {
        return Err(HttpError::Malformed("not an HTTP/1.x status line"));
    }
    let status = parts
        .next()
        .and_then(|code| code.parse::<u16>().ok())
        .filter(|code| (100..=999).contains(code))
        .ok_or(HttpError::Malformed("bad status code"))?;

    let mut headers = Vec::new();
    let mut head_len = status_line.len();
    loop {
        let line = input.line(MAX_HEAD_BYTES)?;
        head_len += line.len();
        if head_len > MAX_HEAD_BYTES {
            return Err(HttpError::TooLarge);
        }
        if line.is_empty() {
            break;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or(HttpError::Malformed("header without a colon"))?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
    }
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };

    let mut body = Vec::new();
    let no_body = head_only || status == 204 || status == 304 || (100..200).contains(&status);
    if !no_body {
        if header("transfer-encoding").is_some_and(|value| value.eq_ignore_ascii_case("chunked")) {
            loop {
                let size_line = input.line(1024)?;
                let size = size_line.split(';').next().unwrap_or_default().trim();
                let size = usize::from_str_radix(size, 16)
                    .map_err(|_| HttpError::Malformed("bad chunk size"))?;
                if size == 0 {
                    // Trailers, up to the blank line.
                    while !input.line(MAX_HEAD_BYTES)?.is_empty() {}
                    break;
                }
                input.exact(size, &mut body)?;
                if !input.line(16)?.is_empty() {
                    return Err(HttpError::Malformed("chunk not followed by CRLF"));
                }
            }
        } else if let Some(length) = header("content-length") {
            let length = length
                .parse::<usize>()
                .map_err(|_| HttpError::Malformed("bad content-length"))?;
            input.exact(length, &mut body)?;
        } else {
            input.rest(&mut body)?;
        }
    }
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    /// Feeds the response a few bytes at a time.
    struct Trickle<'a>(&'a [u8], usize);

    impl Read for Trickle<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let take = self.0.len().min(out.len()).min(self.1);
            out[..take].copy_from_slice(&self.0[..take]);
            self.0 = &self.0[take..];
            Ok(take)
        }
    }

    #[test]
    fn parses_urls() {
        let client = HttpClient::new("http://localhost:8080").unwrap();
        assert_eq!((client.host.as_str(), client.port), ("localhost", 8080));
        assert_eq!(client.base_url(), "http://localhost:8080");
        assert_eq!(HttpClient::new("http://example.test/").unwrap().port, 80);
        assert_eq!(HttpClient::new("http://[::1]:9000").unwrap().host, "::1");
        for bad in [
            "https://localhost",
            "localhost:8080",
            "http://",
            "http://host:port",
            "http://host:8080/api",
            "http://user@host",
            "http://host:99999",
        ] {
            assert!(HttpClient::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_content_length_bodies_without_waiting_for_eof() {
        let raw =
            b"HTTP/1.1 201 Created\r\nContent-Type: application/json\r\ncontent-length: 11\r\n\
                    connection: keep-alive\r\n\r\n{\"ok\":true}TRAILING-GARBAGE";
        for step in [1, 2, 7, raw.len()] {
            let response = read_response(&mut Trickle(raw, step), false).unwrap();
            assert_eq!(response.status, 201);
            assert_eq!(response.body, b"{\"ok\":true}");
            assert_eq!(response.header("Content-Type"), Some("application/json"));
        }
    }

    #[test]
    fn reads_chunked_and_unframed_bodies() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n\
                    3;ext=1\r\n:1}\r\n0\r\nX-Trailer: y\r\n\r\n";
        let response = read_response(&mut Trickle(raw, 3), false).unwrap();
        assert_eq!(response.body, b"{\"a\":1}");
        let raw = b"HTTP/1.0 200 OK\r\n\r\nuntil close";
        let response = read_response(&mut Cursor::new(&raw[..]), false).unwrap();
        assert_eq!(response.body, b"until close");
        let raw = b"HTTP/1.1 204 No Content\r\n\r\n";
        assert!(
            read_response(&mut Cursor::new(&raw[..]), false)
                .unwrap()
                .body
                .is_empty()
        );
    }

    #[test]
    fn rejects_malformed_responses() {
        for raw in [
            &b""[..],
            b"SMTP 220 hi\r\n\r\n",
            b"HTTP/1.1 abc OK\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nno-colon\r\n\r\n",
            b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nshort",
            b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\nzz\r\n",
        ] {
            assert!(
                read_response(&mut Cursor::new(raw), false).is_err(),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn round_trip_over_a_real_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buf = [0_u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") || !request.ends_with(b"{}") {
                let read = stream.read(&mut buf).unwrap();
                request.extend_from_slice(&buf[..read]);
            }
            // Answer in two writes and keep the socket open (keep-alive).
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\n\r\nbo")
                .unwrap();
            stream.flush().unwrap();
            thread::sleep(Duration::from_millis(20));
            stream.write_all(b"dy").unwrap();
            thread::sleep(Duration::from_millis(200));
            String::from_utf8(request).unwrap()
        });
        let client = HttpClient::new(&format!("http://127.0.0.1:{port}")).unwrap();
        let response = client
            .request("POST", "/x", &[("Authorization", "Bearer t")], Some(b"{}"))
            .unwrap();
        assert_eq!(
            (response.status, response.body.as_slice()),
            (200, &b"body"[..])
        );
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /x HTTP/1.1\r\n"), "{request}");
        assert!(request.contains(&format!("Host: 127.0.0.1:{port}\r\n")));
        assert!(request.contains("Content-Length: 2\r\n"));
        assert!(request.contains("Content-Type: application/json\r\n"));
        assert!(request.contains("Authorization: Bearer t\r\n"));
    }
}
