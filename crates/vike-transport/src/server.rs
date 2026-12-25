//! **The server half** (feature `server`): an HTTP/1.1 request read from a plain or a TLS socket under ONE deadline and
//! bounded in size, and the response framing written back. The research cloud's door (`vike-accesshub`, decision
//! 0299's amendment of 2026-12-11) is its first caller; nothing here knows a route, a header's meaning or a protocol
//! above HTTP.
//!
//! - **One deadline per request.** [`RequestReader::next`] sets the socket's read timeout to what is LEFT of the
//!   caller's deadline before every socket read, and a TLS stream is read record by record here
//!   ([`ServerStream::read_within`]) rather than through `rustls::StreamOwned`'s `Read`, whose one call may read the
//!   socket many times: a client that dribbles a byte at a time is cut at the deadline, not once per byte.
//! - **Bounded size.** A request head over [`MAX_HEAD_BYTES`] is [`RequestError::HeadTooLarge`]; a body over
//!   [`MAX_BODY_BYTES`] is [`RequestError::BodyTooLarge`], a `chunked` one included, counted as it arrives and never
//!   buffered past the bound. A request naming both `Content-Length` and `Transfer-Encoding`, or a transfer coding
//!   other than `chunked`, is malformed (the request-smuggling shapes).
//! - **The head is `httparse`'s** (the parser ureq and tungstenite already resolve, so no package is added).
//! - **The TLS accept** ([`crate::tls::accept`]) runs the handshake under its own deadline the same way.
//! - **A WebSocket on a request already read** (feature `server-websocket`): [`websocket_accept_key`] says whether a
//!   request is an RFC 6455 upgrade, and [`accept_websocket`] answers it `101` and hands the stream back as a server
//!   WebSocket, its messages bounded. The caller has read the request (and judged its `Origin`) itself, so nothing
//!   here re-reads a head.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::Instant;

/// The most bytes a request's head (the request line and every header) may take.
pub const MAX_HEAD_BYTES: usize = 16 * 1024;

/// The most bytes a request's body may take, a `chunked` one counted as decoded.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The most headers a request may carry (httparse's fixed array).
const MAX_HEADERS: usize = 64;

/// A server-side byte stream whose reads a deadline bounds: a plain TCP socket or a TLS stream over one.
pub trait ServerStream: Write {
    /// Read into `buf` before `deadline`: `Ok(0)` is the peer's end of stream, `TimedOut` the deadline spent.
    fn read_within(&mut self, buf: &mut [u8], deadline: Instant) -> io::Result<usize>;

    /// The TCP socket under it, for the caller's own timeouts once the stream is something else (a WebSocket).
    fn socket(&self) -> &TcpStream;
}

/// `sock`'s read timeout set to what is left before `deadline`; `TimedOut` once nothing is.
fn time_left(sock: &TcpStream, deadline: Instant) -> io::Result<()> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    sock.set_read_timeout(Some(left))
}

/// A socket timeout reads as `WouldBlock` on Unix and `TimedOut` on Windows: both are the deadline.
fn deadline_error(e: io::Error) -> io::Error {
    match e.kind() {
        io::ErrorKind::WouldBlock => io::ErrorKind::TimedOut.into(),
        _ => e,
    }
}

impl ServerStream for TcpStream {
    fn read_within(&mut self, buf: &mut [u8], deadline: Instant) -> io::Result<usize> {
        time_left(self, deadline)?;
        self.read(buf).map_err(deadline_error)
    }

    fn socket(&self) -> &TcpStream {
        self
    }
}

