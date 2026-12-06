// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! HTTP/1.1 requests and responses for the page.
//!
//! A [`Head`] is the request line and the headers as the server read them (at most [`HEAD_MAX`]
//! bytes, a larger head is 431); a [`Request`] adds the decoded path and query and the body
//! (`Content-Length` only, at most [`BODY_MAX`], a larger one is 413; the data file's upload is the
//! one body read in pieces by its route, [`Upload`]). Anything malformed is 400
//! ([`Reject`]). [`range`] reads a `Range` header for one file; a [`Response`] is
//! written with `Content-Length` and `Connection: close`. Nothing here panics on any
//! input (proptest below).
//!
//! `Body::Sized { len, source }` is `Content-Length` plus a `Producer`, no chunk framing. Upload:
//! `http::{is_upload, Upload, UploadReader, UPLOAD_MAX, UPLOAD_PATH}` and `Request::read_upload`
//! (JSON media type only, `Content-Length` 1 to `K_IMP_MAX`, `Expect: 100-continue`).
//!
//! A `Body` is a file read through `ReadAt`, `Chunked(Box<dyn Producer>)` or `Sized`.
//! `Producer::fill(&mut [u8]) -> io::Result<usize>` returns 0 at the end; an error ends a chunked
//! stream without the final chunk. `Chunked` is `Transfer-Encoding: chunked` with no
//! `Content-Length`, one write per chunk through the `K_WEB_CHUNK` buffer (`Service::send` takes
//! it, 503 without one; `Body::needs_buffer()`).
//! `Connection::{bytes_read, longest_wait_ms, reads, on_slow_wait}` and `SlowWait` are the field
//! log's taps on an upload (the firmware's `serve` wrapper); `Connection` implements `Waits` with
//! `set_read_timeout`.

use std::fmt;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use nota_core::params::{K_IMP_MAX, K_IMP_RATE, K_WEB_BODY_MAX, K_WEB_HEAD_MAX};

/// `K_WEB_HEAD_MAX`: request line, headers and the empty line that ends them.
pub const HEAD_MAX: usize = K_WEB_HEAD_MAX.get() as usize;
/// `K_WEB_BODY_MAX`: a form body. The body is one `Vec` per request, sized by `Content-Length`, so
/// no worker keeps 8 KiB; above `SPIRAM_MALLOC_ALWAYSINTERNAL` it is PSRAM.
pub const BODY_MAX: usize = K_WEB_BODY_MAX.get() as usize;

/// `K_IMP_MAX`: the one body above [`BODY_MAX`], the data file of `POST /data/import`. It is not
/// read into a `Vec`: the route reads it from the connection in pieces.
pub const UPLOAD_MAX: u64 = K_IMP_MAX.get();
/// The path whose `POST` is read as an [`Upload`].
pub const UPLOAD_PATH: &str = "/data/import";

pub(crate) const END_OF_HEAD: &[u8] = b"\r\n\r\n";

const FORM_TYPE: &str = "application/x-www-form-urlencoded";
const JSON_TYPE: &str = "application/json";

/// The request line and the headers of one request, borrowed from the worker's buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head<'a> {
    method: &'a str,
    target: &'a str,
    fields: &'a str,
}

impl<'a> Head<'a> {
    /// Parses `METHOD SP target SP HTTP/1.x CRLF (name: value CRLF)*`; the final empty line is
    /// not part of `text`. `None` for anything else.
    pub(crate) fn parse(text: &'a str) -> Option<Head<'a>> {
        let (line, fields) = text.split_once("\r\n").unwrap_or((text, ""));
        let mut parts = line.split(' ');
        let method = parts.next().filter(|m| is_token(m))?;
        let target = parts.next().filter(|t| !t.is_empty())?;
        let version = parts.next()?;
        if parts.next().is_some() || !version.starts_with("HTTP/1.") {
            return None;
        }
        let head = Head {
            method,
            target,
            fields,
        };
        head.lines()
            .all(|line| line.split_once(':').is_some_and(|(name, _)| is_token(name)))
            .then_some(head)
    }

    pub fn method(&self) -> &'a str {
        self.method
    }

