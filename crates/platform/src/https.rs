// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! HTTPS client over ESP-IDF's `esp_http_client`.
//!
//! One [`Client`] owns at most one connection and runs one request at a time. The server is
//! always verified against the certificate bundle compiled into the image; the `fake-service`
//! build swaps in a bundle that also holds the LAN fake's test CA ([`Trust::BundlePlusTestCa`]),
//! checking is never switched off. Plain `http://` URLs are refused, redirects are not followed
//! (the bearer header must not travel on), and no URL, header or body is logged.
//!
//! A request ends in a [`Response`] or an [`Error`]; every error but [`Error::Source`] and
//! [`Error::Cancelled`] is a transient network failure ([`Kind`]) and drops the connection. A
//! successful request keeps it, so a second request to the same host may skip the handshake
//! (measured: 2 s for a handshake against 5 to 13 ms without); [`Client::close`] drops it.
//!
//! [`Client::request`] (module `raw`) is the connectors' path with the verbs `get` and
//! `post_stream` lack: it drives the same held connection's handle directly.
//! [`Client::open_get`] and [`Client::read_body`] (module `stream`) are the update's pulled answer: the head,
//! then the body a piece at a time, with a `halt` asked while a read waits; [`Client::for_downloads`] has the transmit buffer for GitHub's 1 KB file URLs.

use std::fmt;

use esp_idf_svc::handle::RawHandle;
use esp_idf_svc::http::client::{Configuration, EspHttpConnection, FollowRedirectsPolicy};
use esp_idf_svc::http::Method;
use esp_idf_svc::sys::{self, EspError};
use nota_core::outlet::http::{cert_flags, CertFlags};
use nota_core::params::{K_TX_ANSWER_MAX, K_TX_CHUNK, K_TX_STALL};
use nota_core::transcribe::answer::NetKind;
use nota_core::{Clock, Millis};

use crate::clock::UptimeClock;

mod raw;
mod stream;

pub use raw::{authorization, Reply, Sink, Verb};
pub use stream::Opened;

/// Receive buffer of the HTTP client (response headers are parsed through it).
const RX_BUFFER: usize = 2048;
/// Transmit buffer: the request line and every header (the bearer key alone is about 170 bytes).
const TX_BUFFER: usize = 1024;
/// Transmit buffer of [`Client::for_downloads`]: the request line has to fit whole, and GitHub's signed file URL is about 1 KB.
const TX_BUFFER_LONG_URL: usize = 2048;

/// Why a request failed on the network (with `CertTime` for a wrong clock).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dns,
    Connect,
    Tls,
    /// The server's certificate is not valid yet or has expired: most likely the clock is wrong
    /// (R7).
    CertTime,
    /// The handshake failed because the certificate does not verify (not trusted, the name does
    /// not match, ...) and not because of its dates: a problem of the setup, not of the moment.
    CertVerify,
    Timeout,
    Lost,
    NoMemory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Transient(Kind),
    /// The [`BodySource`] failed, or delivered a number of bytes other than the announced one.
    Source,
    /// The progress callback asked to stop.
    Cancelled,
    /// Not an `https://` URL.
    Url,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Transient(kind) => write!(f, "network failure: {kind:?}"),
            Error::Source => f.write_str("the request body failed"),
            Error::Cancelled => f.write_str("cancelled"),
            Error::Url => f.write_str("only https URLs are used"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// The enumerated kind the core classifies and the field log names: the
    /// device's own failures (`Source`, `Url`, `Cancelled`) count as `NetKind::Source`.
    pub const fn net_kind(&self) -> NetKind {
        match self {
            Error::Transient(Kind::Dns) => NetKind::Dns,
            Error::Transient(Kind::Connect) => NetKind::Connect,
            Error::Transient(Kind::Tls) => NetKind::Tls,
            Error::Transient(Kind::CertTime) => NetKind::CertTime,
            Error::Transient(Kind::CertVerify) => NetKind::CertVerify,
            Error::Transient(Kind::Timeout) => NetKind::Timeout,
            Error::Transient(Kind::Lost) => NetKind::Lost,
            Error::Transient(Kind::NoMemory) => NetKind::NoMemory,
            Error::Source | Error::Url | Error::Cancelled => NetKind::Source,
        }
    }
}

