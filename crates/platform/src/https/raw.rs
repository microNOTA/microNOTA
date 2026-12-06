// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The raw request path of [`Client`]: `request(verb, url, headers, body, deadline, sink)` for the
//! connectors' verbs.
//!
//! esp-idf-svc 0.53 sets the method and opens the connection in one call and has no `REPORT`, so
//! this path drives the held connection's handle itself (`set_url`, `set_method`, `set_header`,
//! `open`, `write`, `fetch_headers`, `read`, `flush_response`) and never touches the wrapper's
//! state, which stays *initial*: a `get` or `post_stream` on the same connection works afterwards.
//! The headers of the answer come through the wrapper's own event hook with its `user_data`
//! swapped for the length of one request (the type in [`Handler`] mirrors esp-idf-svc 0.53's
//! `EspHttpConnection::event_handler`: re-read its `client.rs` on a version bump). No redirect is
//! followed; the `Location` comes back. The answer goes to a [`Sink`] in [`PIECE`]s, never into a
//! `Vec`. Header values pass through zeroed buffers and no URL, header or body is logged.

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr};
use std::rc::Rc;

use esp_idf_svc::handle::RawHandle;
use esp_idf_svc::http::client::EspHttpConnection;
use esp_idf_svc::sys::{self, EspError};
use nota_core::settings::{Secret, Wipe};
use nota_core::Millis;

use super::{chunk_max, fail, set_timeout, Client, Control, Error, Kind, Phase};

/// Read size from the connection into the sink (`K_CONN_PIECE`).
pub const PIECE: usize = 2048;
/// The longest `Location` kept; a longer one is dropped (a cut redirect target would be wrong).
const LOCATION_MAX: usize = 512;
/// The longest `Content-Range` kept.
const RANGE_MAX: usize = 64;
/// The longest `ETag` kept (same rule).
const ETAG_MAX: usize = 128;

/// The request methods of the connectors. `esp_http_client_method_t` has all of them;
/// there is no `MKCALENDAR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Propfind,
    Proppatch,
    Mkcol,
    Report,
}

impl Verb {
    const fn method(self) -> sys::esp_http_client_method_t {
        match self {
            Verb::Get => sys::esp_http_client_method_t_HTTP_METHOD_GET,
            Verb::Post => sys::esp_http_client_method_t_HTTP_METHOD_POST,
            Verb::Put => sys::esp_http_client_method_t_HTTP_METHOD_PUT,
            Verb::Patch => sys::esp_http_client_method_t_HTTP_METHOD_PATCH,
            Verb::Delete => sys::esp_http_client_method_t_HTTP_METHOD_DELETE,
            Verb::Propfind => sys::esp_http_client_method_t_HTTP_METHOD_PROPFIND,
            Verb::Proppatch => sys::esp_http_client_method_t_HTTP_METHOD_PROPPATCH,
            Verb::Mkcol => sys::esp_http_client_method_t_HTTP_METHOD_MKCOL,
            Verb::Report => sys::esp_http_client_method_t_HTTP_METHOD_REPORT,
        }
    }
}

/// Where the body of an answer goes, one piece of at most [`PIECE`] bytes at a time.
/// `Control::Cancel` stops the read early (the rest of the answer is flushed or the connection
/// dropped); a closure `FnMut(&[u8]) -> Control` is a sink.
pub trait Sink {
    /// Called once, after the status and headers and before the first piece (`body_len` is 0 then);
    /// `Control::Cancel` stops before any body byte is read.
    fn head(&mut self, _reply: &Reply) -> Control {
        Control::Continue
    }

    fn piece(&mut self, bytes: &[u8]) -> Control;
}

impl<F: FnMut(&[u8]) -> Control> Sink for F {
    fn piece(&mut self, bytes: &[u8]) -> Control {
        self(bytes)
    }
}