    /// The request target as sent (path and query, not decoded).
    pub fn target(&self) -> &'a str {
        self.target
    }

    /// The first header of that name (case-insensitive), its value trimmed.
    pub fn header(&self, name: &str) -> Option<&'a str> {
        self.headers()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    }

    /// Every header in the order sent.
    pub fn headers(&self) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.lines()
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name, value.trim()))
    }

    fn lines(&self) -> impl Iterator<Item = &'a str> {
        self.fields.split("\r\n").filter(|line| !line.is_empty())
    }
}

fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

pub(crate) fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Why a request is refused before any route sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// Malformed request line, header, target, percent-encoding or `Content-Length`.
    BadRequest,
    /// The head is longer than [`HEAD_MAX`].
    HeadTooLarge,
    /// The body is longer than [`BODY_MAX`].
    BodyTooLarge,
    /// A form body that is not `application/x-www-form-urlencoded`.
    UnsupportedMedia,
    /// The connection ended or timed out before the whole request arrived.
    Incomplete,
}

impl Reject {
    pub fn status(self) -> StatusCode {
        match self {
            Reject::BadRequest | Reject::Incomplete => StatusCode::BAD_REQUEST,
            Reject::HeadTooLarge => StatusCode::HEADERS_TOO_LARGE,
            Reject::BodyTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Reject::UnsupportedMedia => StatusCode::UNSUPPORTED_MEDIA,
        }
    }
}

impl fmt::Display for Reject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = self.status();
        write!(f, "{} {}", status.code(), status.reason())
    }
}

impl std::error::Error for Reject {}

/// The methods the page uses; any other is answered 405 by the routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Head,
    Post,
    Other,
}

impl Method {
    fn parse(token: &str) -> Method {
        match token {
            "GET" => Method::Get,
            "HEAD" => Method::Head,
            "POST" => Method::Post,
            _ => Method::Other,
        }
    }
}

/// A checked request: method, decoded path and query, and the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request<'a> {
    head: Head<'a>,
    method: Method,
    path: String,
    query: Form,
    body: Vec<u8>,
    /// What the token of an API request may do, set by the gate after the bearer check.
    scope: std::cell::Cell<Option<nota_core::auth::Scope>>,
}

impl<'a> Request<'a> {
    /// Checks the head and reads the body from `connection` (which continues after the head).
    /// `Expect: 100-continue` is answered before the body is read.
    pub fn read<C: Read + Write>(
        head: Head<'a>,
        connection: &mut C,
    ) -> Result<Request<'a>, Reject> {
        Request::build(head, |length| {
            if expects_continue(&head) {
                connection
                    .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                    .map_err(|_| Reject::Incomplete)?;
            }
            let mut body = vec![0; length];
            connection
                .read_exact(&mut body)
                .map_err(|_| Reject::Incomplete)?;
            Ok(body)
        })
    }

    /// Checks the head of an upload ([`is_upload`]) and leaves its body on the connection: a
    /// non-empty `Content-Length` of at most [`UPLOAD_MAX`], the JSON media type, `Expect:
    /// 100-continue` answered. The request has an empty body; the [`Upload`] reads or drops it.
    pub fn read_upload<C: Read + Write + Waits>(
        head: Head<'a>,
        connection: &mut C,
    ) -> Result<(Request<'a>, Upload), Reject> {
        let (path, query) = split_target(head.target)?;
        let length = body_length(&head, UPLOAD_MAX)?;
        if length == 0 {
            return Err(Reject::BadRequest);
        }
        let media = head
            .header("content-type")
            .map(|t| t.split(';').next().unwrap_or_default().trim());
        if !media.is_some_and(|m| m.eq_ignore_ascii_case(JSON_TYPE)) {
            return Err(Reject::UnsupportedMedia);
        }
        if expects_continue(&head) {
            connection
                .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                .map_err(|_| Reject::Incomplete)?;
        }
        let request = Request {
            head,
            method: Method::parse(head.method),
            path,
            query,
            body: Vec::new(),
            scope: std::cell::Cell::new(None),
        };
        let upload = Upload::new(length, connection.io_timeout(), Instant::now());
        Ok((request, upload))
    }

    fn build(
        head: Head<'a>,
        read_body: impl FnOnce(usize) -> Result<Vec<u8>, Reject>,
    ) -> Result<Request<'a>, Reject> {
        let (path, query) = split_target(head.target)?;
        let length = usize::try_from(body_length(&head, BODY_MAX as u64)?)
            .map_err(|_| Reject::BodyTooLarge)?;
        let body = if length == 0 {
            Vec::new()
        } else {
            read_body(length)?
        };
        Ok(Request {
            head,
            method: Method::parse(head.method),
            path,
            query,
            body,
            scope: std::cell::Cell::new(None),
        })
    }

    /// The scope of the bearer token the gate admitted; `None` before and without a token.
    pub fn scope(&self) -> Option<nota_core::auth::Scope> {
        self.scope.get()
    }

    pub fn set_scope(&self, scope: nota_core::auth::Scope) {
        self.scope.set(Some(scope));
    }

    pub fn head(&self) -> &Head<'a> {
        &self.head
    }

    pub fn method(&self) -> Method {
        self.method
    }

    /// The percent-decoded path (`+` stays `+`).
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn query(&self) -> &Form {
        &self.query
    }

    pub fn header(&self, name: &str) -> Option<&'a str> {
        self.head.header(name)
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    /// The body as a form. An empty body is an empty form whatever its type.
    pub fn form(&self) -> Result<Form, Reject> {
        if self.body.is_empty() {
            return Ok(Form::default());
        }
        let media = self
            .header("content-type")
            .map(|t| t.split(';').next().unwrap_or_default().trim());
        match media {
            Some(media) if !media.eq_ignore_ascii_case(FORM_TYPE) => Err(Reject::UnsupportedMedia),
            _ => Form::parse(&self.body),
        }
    }
}