/// Which roots the server's chain is checked against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// The bundle of the image (`CONFIG_MBEDTLS_CERTIFICATE_BUNDLE`).
    Bundle,
    /// The image's roots plus the LAN fake's test CA. Only in `fake-service` builds.
    #[cfg(feature = "fake-service")]
    BundlePlusTestCa,
}

/// What the caller sees of an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// At most the cap of the request.
    pub body: Vec<u8>,
    /// The body was longer than the cap and was cut.
    pub truncated: bool,
    /// The `Retry-After` header when it is a number of seconds.
    pub retry_after: Option<u32>,
}

/// The body of a request, handed over in pieces of at most `K_TX_CHUNK` bytes.
pub trait BodySource {
    /// The next piece, `None` at the end. The slice stays valid until the next call.
    fn next_piece(&mut self) -> Result<Option<&[u8]>, SourceFailed>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceFailed;

/// Answer of the progress callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Continue,
    Cancel,
}

pub struct Client {
    connection: Option<EspHttpConnection>,
    /// The most of an answer's body that is kept.
    answer_cap: u64,
    /// Names of the headers the last `get`/`post_stream` set; the client keeps them for its next
    /// request, so [`Client::request`] deletes them first.
    wrapper_headers: Vec<String>,
    /// The transmit buffer of the connections made from now on.
    tx_buffer: usize,
    /// An answer whose body is still being read (`stream`); the next request settles it.
    body_open: bool,
}

impl Client {
    /// Installs the trust anchors for every connection of the process (`esp_crt_bundle_set`
    /// replaces the bundle once, before any connection).
    pub fn new(trust: Trust) -> Result<Client, EspError> {
        match trust {
            Trust::Bundle => {}
            #[cfg(feature = "fake-service")]
            Trust::BundlePlusTestCa => install_test_bundle()?,
        }
        Ok(Client {
            connection: None,
            answer_cap: K_TX_ANSWER_MAX.get(),
            wrapper_headers: Vec::new(),
            tx_buffer: TX_BUFFER,
            body_open: false,
        })
    }

    /// A client for the update's requests: the transmit buffer holds a request line of about 2 KB (GitHub's redirect target is about 1 KB).
    pub fn for_downloads(trust: Trust) -> Result<Client, EspError> {
        let mut client = Client::new(trust)?;
        client.tx_buffer = TX_BUFFER_LONG_URL;
        Ok(client)
    }

    /// Keeps at most `cap` bytes of every answer from now on (the outlet's `K_OUT_ANSWER_MAX`);
    /// a longer one comes back `truncated`.
    pub fn set_answer_cap(&mut self, cap: u64) {
        self.answer_cap = cap;
    }

    /// Whether a connection of an earlier request is still held and the next request will try it.
    pub fn is_kept(&self) -> bool {
        self.connection.is_some()
    }

    /// Drops the connection (and with it the TLS session).
    pub fn close(&mut self) {
        self.set_connection(None);
    }

    /// The one place the held connection changes, so that the field log can count the open ones.
    fn set_connection(&mut self, connection: Option<EspHttpConnection>) {
        #[cfg(feature = "fieldlog")]
        match (self.connection.is_some(), connection.is_some()) {
            (false, true) => crate::fieldlog::tls_connection(true),
            (true, false) => crate::fieldlog::tls_connection(false),
            _ => {}
        }
        self.connection = connection;
    }