/// What the caller sees of an answer whose body went to a [`Sink`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    /// The `Location` header when it is at most 512 bytes (redirects are never followed).
    pub location: Option<String>,
    /// The `ETag` header when it is at most 128 bytes.
    pub etag: Option<String>,
    /// The `Retry-After` header when it is a number of seconds.
    pub retry_after: Option<u32>,
    /// Bytes handed to the sink.
    pub body_len: u64,
    /// The sink asked to stop before the end of the body.
    pub stopped: bool,
}

/// `Authorization: <scheme> <credential>` in one exactly sized buffer that is zeroed when it
/// drops; `format!` would leave grown copies behind.
pub fn authorization(scheme: &str, credential: &str) -> Secret<String> {
    let mut value = String::with_capacity(scheme.len() + 1 + credential.len());
    value.push_str(scheme);
    value.push(' ');
    value.push_str(credential);
    Secret::new(value)
}

impl Client {
    /// One request of a connector on the held connection (a new one when none is held), the
    /// answer's body given to `sink` in [`PIECE`]s. `body` goes out in `K_TX_CHUNK` writes with its
    /// `Content-Length`. `https://` only; a URL, header name or value with a control character, or
    /// a `Content-Length`, `Transfer-Encoding` or `Host` header, is [`Error::Url`]. Every wait is
    /// bounded by `K_TX_STALL` and `deadline`. Headers set for the request are deleted after it.
    /// Any error drops the connection; so does a stop whose rest of answer cannot be flushed, and an
    /// answer whose server closes after it.
    pub fn request(
        &mut self,
        verb: Verb,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        deadline: Millis,
        sink: &mut dyn Sink,
    ) -> Result<Reply, Error> {
        match self.raw(verb, url, headers, body, deadline, sink) {
            Ok((reply, true)) => Ok(reply),
            Ok((reply, false)) => {
                self.set_connection(None);
                Ok(reply)
            }
            Err(e) => {
                self.set_connection(None);
                Err(e)
            }
        }
    }

    /// The answer and whether the connection can be kept.
    fn raw(
        &mut self,
        verb: Verb,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        deadline: Millis,
        sink: &mut dyn Sink,
    ) -> Result<(Reply, bool), Error> {
        let request = Prepared::new(url, headers, body)?;
        #[cfg(feature = "fieldlog")]
        let free_before = self
            .connection
            .is_none()
            .then(crate::fieldlog::internal_free);
        self.ensure_connection()?;
        let stale = std::mem::take(&mut self.wrapper_headers);
        let Some(connection) = self.connection.as_mut() else {
            return Err(Error::Transient(Kind::Connect));
        };
        let handle = connection.handle();
        delete_headers(handle, &stale);
        set_timeout(connection, deadline, true)?;
        let sent = request.apply(handle, verb)?;
        let seen = Rc::new(RefCell::new(Seen::new(LOCATION_MAX)));
        let _listener =
            Listener::install(handle, &seen).map_err(|e| fail(None, Phase::Open, &e))?;
        // SAFETY: the handle is the live client owned by `connection`; the length is a plain number.
        let code = unsafe { sys::esp_http_client_open(handle, request.length) };
        EspError::convert(code).map_err(|e| fail(Some(&*connection), Phase::Open, &e))?;
        #[cfg(feature = "fieldlog")]
        if let Some(before) = free_before {
            crate::fieldlog::tls_client(before);
        }
        write_all(connection, request.body, deadline)?;
        set_timeout(connection, deadline, false)?;
        // SAFETY: the handle is the live client owned by `connection`.
        let head = unsafe { sys::esp_http_client_fetch_headers(handle) };
        if head < 0 {
            return Err(fail(Some(&*connection), Phase::Answer, &error_of(head)));
        }
        // SAFETY: as above.
        let status = unsafe { sys::esp_http_client_get_status_code(handle) };
        let Ok(status) = u16::try_from(status) else {
            return Err(Error::Transient(Kind::Lost));
        };
        let seen = seen.take();
        let head = Reply {
            status,
            location: seen.location.clone(),
            etag: seen.etag.clone(),
            retry_after: seen.retry_after,
            body_len: 0,
            stopped: false,
        };
        let outcome = if sink.head(&head) == Control::Cancel {
            stop_at_head(connection, deadline)
        } else {
            read_into(connection, deadline, sink)?
        };
        drop(sent);
        let reply = Reply {
            status,
            location: seen.location,
            etag: seen.etag,
            retry_after: seen.retry_after,
            body_len: outcome.len,
            stopped: outcome.stopped,
        };
        Ok((reply, outcome.keep))
    }
}