impl ServerStream for crate::tls::TlsServerStream {
    fn read_within(&mut self, buf: &mut [u8], deadline: Instant) -> io::Result<usize> {
        loop {
            match self.conn.reader().read(buf) {
                Ok(n) => return Ok(n),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
            time_left(&self.sock, deadline)?;
            if self.conn.read_tls(&mut self.sock).map_err(deadline_error)? == 0 {
                return Ok(0);
            }
            if let Err(e) = self.conn.process_new_packets() {
                // The alert rustls queued tells the peer why; the connection is over either way.
                let _ = self.conn.write_tls(&mut self.sock);
                return Err(io::Error::new(io::ErrorKind::InvalidData, e));
            }
        }
    }

    fn socket(&self) -> &TcpStream {
        &self.sock
    }
}

/// One HTTP/1.1 request, its header names lower-cased.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// `GET`, `POST`, ….
    pub method: String,
    /// The request target as sent (`/mcp`, `/mcp?x=1`).
    pub path: String,
    /// Every header in order, the name lower-cased, the value as sent (lossily UTF-8).
    pub headers: Vec<(String, String)>,
    /// The body, decoded from `chunked` when it was.
    pub body: Vec<u8>,
}

impl Request {
    /// The first value of header `name` (any case).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// Whether the client asked to close the connection after this request.
    #[must_use]
    pub fn wants_close(&self) -> bool {
        self.header("connection").is_some_and(|v| v.eq_ignore_ascii_case("close"))
    }
}

/// Why a request could not be read.
#[derive(Debug)]
pub enum RequestError {
    /// The peer ended the connection before a byte of a new request: a keep-alive connection's ordinary end.
    Closed,
    /// The deadline passed first.
    TimedOut,
    /// The head passed [`MAX_HEAD_BYTES`].
    HeadTooLarge,
    /// The body passed [`MAX_BODY_BYTES`].
    BodyTooLarge,
    /// Not an HTTP/1.1 request this reader takes (each site says which way): answered 400 and nothing more, so it
    /// carries no words.
    Malformed,
    /// The socket failed.
    Io(io::Error),
}

impl RequestError {
    /// The status a reply owes the client before the connection closes, or `None` when there is no one to tell.
    #[must_use]
    pub fn status(&self) -> Option<u16> {
        match self {
            RequestError::HeadTooLarge => Some(431),
            RequestError::BodyTooLarge => Some(413),
            RequestError::Malformed => Some(400),
            RequestError::TimedOut => Some(408),
            RequestError::Closed | RequestError::Io(_) => None,
        }
    }
}

/// Reads requests off one connection in turn, keeping the bytes a client sent past one request for the next.
#[derive(Debug, Default)]
pub struct RequestReader {
    pending: Vec<u8>,
}

impl RequestReader {
    /// The next request on `stream`, read whole before `deadline`.
    ///
    /// # Errors
    /// [`RequestError`]: the connection ended, the deadline passed, a bound was passed, or the bytes are no request.
    pub fn next<S: ServerStream>(
        &mut self,
        stream: &mut S,
        deadline: Instant,
    ) -> Result<Request, RequestError> {
        let head_end = loop {
            if let Some(at) = find(&self.pending, b"\r\n\r\n") {
                break at + 4;
            }
            if self.pending.len() > MAX_HEAD_BYTES {
                return Err(RequestError::HeadTooLarge);
            }
            if self.fill(stream, deadline)? == 0 {
                return Err(if self.pending.is_empty() {
                    RequestError::Closed
                } else {
                    RequestError::Malformed // the connection ended inside a request head
                });
            }
        };
        if head_end > MAX_HEAD_BYTES {
            return Err(RequestError::HeadTooLarge);
        }
        let mut request = parse_head(&self.pending[..head_end])?;
        self.pending.drain(..head_end);
        let header = |name: &str| request.header(name).map(|v| v.trim().to_ascii_lowercase());
        let body = match (header("content-length"), header("transfer-encoding")) {
            // Both framings at once: the request-smuggling shape.
            (Some(_), Some(_)) => return Err(RequestError::Malformed),
            (None, Some(coding)) if coding == "chunked" => self.chunked(stream, deadline)?,
            (None, Some(_)) => return Err(RequestError::Malformed), // a coding other than chunked
            (Some(length), None) => {
                let length: usize = length.parse().map_err(|_| RequestError::Malformed)?;
                if length > MAX_BODY_BYTES {
                    return Err(RequestError::BodyTooLarge);
                }
                self.take(stream, length, deadline)?
            }
            (None, None) => Vec::new(),
        };
        request.body = body;
        Ok(request)
    }