    /// `GET`, the answer capped at `K_TX_ANSWER_MAX`.
    pub fn get(
        &mut self,
        url: &str,
        headers: &[(&str, &str)],
        deadline: Millis,
    ) -> Result<Response, Error> {
        let result = self.run(Method::Get, url, headers, None, deadline);
        self.drop_on_error(result)
    }

    /// `POST` with `content_length` bytes taken from `body`, `K_TX_CHUNK` at most per write.
    /// Every wait is bounded by `K_TX_STALL` and by `deadline`; `progress(sent, total)` is called
    /// after each piece. The answer is capped at the client's cap (`K_TX_ANSWER_MAX` unless
    /// [`Client::set_answer_cap`] changed it).
    pub fn post_stream(
        &mut self,
        url: &str,
        headers: &[(&str, &str)],
        content_length: u64,
        body: &mut dyn BodySource,
        deadline: Millis,
        progress: &mut dyn FnMut(u64, u64) -> Control,
    ) -> Result<Response, Error> {
        let upload = Upload {
            length: content_length,
            body,
            progress,
        };
        let result = self.run(Method::Post, url, headers, Some(upload), deadline);
        self.drop_on_error(result)
    }

    fn drop_on_error(&mut self, result: Result<Response, Error>) -> Result<Response, Error> {
        match &result {
            Ok(response) if response.truncated => self.set_connection(None),
            Ok(_) => {}
            Err(_) => self.set_connection(None),
        }
        result
    }

    /// Makes the held connection when there is none (the TLS handshake comes with the request).
    fn ensure_connection(&mut self) -> Result<(), Error> {
        self.end_body();
        if self.connection.is_none() {
            let connection =
                new_connection(self.tx_buffer).map_err(|e| fail(None, Phase::Open, &e))?;
            self.set_connection(Some(connection));
        }
        Ok(())
    }

    fn run(
        &mut self,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        upload: Option<Upload<'_>>,
        deadline: Millis,
    ) -> Result<Response, Error> {
        if !url.starts_with("https://") {
            return Err(Error::Url);
        }
        #[cfg(feature = "fieldlog")]
        let free_before = self
            .connection
            .is_none()
            .then(crate::fieldlog::internal_free);
        self.ensure_connection()?;
        self.wrapper_headers = headers.iter().map(|(name, _)| (*name).to_owned()).collect();
        let Some(connection) = self.connection.as_mut() else {
            return Err(Error::Transient(Kind::Connect));
        };
        set_timeout(connection, deadline, true)?;
        let length = upload.as_ref().map(|u| u.length.to_string());
        let mut all: Vec<(&str, &str)> = headers.to_vec();
        if let Some(length) = &length {
            all.push(("Content-Length", length));
        }
        connection
            .initiate_request(method, url, &all)
            .map_err(|e| fail(Some(&*connection), Phase::Open, &e))?;
        #[cfg(feature = "fieldlog")]
        if let Some(before) = free_before {
            crate::fieldlog::tls_client(before);
        }
        if let Some(upload) = upload {
            send_body(connection, upload, deadline)?;
        }
        set_timeout(connection, deadline, false)?;
        connection
            .initiate_response()
            .map_err(|e| fail(Some(&*connection), Phase::Answer, &e))?;
        read_answer(connection, deadline, self.answer_cap)
    }
}

#[cfg(feature = "fieldlog")]
impl Drop for Client {
    fn drop(&mut self) {
        self.set_connection(None);
    }
}

struct Upload<'a> {
    length: u64,
    body: &'a mut dyn BodySource,
    progress: &'a mut dyn FnMut(u64, u64) -> Control,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Open,
    Send,
    Answer,
}

fn new_connection(tx_buffer: usize) -> Result<EspHttpConnection, EspError> {
    EspHttpConnection::new(&Configuration {
        buffer_size: Some(RX_BUFFER),
        buffer_size_tx: Some(tx_buffer),
        timeout: Some(std::time::Duration::from_millis(K_TX_STALL.get())),
        follow_redirects_policy: FollowRedirectsPolicy::FollowNone,
        crt_bundle_attach: Some(sys::esp_crt_bundle_attach),
        ..Default::default()
    })
}