/// A request that passed the checks: C copies of the URL and the headers, in buffers that are
/// zeroed when they drop.
pub(super) struct Prepared<'a> {
    url: CText,
    headers: Vec<(CText, CText)>,
    body: &'a [u8],
    length: i32,
}

impl<'a> Prepared<'a> {
    pub(super) fn new(
        url: &str,
        headers: &[(&str, &str)],
        body: &'a [u8],
    ) -> Result<Prepared<'a>, Error> {
        if !url.starts_with("https://") {
            return Err(Error::Url);
        }
        let length = i32::try_from(body.len()).map_err(|_| Error::Source)?;
        let mut list = Vec::with_capacity(headers.len());
        for (name, value) in headers {
            if !is_name(name) || owned_by_client(name) {
                return Err(Error::Url);
            }
            list.push((
                CText::new(name).ok_or(Error::Url)?,
                CText::new(value).ok_or(Error::Url)?,
            ));
        }
        Ok(Prepared {
            url: CText::new(url).ok_or(Error::Url)?,
            headers: list,
            body,
            length,
        })
    }

    /// Hands URL, method and headers to the client; the returned guard deletes the headers again
    /// when it drops (the client keeps them for its next request otherwise).
    pub(super) fn apply(
        &self,
        handle: sys::esp_http_client_handle_t,
        verb: Verb,
    ) -> Result<Sent, Error> {
        // SAFETY: the handle is the live client of the held connection; the client copies the URL.
        let code = unsafe { sys::esp_http_client_set_url(handle, self.url.as_ptr()) };
        EspError::convert(code).map_err(|e| fail(None, Phase::Open, &e))?;
        // SAFETY: the handle is live; the call stores a number.
        let code = unsafe { sys::esp_http_client_set_method(handle, verb.method()) };
        EspError::convert(code).map_err(|e| fail(None, Phase::Open, &e))?;
        let mut sent = Sent {
            handle,
            names: Vec::with_capacity(self.headers.len()),
        };
        for (name, value) in &self.headers {
            // SAFETY: the handle is live; the client copies both NUL-terminated strings.
            let code =
                unsafe { sys::esp_http_client_set_header(handle, name.as_ptr(), value.as_ptr()) };
            sent.names.push(name.clone());
            EspError::convert(code).map_err(|e| fail(None, Phase::Open, &e))?;
        }
        Ok(sent)
    }
}

/// Deletes the headers of one request from the client when it drops.
pub(super) struct Sent {
    handle: sys::esp_http_client_handle_t,
    names: Vec<CText>,
}

impl Drop for Sent {
    fn drop(&mut self) {
        for name in &self.names {
            // SAFETY: the handle belongs to the connection that outlives this guard (it is only
            // dropped by `Client::request` after the guard); the client only reads the name.
            unsafe { sys::esp_http_client_delete_header(self.handle, name.as_ptr()) };
        }
    }
}

/// Deletes headers a wrapper request left on the client (`Client::wrapper_headers`).
pub(super) fn delete_headers(handle: sys::esp_http_client_handle_t, names: &[String]) {
    for name in names {
        if let Some(name) = CText::new(name) {
            // SAFETY: the handle is the live client of the held connection; the client only reads
            // the name.
            unsafe { sys::esp_http_client_delete_header(handle, name.as_ptr()) };
        }
    }
}

/// A NUL-terminated copy of a URL or header text for the C client. Refuses control characters
/// (a CR or LF would split the request) and zeroes itself when dropped.
#[derive(Clone)]
struct CText(Vec<u8>);