/// Whether the request is the data file's upload: a `POST` to [`UPLOAD_PATH`].
pub fn is_upload(head: &Head<'_>) -> bool {
    head.method == "POST" && split_target(head.target).is_ok_and(|(path, _)| path == UPLOAD_PATH)
}

/// A connection whose wait for the next bytes can be set: an upload is awaited under
/// one deadline for the whole body, not for `K_WEB_IO_TIMEOUT` per read.
pub trait Waits {
    /// The wait the head and the first byte of a body get (`K_WEB_IO_TIMEOUT`).
    fn io_timeout(&self) -> Duration;

    /// Makes the next reads fail with a timeout after `wait` of silence.
    fn wait_at_most(&mut self, wait: Duration) -> io::Result<()>;
}

/// A body left on the connection by [`Request::read_upload`]: the route reads it in pieces
/// ([`Upload::reader`]), and whatever it did not read is dropped before the answer goes out
/// ([`Upload::drain`]), so that the browser has finished sending when it reads the answer.
///
/// The first byte has `K_WEB_IO_TIMEOUT`; from then on every read waits for what is left of one
/// deadline, `K_WEB_IO_TIMEOUT` plus the length at `K_IMP_RATE`: the board
/// receives 16 to 60 KB/s and met one wait of the full `K_WEB_IO_TIMEOUT` in 480 KB.
#[derive(Debug)]
pub struct Upload {
    remaining: u64,
    started: bool,
    deadline: Instant,
}

/// The upload's bytes still to come, as a [`Read`]: it ends where the body does. A read that is
/// past the deadline, or waits for it, fails with `TimedOut`.
pub struct UploadReader<'u, 'c, C> {
    upload: &'u mut Upload,
    connection: &'c mut C,
}

impl<C: Read + Waits> Read for UploadReader<'_, '_, C> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let room = usize::try_from(self.upload.remaining).map_or(buf.len(), |r| r.min(buf.len()));
        if room == 0 {
            return Ok(0);
        }
        let wait = self
            .upload
            .wait(self.connection.io_timeout(), Instant::now())?;
        self.connection.wait_at_most(wait)?;
        let n = self.connection.read(&mut buf[..room])?;
        self.upload.remaining -= n as u64;
        self.upload.started |= n > 0;
        Ok(n)
    }
}

impl Upload {
    /// A body of `length` bytes whose head was read at `now`.
    fn new(length: u64, io_timeout: Duration, now: Instant) -> Upload {
        let at_rate = Duration::from_secs(length.div_ceil(K_IMP_RATE.get()));
        Upload {
            remaining: length,
            started: false,
            deadline: now + io_timeout + at_rate,
        }
    }

    /// How long the next read may wait for the browser.
    fn wait(&self, io_timeout: Duration, now: Instant) -> io::Result<Duration> {
        if !self.started {
            return Ok(io_timeout);
        }
        match self.deadline.checked_duration_since(now) {
            Some(left) if !left.is_zero() => Ok(left),
            _ => Err(io::ErrorKind::TimedOut.into()),
        }
    }

