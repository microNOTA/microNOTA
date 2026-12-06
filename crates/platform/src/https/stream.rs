// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The pulled answer of [`Client`]: `open_get` sends a `GET` and returns the head, `read_body` hands the body out a piece at a time, so the
//! caller decides between two pieces whether to go on (the update's download, which the recording gesture stops). Like the raw path it drives the
//! held connection's handle, follows no redirect (the head's `Location` comes back whole, up to [`LOCATION_MAX`]), and never touches the wrapper's
//! state. A body that is read to its end on a connection the server keeps leaves it held for the next request to the same host; anything else drops it.

use std::cell::RefCell;
use std::rc::Rc;

use esp_idf_svc::handle::RawHandle;
use esp_idf_svc::sys::{self, EspError};
use nota_core::{Clock, Millis};

use super::raw::{delete_headers, Listener, Prepared, Seen, Verb};
use super::{fail, set_timeout, Client, Error, Kind, Phase};
use crate::clock::UptimeClock;

/// The longest `Location` kept: GitHub's redirect to its file host is about 1 KB, the header buffers are sized for twice that.
pub const LOCATION_MAX: usize = 2048;
/// The longest wait on the socket before the caller's `halt` is asked again.
const HALT_STEP: u64 = 1_000;

/// The head of an answer whose body is still to be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub status: u16,
    /// The `Location` header when it is at most [`LOCATION_MAX`] bytes.
    pub location: Option<String>,
    /// The `Content-Range` header when it is at most 64 bytes.
    pub content_range: Option<String>,
    /// The body's length when the answer announces one (a chunked body has none).
    pub length: Option<u64>,
}

impl Client {
    /// `GET url` with `headers`, the head of the answer back; read the body with [`Client::read_body`]. The wait for the head is bounded by
    /// `deadline` (a stall by `K_TX_STALL`). `https://` only. Any error drops the connection. The next request on this client settles the
    /// body: a body that was not read to its end drops the connection.
    pub fn open_get(
        &mut self,
        url: &str,
        headers: &[(&str, &str)],
        deadline: Millis,
    ) -> Result<Opened, Error> {
        let result = self.open_head(url, headers, deadline);
        if result.is_err() {
            self.set_connection(None);
        }
        result
    }

    fn open_head(
        &mut self,
        url: &str,
        headers: &[(&str, &str)],
        deadline: Millis,
    ) -> Result<Opened, Error> {
        let request = Prepared::new(url, headers, &[])?;
        self.ensure_connection()?;
        let stale = std::mem::take(&mut self.wrapper_headers);
        let Some(connection) = self.connection.as_mut() else {
            return Err(Error::Transient(Kind::Connect));
        };
        let handle = connection.handle();
        delete_headers(handle, &stale);
        set_timeout(connection, deadline, true)?;
        let sent = request.apply(handle, Verb::Get)?;
        let seen = Rc::new(RefCell::new(Seen::new(LOCATION_MAX)));
        let _listener =
            Listener::install(handle, &seen).map_err(|e| fail(None, Phase::Open, &e))?;
        // SAFETY: the handle is the live client owned by `connection`; the length is a plain number.
        let code = unsafe { sys::esp_http_client_open(handle, 0) };
        EspError::convert(code).map_err(|e| fail(Some(&*connection), Phase::Open, &e))?;
        set_timeout(connection, deadline, false)?;
        // SAFETY: the handle is the live client owned by `connection`.
        let length = unsafe { sys::esp_http_client_fetch_headers(handle) };
        if length < 0 {
            let error = EspError::from(i32::try_from(length).unwrap_or(sys::ESP_FAIL))
                .unwrap_or_else(EspError::from_infallible::<{ sys::ESP_FAIL }>);
            return Err(fail(Some(&*connection), Phase::Answer, &error));
        }
        // SAFETY: as above.
        let status = unsafe { sys::esp_http_client_get_status_code(handle) };
        let Ok(status) = u16::try_from(status) else {
            return Err(Error::Transient(Kind::Lost));
        };
        drop(sent);
        let seen = seen.take();
        self.body_open = true;
        Ok(Opened {
            status,
            location: seen.location,
            content_range: seen.content_range,
            length: u64::try_from(length).ok().filter(|len| *len > 0),
        })
    }