impl CText {
    fn new(text: &str) -> Option<CText> {
        if text.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f) {
            return None;
        }
        let mut bytes = Vec::with_capacity(text.len() + 1);
        bytes.extend_from_slice(text.as_bytes());
        bytes.push(0);
        Some(CText(bytes))
    }

    fn as_ptr(&self) -> *const c_char {
        self.0.as_ptr().cast()
    }
}

impl Drop for CText {
    fn drop(&mut self) {
        self.0.wipe();
    }
}

fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

/// The client sets these itself (`Content-Length` from the body, the others from the URL).
fn owned_by_client(name: &str) -> bool {
    ["Content-Length", "Transfer-Encoding", "Host"]
        .iter()
        .any(|own| name.eq_ignore_ascii_case(own))
}

fn write_all(
    connection: &mut EspHttpConnection,
    body: &[u8],
    deadline: Millis,
) -> Result<(), Error> {
    let handle = connection.handle();
    let mut sent = 0;
    while sent < body.len() {
        set_timeout(connection, deadline, true)?;
        let piece = &body[sent..body.len().min(sent + chunk_max())];
        let len = i32::try_from(piece.len()).unwrap_or(i32::MAX);
        // SAFETY: the handle is the live client; `piece` is valid for `len` bytes and the client
        // only reads it.
        let n = unsafe { sys::esp_http_client_write(handle, piece.as_ptr().cast(), len) };
        // A write that times out returns 0 bytes without an error.
        match usize::try_from(n) {
            Ok(0) => return Err(Error::Transient(Kind::Timeout)),
            Ok(n) => sent += n,
            Err(_) => return Err(fail(Some(&*connection), Phase::Send, &error_of(n.into()))),
        }
    }
    Ok(())
}

struct Outcome {
    len: u64,
    stopped: bool,
    keep: bool,
}

fn read_into(
    connection: &mut EspHttpConnection,
    deadline: Millis,
    sink: &mut dyn Sink,
) -> Result<Outcome, Error> {
    let handle = connection.handle();
    let mut buf = vec![0u8; PIECE];
    let mut out = Outcome {
        len: 0,
        stopped: false,
        keep: true,
    };
    loop {
        set_timeout(connection, deadline, true)?;
        let len = i32::try_from(buf.len()).unwrap_or(i32::MAX);
        // SAFETY: the handle is the live client; `buf` is valid for `len` writable bytes.
        let n = unsafe { sys::esp_http_client_read(handle, buf.as_mut_ptr().cast(), len) };
        let n = match usize::try_from(n) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => return Err(fail(Some(&*connection), Phase::Answer, &error_of(n.into()))),
        };
        out.len += n as u64;
        nota_core::pause::point();
        if sink.piece(&buf[..n]) == Control::Cancel {
            out.stopped = true;
            out.keep = flush(connection, deadline);
            break;
        }
    }
    out.keep &= persistent(handle);
    Ok(out)
}

/// The sink stopped at the head: the whole body is the rest to flush.
fn stop_at_head(connection: &mut EspHttpConnection, deadline: Millis) -> Outcome {
    let keep = flush(connection, deadline) && persistent(connection.handle());
    Outcome {
        len: 0,
        stopped: true,
        keep,
    }
}

/// A server that closes after its answer (HTTP/1.0, `Connection: close`) leaves a connection the
/// next request would fail on.
fn persistent(handle: sys::esp_http_client_handle_t) -> bool {
    // SAFETY: the handle is the live client; the call only reads its parser's state.
    unsafe { sys::esp_http_client_is_persistent_connection(handle) }
}

/// Reads the rest of an answer the sink stopped, so the connection can serve the next request.
fn flush(connection: &mut EspHttpConnection, deadline: Millis) -> bool {
    if set_timeout(connection, deadline, true).is_err() {
        return false;
    }
    let mut flushed = 0_i32;
    // SAFETY: the handle is the live client; the out-pointer refers to a local that outlives the call.
    let code = unsafe { sys::esp_http_client_flush_response(connection.handle(), &mut flushed) };
    code == sys::ESP_OK as sys::esp_err_t
}