    /// The body's bytes not yet read.
    pub fn remaining(&self) -> u64 {
        self.remaining
    }

    pub fn reader<'u, 'c, C: Read + Waits>(
        &'u mut self,
        connection: &'c mut C,
    ) -> UploadReader<'u, 'c, C> {
        UploadReader {
            upload: self,
            connection,
        }
    }

    /// Reads and drops the rest of the body; a connection that ends first is an error.
    pub fn drain<C: Read + Waits>(&mut self, connection: &mut C) -> io::Result<()> {
        let mut scratch = [0u8; 512];
        while self.remaining > 0 {
            if self.reader(connection).read(&mut scratch)? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        Ok(())
    }
}

fn expects_continue(head: &Head<'_>) -> bool {
    head.header("expect")
        .is_some_and(|e| e.eq_ignore_ascii_case("100-continue"))
}

/// Parses a whole request held in one buffer (the head and as much body as arrived).
pub fn parse(bytes: &[u8]) -> Result<Request<'_>, Reject> {
    let Some(at) = find(bytes, END_OF_HEAD) else {
        return Err(if bytes.len() >= HEAD_MAX {
            Reject::HeadTooLarge
        } else {
            Reject::Incomplete
        });
    };
    let rest_from = at + END_OF_HEAD.len();
    if rest_from > HEAD_MAX {
        return Err(Reject::HeadTooLarge);
    }
    let text = std::str::from_utf8(&bytes[..at]).map_err(|_| Reject::BadRequest)?;
    let head = Head::parse(text).ok_or(Reject::BadRequest)?;
    let rest = &bytes[rest_from..];
    Request::build(head, |length| {
        rest.get(..length)
            .map(<[u8]>::to_vec)
            .ok_or(Reject::Incomplete)
    })
}

/// Origin-form targets only (`/path?query`); the path is percent-decoded and must be UTF-8
/// without control characters.
fn split_target(target: &str) -> Result<(String, Form), Reject> {
    if !target.starts_with('/') {
        return Err(Reject::BadRequest);
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let path = percent_decode(path.as_bytes(), false)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|p| !p.chars().any(char::is_control))
        .ok_or(Reject::BadRequest)?;
    Ok((path, Form::parse(query.as_bytes())?))
}

/// The body length: no `Transfer-Encoding` (browsers send forms with a length), every
/// `Content-Length` the same digits, at most `max`.
fn body_length(head: &Head<'_>, max: u64) -> Result<u64, Reject> {
    if head.header("transfer-encoding").is_some() {
        return Err(Reject::BadRequest);
    }
    let mut length = None;
    for (_, value) in head
        .headers()
        .filter(|(n, _)| n.eq_ignore_ascii_case("content-length"))
    {
        let parsed = parse_digits(value).ok_or(Reject::BadRequest)?;
        if length.is_some_and(|l| l != parsed) {
            return Err(Reject::BadRequest);
        }
        length = Some(parsed);
    }
    match length {
        Some(n) if n > max => Err(Reject::BodyTooLarge),
        Some(n) => Ok(n),
        None => Ok(0),
    }
}

/// ASCII digits only (no sign, no space), `None` on overflow.
fn parse_digits(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.bytes().try_fold(0u64, |acc, d| {
        acc.checked_mul(10)?.checked_add(u64::from(d - b'0'))
    })
}

/// Encodes every byte but the unreserved characters of RFC 3986 as `%XX`, for a value in a query.
pub fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decodes `%XX` escapes (and `+` as a space in forms); `None` for a broken escape.
pub fn percent_decode(input: &[u8], plus_is_space: bool) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len());
    let mut bytes = input.iter().copied();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'%' => {
                let high = hex(bytes.next()?)?;
                let low = hex(bytes.next()?)?;
                high << 4 | low
            }
            b'+' if plus_is_space => b' ',
            other => other,
        });
    }
    Some(out)
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Decoded `application/x-www-form-urlencoded` pairs (a query string or a form body), in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Form(Vec<(String, String)>);