/// The socket timeout of the next wait: `K_TX_STALL`, or what is left until `deadline` when that
/// is less. `wait_for_answer` allows the whole remainder (the service may think for a while).
fn set_timeout(
    connection: &mut EspHttpConnection,
    deadline: Millis,
    stall_bound: bool,
) -> Result<(), Error> {
    let left = deadline.saturating_since(UptimeClock.now()).get();
    if left == 0 {
        return Err(Error::Transient(Kind::Timeout));
    }
    let ms = if stall_bound {
        left.min(K_TX_STALL.get())
    } else {
        left
    };
    let ms = i32::try_from(ms).unwrap_or(i32::MAX);
    // SAFETY: the handle is the live client owned by `connection`; the call only stores a number.
    let code = unsafe { sys::esp_http_client_set_timeout_ms(connection.handle(), ms) };
    EspError::convert(code).map_err(|e| fail(Some(&*connection), Phase::Send, &e))
}

fn send_body(
    connection: &mut EspHttpConnection,
    upload: Upload<'_>,
    deadline: Millis,
) -> Result<(), Error> {
    let Upload {
        length,
        body,
        progress,
    } = upload;
    let mut sent: u64 = 0;
    while let Some(piece) = body.next_piece().map_err(|_| Error::Source)? {
        let piece_len = piece.len() as u64;
        if piece.len() > chunk_max() || sent + piece_len > length {
            return Err(Error::Source);
        }
        let mut written = 0;
        while written < piece.len() {
            set_timeout(connection, deadline, true)?;
            // A write that times out returns 0 bytes without an error.
            match connection.write(&piece[written..]) {
                Ok(0) => return Err(Error::Transient(Kind::Timeout)),
                Ok(n) => written += n,
                Err(e) => return Err(fail(Some(&*connection), Phase::Send, &e)),
            }
        }
        sent += piece_len;
        if progress(sent, length) == Control::Cancel {
            return Err(Error::Cancelled);
        }
    }
    if sent == length {
        Ok(())
    } else {
        Err(Error::Source)
    }
}

fn chunk_max() -> usize {
    usize::try_from(K_TX_CHUNK.get()).unwrap_or(usize::MAX)
}

fn read_answer(
    connection: &mut EspHttpConnection,
    deadline: Millis,
    cap: u64,
) -> Result<Response, Error> {
    let status = connection.status();
    let retry_after = connection
        .header("Retry-After")
        .and_then(|v| v.trim().parse::<u32>().ok());
    let cap = usize::try_from(cap).unwrap_or(usize::MAX);
    let mut body = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 512];
    loop {
        set_timeout(connection, deadline, true)?;
        let n = connection
            .read(&mut buf)
            .map_err(|e| fail(Some(&*connection), Phase::Answer, &e))?;
        if n == 0 {
            break;
        }
        let room = cap - body.len();
        body.extend_from_slice(&buf[..n.min(room)]);
        if n > room {
            truncated = true;
            break;
        }
    }
    Ok(Response {
        status,
        body,
        truncated,
        retry_after,
    })
}

/// Maps an `esp_http_client` failure to a [`Kind`], looking at the transport's own error state
/// (the TLS error and flags, `errno`) because the client's return codes are coarse.
fn fail(connection: Option<&EspHttpConnection>, phase: Phase, error: &EspError) -> Error {
    let (tls_error, tls_flags, errno) = connection.map_or((0, 0, 0), transport_state);
    let kind = classify(error.code(), tls_error, tls_flags, errno, phase);
    log::warn!(
        "https: {phase_name} failed: {kind:?} (code {code}, tls {tls_error:#x}, flags {tls_flags:#x}, errno {errno})",
        phase_name = match phase {
            Phase::Open => "open",
            Phase::Send => "send",
            Phase::Answer => "answer",
        },
        code = error.code(),
    );
    Error::Transient(kind)
}