    /// The bytes read past the last request: what a connection that stops speaking HTTP (a WebSocket's upgrade) already
    /// holds of what follows.
    #[must_use]
    pub fn into_leftover(self) -> Vec<u8> {
        self.pending
    }

    /// One read onto `pending`; the count read.
    fn fill<S: ServerStream>(
        &mut self,
        stream: &mut S,
        deadline: Instant,
    ) -> Result<usize, RequestError> {
        let mut chunk = [0u8; 8 * 1024];
        let n = stream.read_within(&mut chunk, deadline).map_err(|e| match e.kind() {
            io::ErrorKind::TimedOut => RequestError::TimedOut,
            _ => RequestError::Io(e),
        })?;
        self.pending.extend_from_slice(&chunk[..n]);
        Ok(n)
    }

    /// The next `length` bytes, off `pending` first.
    fn take<S: ServerStream>(
        &mut self,
        stream: &mut S,
        length: usize,
        deadline: Instant,
    ) -> Result<Vec<u8>, RequestError> {
        while self.pending.len() < length {
            if self.fill(stream, deadline)? == 0 {
                return Err(RequestError::Malformed); // the connection ended inside the body
            }
        }
        Ok(self.pending.drain(..length).collect())
    }

    /// A `chunked` body, decoded, its total held to [`MAX_BODY_BYTES`] as each chunk's size is read; trailers are read
    /// past.
    fn chunked<S: ServerStream>(
        &mut self,
        stream: &mut S,
        deadline: Instant,
    ) -> Result<Vec<u8>, RequestError> {
        let mut body = Vec::new();
        loop {
            let (skip, size) = loop {
                match httparse::parse_chunk_size(&self.pending) {
                    Ok(httparse::Status::Complete((skip, size))) => break (skip, size),
                    Ok(httparse::Status::Partial) if self.pending.len() <= MAX_HEAD_BYTES => {
                        if self.fill(stream, deadline)? == 0 {
                            return Err(RequestError::Malformed); // ended inside a chunk's size
                        }
                    }
                    _ => return Err(RequestError::Malformed), // a chunk size that is no number
                }
            };
            self.pending.drain(..skip);
            let size = usize::try_from(size).unwrap_or(usize::MAX);
            if size > MAX_BODY_BYTES - body.len() {
                return Err(RequestError::BodyTooLarge);
            }
            if size == 0 {
                // The trailer section ends at an empty line; its fields are read past.
                loop {
                    if let Some(at) = find(&self.pending, b"\r\n") {
                        let line_empty = at == 0;
                        self.pending.drain(..at + 2);
                        if line_empty {
                            return Ok(body);
                        }
                    } else if self.pending.len() > MAX_HEAD_BYTES {
                        return Err(RequestError::HeadTooLarge);
                    } else if self.fill(stream, deadline)? == 0 {
                        return Err(RequestError::Malformed); // ended inside a trailer
                    }
                }
            }
            body.extend(self.take(stream, size, deadline)?);
            if self.take(stream, 2, deadline)? != b"\r\n" {
                return Err(RequestError::Malformed); // a chunk not ended by CRLF
            }
        }
    }
}

/// The request line and the headers of a complete head, as a request with no body yet.
fn parse_head(head: &[u8]) -> Result<Request, RequestError> {
    let mut slots = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut parsed = httparse::Request::new(&mut slots);
    match parsed.parse(head) {
        Ok(httparse::Status::Complete(_)) => {}
        Err(httparse::Error::TooManyHeaders) => return Err(RequestError::HeadTooLarge),
        // A head cut short, or no HTTP/1.x request head at all.
        Ok(httparse::Status::Partial) | Err(_) => return Err(RequestError::Malformed),
    }
    if parsed.version != Some(1) {
        return Err(RequestError::Malformed); // HTTP/1.0
    }
    let method = parsed.method.unwrap_or_default().to_string();
    let path = parsed.path.unwrap_or_default().to_string();
    let headers = parsed
        .headers
        .iter()
        .map(|h| (h.name.to_ascii_lowercase(), String::from_utf8_lossy(h.value).into_owned()))
        .collect();
    Ok(Request { method, path, headers, body: Vec::new() })
}