impl Form {
    /// `name=value&…`; `+` is a space; a pair without `=` has an empty value; empty pairs are
    /// skipped. Names and values must decode to UTF-8.
    pub fn parse(bytes: &[u8]) -> Result<Form, Reject> {
        let mut pairs = Vec::new();
        for pair in bytes.split(|&b| b == b'&').filter(|p| !p.is_empty()) {
            let (name, value) = match pair.iter().position(|&b| b == b'=') {
                Some(at) => (&pair[..at], &pair[at + 1..]),
                None => (pair, &[][..]),
            };
            pairs.push((decode_text(name)?, decode_text(value)?));
        }
        Ok(Form(pairs))
    }

    /// Pairs that were not typed into a URL (the arguments of an MCP tool).
    pub fn from_pairs(pairs: Vec<(String, String)>) -> Form {
        Form(pairs)
    }

    /// The first value of `name`.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn pairs(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(n, v)| (n.as_str(), v.as_str()))
    }
}

fn decode_text(bytes: &[u8]) -> Result<String, Reject> {
    percent_decode(bytes, true)
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or(Reject::BadRequest)
}

/// What a `Range` header asks of a file of a known size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ranged {
    /// No header, one the server ignores (another unit, malformed) or several ranges: 200.
    Whole,
    /// Bytes `start..=end`, both inside the file: 206.
    Part { start: u64, end: u64 },
    /// The range starts at or after the end of the file: 416.
    Unsatisfiable,
}

/// One `bytes=a-b`, `bytes=a-` or `bytes=-n` range of a file of `size` bytes; an end beyond the
/// file is cut to its last byte.
pub fn range(header: Option<&str>, size: u64) -> Ranged {
    let Some(spec) = header.and_then(bytes_unit) else {
        return Ranged::Whole;
    };
    if spec.contains(',') {
        return Ranged::Whole;
    }
    let Some((first, last)) = spec.split_once('-') else {
        return Ranged::Whole;
    };
    let (first, last) = (first.trim(), last.trim());
    if first.is_empty() {
        return match parse_digits(last) {
            None => Ranged::Whole,
            Some(0) => Ranged::Unsatisfiable,
            Some(_) if size == 0 => Ranged::Unsatisfiable,
            Some(n) => Ranged::Part {
                start: size.saturating_sub(n),
                end: size - 1,
            },
        };
    }
    let Some(start) = parse_digits(first) else {
        return Ranged::Whole;
    };
    let end = if last.is_empty() {
        u64::MAX
    } else {
        match parse_digits(last) {
            Some(end) if end >= start => end,
            _ => return Ranged::Whole,
        }
    };
    if start >= size {
        Ranged::Unsatisfiable
    } else {
        Ranged::Part {
            start,
            end: end.min(size - 1),
        }
    }
}

/// The part after `bytes=` (the unit is case-insensitive), trimmed.
fn bytes_unit(header: &str) -> Option<&str> {
    let (unit, spec) = header.trim().split_once('=')?;
    unit.trim()
        .eq_ignore_ascii_case("bytes")
        .then_some(spec.trim())
}

/// A response status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusCode {
    code: u16,
    reason: &'static str,
}

impl StatusCode {
    pub const OK: StatusCode = StatusCode::new(200, "OK");
    pub const ACCEPTED: StatusCode = StatusCode::new(202, "Accepted");
    pub const PARTIAL_CONTENT: StatusCode = StatusCode::new(206, "Partial Content");
    pub const FOUND: StatusCode = StatusCode::new(302, "Found");
    pub const SEE_OTHER: StatusCode = StatusCode::new(303, "See Other");
    pub const NOT_MODIFIED: StatusCode = StatusCode::new(304, "Not Modified");
    pub const BAD_REQUEST: StatusCode = StatusCode::new(400, "Bad Request");
    pub const UNAUTHORIZED: StatusCode = StatusCode::new(401, "Unauthorized");
    pub const FORBIDDEN: StatusCode = StatusCode::new(403, "Forbidden");
    pub const NOT_FOUND: StatusCode = StatusCode::new(404, "Not Found");
    pub const METHOD_NOT_ALLOWED: StatusCode = StatusCode::new(405, "Method Not Allowed");
    pub const CONFLICT: StatusCode = StatusCode::new(409, "Conflict");
    pub const PAYLOAD_TOO_LARGE: StatusCode = StatusCode::new(413, "Content Too Large");
    pub const UNSUPPORTED_MEDIA: StatusCode = StatusCode::new(415, "Unsupported Media Type");
    pub const UNPROCESSABLE: StatusCode = StatusCode::new(422, "Unprocessable Content");
    pub const RANGE_NOT_SATISFIABLE: StatusCode = StatusCode::new(416, "Range Not Satisfiable");
    pub const TOO_MANY_REQUESTS: StatusCode = StatusCode::new(429, "Too Many Requests");
    pub const HEADERS_TOO_LARGE: StatusCode =
        StatusCode::new(431, "Request Header Fields Too Large");
    pub const INTERNAL_ERROR: StatusCode = StatusCode::new(500, "Internal Server Error");
    pub const SERVICE_UNAVAILABLE: StatusCode = StatusCode::new(503, "Service Unavailable");