    /// The next piece of the open answer's body into `buf`, `Ok(0)` at its end. Waits up to `wait` for a first byte, in steps of one second
    /// after each of which `halt` is asked: `true` ends the read with [`Error::Cancelled`] (the connection is dropped). A body that ends
    /// before its announced length is a lost connection. Any error drops the connection.
    pub fn read_body(
        &mut self,
        buf: &mut [u8],
        wait: Millis,
        halt: &mut dyn FnMut() -> bool,
    ) -> Result<usize, Error> {
        let result = self.read_piece(buf, wait, halt);
        if result.is_err() {
            self.set_connection(None);
        }
        result
    }

    fn read_piece(
        &mut self,
        buf: &mut [u8],
        wait: Millis,
        halt: &mut dyn FnMut() -> bool,
    ) -> Result<usize, Error> {
        if !self.body_open || buf.is_empty() {
            return Ok(0);
        }
        let Some(connection) = self.connection.as_mut() else {
            return Err(Error::Transient(Kind::Lost));
        };
        let handle = connection.handle();
        let give_up = UptimeClock.now().saturating_add(wait);
        let len = i32::try_from(buf.len()).unwrap_or(i32::MAX);
        loop {
            let left = give_up.saturating_since(UptimeClock.now()).get();
            if left == 0 {
                return Err(Error::Transient(Kind::Timeout));
            }
            if halt() {
                return Err(Error::Cancelled);
            }
            let step = i32::try_from(left.min(HALT_STEP)).unwrap_or(i32::MAX);
            // SAFETY: the handle is the live client owned by `connection`; the call only stores a number.
            let code = unsafe { sys::esp_http_client_set_timeout_ms(handle, step) };
            EspError::convert(code).map_err(|e| fail(Some(&*connection), Phase::Answer, &e))?;
            // SAFETY: the handle is the live client; `buf` is valid for `len` writable bytes.
            let n = unsafe { sys::esp_http_client_read(handle, buf.as_mut_ptr().cast(), len) };
            match usize::try_from(n) {
                Ok(0) => return self.end_of_body(),
                Ok(n) => return Ok(n),
                // Nothing came within the step: ask `halt` again.
                Err(_) if -n == sys::ESP_ERR_HTTP_EAGAIN => continue,
                Err(_) => {
                    let error = EspError::from(n)
                        .unwrap_or_else(EspError::from_infallible::<{ sys::ESP_FAIL }>);
                    return Err(fail(Some(&*connection), Phase::Answer, &error));
                }
            }
        }
    }

    /// `esp_http_client_read` returned 0: the body is complete, or the server closed before its end.
    fn end_of_body(&mut self) -> Result<usize, Error> {
        let Some(connection) = self.connection.as_ref() else {
            return Err(Error::Transient(Kind::Lost));
        };
        // SAFETY: the handle is the live client owned by `connection`; the call only reads its parser's state.
        if unsafe { sys::esp_http_client_is_complete_data_received(connection.handle()) } {
            self.end_body();
            Ok(0)
        } else {
            Err(Error::Transient(Kind::Lost))
        }
    }

    /// Ends the open answer: its connection stays held when the whole body was received and the server keeps connections, else it is dropped.
    pub(super) fn end_body(&mut self) {
        if !std::mem::take(&mut self.body_open) {
            return;
        }
        let keep = self.connection.as_ref().is_some_and(|connection| {
            let handle = connection.handle();
            // SAFETY: the handle is the live client owned by `connection`; both calls only read its parser's state.
            unsafe {
                sys::esp_http_client_is_complete_data_received(handle)
                    && sys::esp_http_client_is_persistent_connection(handle)
            }
        });
        if !keep {
            self.set_connection(None);
        }
    }

    /// Drops an open answer without reading the rest of it (the caller is done: a stopped download, a redirect it does not follow).
    pub fn close_body(&mut self) {
        self.end_body();
    }
}