/// Where `needle` first starts in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// A status line's reason phrase (the ones a small server answers; any other code goes out with none).
fn reason(status: u16) -> &'static str {
    match status {
        101 => "Switching Protocols",
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "",
    }
}

/// The status line and `headers`, then the blank line.
fn write_head(w: &mut impl Write, status: u16, headers: &[(&str, &str)]) -> io::Result<()> {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason(status));
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    w.write_all(head.as_bytes())
}

/// **A whole response**: the status, `headers`, a `Content-Length` and `body`, flushed.
///
/// # Errors
/// The socket's.
pub fn write_response(
    w: &mut impl Write,
    status: u16,
    headers: &[(&str, &str)],
    body: &[u8],
) -> io::Result<()> {
    let length = body.len().to_string();
    let mut all = headers.to_vec();
    all.push(("Content-Length", &length));
    write_head(w, status, &all)?;
    w.write_all(body)?;
    w.flush()
}

/// **A streamed response's head** (`Transfer-Encoding: chunked`); [`write_chunk`] sends each part and
/// [`write_last_chunk`] ends it.
///
/// # Errors
/// The socket's.
pub fn write_chunked_head(
    w: &mut impl Write,
    status: u16,
    headers: &[(&str, &str)],
) -> io::Result<()> {
    let mut all = headers.to_vec();
    all.push(("Transfer-Encoding", "chunked"));
    write_head(w, status, &all)?;
    w.flush()
}

/// One chunk of a streamed response, flushed so it leaves at once.
///
/// # Errors
/// The socket's.
pub fn write_chunk(w: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    if bytes.is_empty() {
        return Ok(()); // an empty chunk would end the body
    }
    write!(w, "{:x}\r\n", bytes.len())?;
    w.write_all(bytes)?;
    w.write_all(b"\r\n")?;
    w.flush()
}

/// The end of a streamed response.
///
/// # Errors
/// The socket's.
pub fn write_last_chunk(w: &mut impl Write) -> io::Result<()> {
    w.write_all(b"0\r\n\r\n")?;
    w.flush()
}

/// **Whether `request` is a WebSocket upgrade** (RFC 6455 section 4.2.1: `GET`, `Upgrade: websocket`, `Connection: upgrade`,
/// `Sec-WebSocket-Version: 13` and a `Sec-WebSocket-Key`): its `Sec-WebSocket-Accept` value, or `None` (a request to
/// answer 400 and nothing more).
#[cfg(feature = "server-websocket")]
#[must_use]
pub fn websocket_accept_key(request: &Request) -> Option<String> {
    let names = |header: &str, token: &str| {
        request
            .header(header)
            .is_some_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(token)))
    };
    let upgrade = request.method == "GET"
        && names("upgrade", "websocket")
        && names("connection", "upgrade")
        && request.header("sec-websocket-version").map(str::trim) == Some("13");
    let key = request.header("sec-websocket-key").map(str::trim).filter(|k| !k.is_empty())?;
    upgrade.then(|| tungstenite::handshake::derive_accept_key(key.as_bytes()))
}

/// **A WebSocket accepted on a request already read**: `101 Switching Protocols` carrying `accept_key`
/// ([`websocket_accept_key`]) is written and flushed, then `stream` is served as the SERVER end of a WebSocket that
/// starts with `leftover` ([`RequestReader::into_leftover`]), a message or a frame over `max_message` bytes refused.
///
/// # Errors
/// The socket's, writing the `101`.
#[cfg(feature = "server-websocket")]
pub fn accept_websocket<S: Read + Write>(
    mut stream: S,
    accept_key: &str,
    leftover: Vec<u8>,
    max_message: usize,
) -> io::Result<tungstenite::WebSocket<S>> {
    let headers =
        [("Upgrade", "websocket"), ("Connection", "Upgrade"), ("Sec-WebSocket-Accept", accept_key)];
    write_head(&mut stream, 101, &headers)?;
    stream.flush()?;
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(max_message))
        .max_frame_size(Some(max_message));
    let role = tungstenite::protocol::Role::Server;
    Ok(tungstenite::WebSocket::from_partially_read(stream, leftover, role, Some(config)))
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