    const fn new(code: u16, reason: &'static str) -> StatusCode {
        StatusCode { code, reason }
    }

    pub fn code(self) -> u16 {
        self.code
    }

    pub fn reason(self) -> &'static str {
        self.reason
    }
}

/// A file the response reads piece by piece (a recording on the card).
pub trait ReadAt: Send {
    /// Reads up to `buf.len()` bytes at `offset`; 0 only at the end of the file.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;
}

/// A generated body of unknown length (an API answer, an export, an ICS file) written in pieces.
pub trait Producer: Send {
    /// Fills the start of `buf` (never empty) with the next piece and returns its length. `Ok(0)`
    /// ends the body; an error ends the stream without its final chunk, so the browser sees a cut
    /// download and not a short one that looks whole.
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize>;
}

/// What follows the head.
pub enum Body {
    Empty,
    Bytes(Vec<u8>),
    Static(&'static [u8]),
    /// `len` bytes of `source` from `start`, sent through the caller's buffer.
    Stream {
        source: Box<dyn ReadAt>,
        start: u64,
        len: u64,
    },
    /// Pieces of `Transfer-Encoding: chunked`, produced into the caller's buffer.
    Chunked(Box<dyn Producer>),
    /// Exactly `len` bytes produced into the caller's buffer, with a `Content-Length` (an archive
    /// whose size is worked out beforehand). A producer that ends short or
    /// fails is an error, so the connection closes short of the length and the browser sees a
    /// broken transfer; one that offers more is cut at `len`.
    Sized {
        len: u64,
        source: Box<dyn Producer>,
    },
}

impl Body {
    /// The `Content-Length`; 0 for a chunked body, whose length nobody knows beforehand.
    pub fn len(&self) -> u64 {
        match self {
            Body::Empty | Body::Chunked(_) => 0,
            Body::Bytes(bytes) => bytes.len() as u64,
            Body::Static(bytes) => bytes.len() as u64,
            Body::Stream { len, .. } | Body::Sized { len, .. } => *len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0 && !matches!(self, Body::Chunked(_))
    }

    /// Whether writing it needs the caller's transfer buffer.
    pub fn needs_buffer(&self) -> bool {
        matches!(
            self,
            Body::Stream { .. } | Body::Chunked(_) | Body::Sized { .. }
        )
    }
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Body::Empty => f.write_str("Empty"),
            Body::Bytes(bytes) => write!(f, "Bytes({} B)", bytes.len()),
            Body::Static(bytes) => write!(f, "Static({} B)", bytes.len()),
            Body::Stream { start, len, .. } => write!(f, "Stream({start}+{len} B)"),
            Body::Chunked(_) => f.write_str("Chunked"),
            Body::Sized { len, .. } => write!(f, "Sized({len} B)"),
        }
    }
}

/// A response; `Content-Length` (except on a 304; a chunked body has `Transfer-Encoding: chunked`
/// instead) and `Connection: close` are added when it is written.
#[derive(Debug)]
pub struct Response {
    status: StatusCode,
    headers: Vec<(&'static str, String)>,
    body: Body,
}

impl Response {
    pub fn new(status: StatusCode) -> Response {
        Response {
            status,
            headers: Vec::new(),
            body: Body::Empty,
        }
    }

    /// Adds a header; line breaks in the value are dropped, so a value can never start another
    /// header.
    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Response {
        let mut value = value.into();
        value.retain(|c| c != '\r' && c != '\n');
        self.headers.push((name, value));
        self
    }

