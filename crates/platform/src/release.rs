// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The update's wire: `nota_core::update::net::Wire` over a [`https::Client`] of its own (the release source and the image fetch of `update::net` run on it).
//! The client verifies every hop against the image's certificate bundle (the `fake-service` build adds the LAN fake's test CA, [`Trust`]), follows no
//! redirect itself (core follows one and asks again), and has a transmit buffer for GitHub's 1 KB file URLs. It is made when the update starts, after the
//! session's other clients are dropped (one TLS client at a time), and dropped with the radio. A body is read in pieces of the caller's buffer;
//! while it waits for bytes `halt` is asked every second, so the recording gesture ends a download within about a second.

use esp_idf_svc::sys::EspError;
use nota_core::update::net::{Head, Wire, WireError};
use nota_core::{Clock, Millis};

use crate::clock::UptimeClock;
use crate::https::{Client, Error, Trust};

pub struct HttpWire<'h> {
    client: Client,
    halt: Box<dyn FnMut() -> bool + 'h>,
    halted: bool,
    failure: Option<Error>,
}

impl<'h> HttpWire<'h> {
    /// `halt` is asked while a read waits for bytes and answers `true` when the download must stop now.
    pub fn new(trust: Trust, halt: impl FnMut() -> bool + 'h) -> Result<HttpWire<'h>, EspError> {
        Ok(HttpWire {
            client: Client::for_downloads(trust)?,
            halt: Box::new(halt),
            halted: false,
            failure: None,
        })
    }

    /// The last request or read ended because `halt` said so (the read then failed with no bytes lost).
    pub fn halted(&self) -> bool {
        self.halted
    }

    /// Why the last failed request or read failed (the field log's kind comes from [`Error::net_kind`]).
    pub fn failure(&self) -> Option<Error> {
        self.failure
    }

    fn failed(&mut self, error: Error) -> WireError {
        self.halted = error == Error::Cancelled;
        self.failure = Some(error);
        WireError
    }
}

impl Wire for HttpWire<'_> {
    fn get(
        &mut self,
        url: &str,
        headers: &[(&str, &str)],
        wait: Millis,
    ) -> Result<Head, WireError> {
        self.halted = false;
        self.failure = None;
        let deadline = UptimeClock.now().saturating_add(wait);
        // The host and port only: a file URL's path and query can carry a signed token.
        let authority = url.split('/').nth(2).unwrap_or("?");
        let began = UptimeClock.now();
        let result = self.client.open_get(url, headers, deadline);
        log::info!(
            "release: GET to {authority} {} after {} ms (it may wait {} ms)",
            match &result {
                Ok(opened) => format!("answered {}", opened.status),
                Err(error) => format!("failed: {error:?}"),
            },
            UptimeClock.now().saturating_since(began).get(),
            wait.get()
        );
        match result {
            Ok(opened) => Ok(Head {
                status: opened.status,
                location: opened.location,
                content_range: opened.content_range,
                length: opened.length,
            }),
            Err(error) => Err(self.failed(error)),
        }
    }

    fn read(&mut self, buf: &mut [u8], wait: Millis) -> Result<usize, WireError> {
        match self.client.read_body(buf, wait, &mut *self.halt) {
            Ok(n) => Ok(n),
            Err(error) => Err(self.failed(error)),
        }
    }

    fn close(&mut self) {
        self.client.close_body();
    }
}