/// The error of a negative return code (`-ESP_ERR_HTTP_*` for a timeout, `ESP_FAIL` otherwise).
fn error_of(code: i64) -> EspError {
    i32::try_from(code)
        .ok()
        .and_then(EspError::from)
        .unwrap_or_else(EspError::from_infallible::<{ sys::ESP_FAIL }>)
}

/// The headers of the answer that the caller sees.
#[derive(Default)]
pub(super) struct Seen {
    location_max: usize,
    pub(super) location: Option<String>,
    etag: Option<String>,
    retry_after: Option<u32>,
    pub(super) content_range: Option<String>,
}

impl Seen {
    pub(super) fn new(location_max: usize) -> Seen {
        Seen {
            location_max,
            location: None,
            etag: None,
            retry_after: None,
            content_range: None,
        }
    }

    fn note(&mut self, key: &str, value: &str) {
        if key.eq_ignore_ascii_case("Location") {
            self.location = (value.len() <= self.location_max).then(|| value.to_owned());
        } else if key.eq_ignore_ascii_case("Content-Range") {
            self.content_range = (value.len() <= RANGE_MAX).then(|| value.to_owned());
        } else if key.eq_ignore_ascii_case("ETag") {
            self.etag = (value.len() <= ETAG_MAX).then(|| value.to_owned());
        } else if key.eq_ignore_ascii_case("Retry-After") {
            self.retry_after = value.trim().parse().ok();
        }
    }
}

/// esp-idf-svc 0.53's `EspHttpConnection::event_handler` as its `on_events` reads `user_data`.
type Handler = Option<Box<dyn Fn(&sys::esp_http_client_event_t) -> sys::esp_err_t>>;

/// Points the client's `user_data` at a handler of ours until it drops, then puts the wrapper's
/// back. The wrapper's own `on_events` stays the client's event function and calls ours.
pub(super) struct Listener {
    handle: sys::esp_http_client_handle_t,
    wrapper: *mut c_void,
    _handler: Box<Handler>,
}

impl Listener {
    pub(super) fn install(
        handle: sys::esp_http_client_handle_t,
        seen: &Rc<RefCell<Seen>>,
    ) -> Result<Listener, EspError> {
        let seen = Rc::clone(seen);
        let handler: Box<Handler> = Box::new(Some(Box::new(move |event| {
            if event.event_id == sys::esp_http_client_event_id_t_HTTP_EVENT_ON_HEADER {
                // SAFETY: for this event the client sets both to NUL-terminated strings that stay
                // valid during the callback.
                let pair = unsafe { (text(event.header_key), text(event.header_value)) };
                if let (Some(key), Some(value)) = pair {
                    seen.borrow_mut().note(key, value);
                }
            }
            sys::ESP_OK as sys::esp_err_t
        })));
        let mut wrapper: *mut c_void = std::ptr::null_mut();
        // SAFETY: the handle is the live client; the out-pointer refers to a local.
        EspError::convert(unsafe { sys::esp_http_client_get_user_data(handle, &mut wrapper) })?;
        let mine = (&*handler as *const Handler).cast_mut().cast::<c_void>();
        // SAFETY: the handle is live; `mine` stays valid until `drop` puts the old pointer back.
        EspError::convert(unsafe { sys::esp_http_client_set_user_data(handle, mine) })?;
        Ok(Listener {
            handle,
            wrapper,
            _handler: handler,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: the handle belongs to the held connection, which outlives this guard; the
        // pointer is the one the client had before `install`.
        unsafe { sys::esp_http_client_set_user_data(self.handle, self.wrapper) };
    }
}

/// # Safety
/// `ptr` is null or points at a NUL-terminated string that outlives the returned reference.
unsafe fn text<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: by the caller's contract.
    unsafe { CStr::from_ptr(ptr) }.to_str().ok()
}