    pub fn body(mut self, body: Body) -> Response {
        self.body = body;
        self
    }

    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The first header of that name (case-insensitive).
    pub fn header_value(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn body_ref(&self) -> &Body {
        &self.body
    }

    /// Writes the head and, unless `head_only` (a `HEAD` request), the body. A stream is read
    /// into `scratch` one piece at a time; a source that ends early is an error, so the
    /// connection closes short of `Content-Length` and the browser sees a broken transfer. A
    /// chunked body is produced into `scratch`, one chunk per piece, in a single write each; a
    /// producer or write error returns before the final `0` chunk.
    pub fn write_to<W: Write>(
        self,
        out: &mut W,
        scratch: &mut [u8],
        head_only: bool,
    ) -> io::Result<()> {
        let mut head = format!("HTTP/1.1 {} {}\r\n", self.status.code, self.status.reason);
        for (name, value) in &self.headers {
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        // A 304 has no body and must not announce one of another length than the file's.
        if let Body::Chunked(_) = self.body {
            head.push_str("Transfer-Encoding: chunked\r\n");
        } else if self.status != StatusCode::NOT_MODIFIED {
            head.push_str(&format!("Content-Length: {}\r\n", self.body.len()));
        }
        head.push_str("Connection: close\r\n\r\n");
        out.write_all(head.as_bytes())?;
        if head_only {
            return Ok(());
        }
        match self.body {
            Body::Empty => Ok(()),
            Body::Bytes(bytes) => out.write_all(&bytes),
            Body::Static(bytes) => out.write_all(bytes),
            Body::Stream {
                mut source,
                start,
                len,
            } => stream(&mut *source, start, len, out, scratch),
            Body::Chunked(mut source) => chunked(&mut *source, out, scratch),
            Body::Sized { len, mut source } => sized(&mut *source, len, out, scratch),
        }
    }
}

const CRLF: &[u8] = b"\r\n";
const LAST_CHUNK: &[u8] = b"0\r\n\r\n";

/// Writes `source` as chunks. Each piece is produced into the middle of `scratch`, with room
/// before it for the hex size line and after it for the closing CRLF, so a chunk is one write.
fn chunked<W: Write>(source: &mut dyn Producer, out: &mut W, scratch: &mut [u8]) -> io::Result<()> {
    let lead = hex_digits(scratch.len()) + CRLF.len();
    let room = scratch
        .len()
        .checked_sub(lead + CRLF.len())
        .filter(|room| *room > 0)
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    loop {
        let n = source.fill(&mut scratch[lead..lead + room])?.min(room);
        if n == 0 {
            return out.write_all(LAST_CHUNK);
        }
        let end = lead + n;
        scratch[end..end + CRLF.len()].copy_from_slice(CRLF);
        let mut at = lead - CRLF.len();
        scratch[at..lead].copy_from_slice(CRLF);
        let mut rest = n;
        loop {
            at -= 1;
            scratch[at] = b"0123456789abcdef"[rest & 15];
            rest >>= 4;
            if rest == 0 {
                break;
            }
        }
        out.write_all(&scratch[at..end + CRLF.len()])?;
    }
}

/// Writes `len` bytes of `source`, each piece produced into `scratch` and sent as it is. A
/// producer that ends before `len` is an `UnexpectedEof`; one that offers more is not asked again.
fn sized<W: Write>(
    source: &mut dyn Producer,
    len: u64,
    out: &mut W,
    scratch: &mut [u8],
) -> io::Result<()> {
    if scratch.is_empty() && len > 0 {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let mut sent = 0;
    while sent < len {
        let want = usize::try_from(len - sent)
            .unwrap_or(usize::MAX)
            .min(scratch.len());
        let n = source.fill(&mut scratch[..want])?.min(want);
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        out.write_all(&scratch[..n])?;
        sent += n as u64;
    }
    Ok(())
}

fn hex_digits(mut n: usize) -> usize {
    let mut digits = 1;
    while n > 15 {
        n >>= 4;
        digits += 1;
    }
    digits
}

fn stream<W: Write>(
    source: &mut dyn ReadAt,
    start: u64,
    len: u64,
    out: &mut W,
    scratch: &mut [u8],
) -> io::Result<()> {
    if scratch.is_empty() && len > 0 {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let mut sent = 0;
    while sent < len {
        let want = usize::try_from(len - sent)
            .unwrap_or(usize::MAX)
            .min(scratch.len());
        let n = source
            .read_at(start + sent, &mut scratch[..want])?
            .min(want);
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        out.write_all(&scratch[..n])?;
        sent += n as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