/// `(last ESP-TLS error, certificate verification flags, errno)`; the TLS error is cleared by
/// reading it.
fn transport_state(connection: &EspHttpConnection) -> (i32, i32, i32) {
    let handle = connection.handle();
    let (mut mbedtls_code, mut flags) = (0, 0);
    // SAFETY: the handle is the live client owned by `connection`; both out-pointers refer to
    // locals that outlive the call.
    let tls_error = unsafe {
        sys::esp_http_client_get_and_clear_last_tls_error(handle, &mut mbedtls_code, &mut flags)
    };
    // SAFETY: the handle is the live client owned by `connection`.
    let errno = unsafe { sys::esp_http_client_get_errno(handle) };
    (tls_error, flags, errno)
}

fn classify(code: i32, tls_error: i32, tls_flags: i32, errno: i32, phase: Phase) -> Kind {
    // Reads return the negated `ESP_ERR_HTTP_*` codes.
    let code = code.abs();
    match cert_flags(tls_flags) {
        CertFlags::Time => return Kind::CertTime,
        CertFlags::Unverified => return Kind::CertVerify,
        CertFlags::Clean => {}
    }
    match tls_error {
        sys::ESP_ERR_ESP_TLS_CANNOT_RESOLVE_HOSTNAME => return Kind::Dns,
        sys::ESP_ERR_ESP_TLS_CANNOT_CREATE_SOCKET
        | sys::ESP_ERR_ESP_TLS_UNSUPPORTED_PROTOCOL_FAMILY
        | sys::ESP_ERR_ESP_TLS_FAILED_CONNECT_TO_HOST
        | sys::ESP_ERR_ESP_TLS_SOCKET_SETOPT_FAILED => return Kind::Connect,
        sys::ESP_ERR_ESP_TLS_CONNECTION_TIMEOUT | sys::ESP_ERR_ESP_TLS_SERVER_HANDSHAKE_TIMEOUT => {
            return Kind::Timeout
        }
        sys::ESP_ERR_ESP_TLS_TCP_CLOSED_FIN
        | sys::ESP_ERR_MBEDTLS_SSL_READ_FAILED
        | sys::ESP_ERR_MBEDTLS_SSL_WRITE_FAILED => return Kind::Lost,
        0 => {}
        _ => return Kind::Tls,
    }
    if code == sys::ESP_ERR_NO_MEM {
        Kind::NoMemory
    } else if code == sys::ESP_ERR_HTTP_EAGAIN
        || code == sys::ESP_ERR_HTTP_READ_TIMEOUT
        || errno == sys::ETIMEDOUT as i32
        || errno == sys::EAGAIN as i32
    {
        Kind::Timeout
    } else if phase == Phase::Open || code == sys::ESP_ERR_HTTP_CONNECT {
        Kind::Connect
    } else {
        Kind::Lost
    }
}

/// Lets the 4-byte-aligned bundle live in a `static` (the bundle reader loads 32-bit offsets).
#[cfg(feature = "fake-service")]
#[repr(C, align(4))]
struct Aligned<B: ?Sized> {
    bytes: B,
}

#[cfg(feature = "fake-service")]
static TEST_BUNDLE: &Aligned<[u8]> = &Aligned {
    bytes: *include_bytes!(concat!(env!("OUT_DIR"), "/test_bundle.bin")),
};

#[cfg(feature = "fake-service")]
fn install_test_bundle() -> Result<(), EspError> {
    let bundle = &TEST_BUNDLE.bytes;
    // SAFETY: the bundle is a `'static`, 4-byte-aligned array that IDF only reads, and it stays
    // valid for the life of the program, as `esp_crt_bundle_set` requires.
    EspError::convert(unsafe { sys::esp_crt_bundle_set(bundle.as_ptr(), bundle.len()) })
}
