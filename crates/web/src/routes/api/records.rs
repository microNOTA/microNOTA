// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A list answer written in pieces: the head, the
//! records one at a time as the transfer buffer has room, the tail with `next`. The page of records
//! is already in memory (at most `P_API_PAGE`); its JSON is never held whole.

use std::io;

use nota_core::params::K_OUT_FORMAT;

use crate::http::Producer;

/// Writes one record into the buffer the producer keeps for it.
pub(super) type Render<T> = fn(&T, &mut Vec<u8>) -> io::Result<()>;

/// `{"format":1,"<key>":[` records separated by commas `],"next":<page>|null}`.
pub(super) struct Records<T> {
    head: Option<Vec<u8>>,
    items: std::vec::IntoIter<T>,
    render: Render<T>,
    tail: Option<Vec<u8>>,
    separate: bool,
    /// The piece being sent and how much of it has gone.
    pending: Vec<u8>,
    sent: usize,
}

impl<T> Records<T> {
    pub(super) fn new(key: &str, items: Vec<T>, next: Option<usize>, render: Render<T>) -> Self {
        let next = next.map_or_else(|| "null".to_owned(), |page| page.to_string());
        Records {
            head: Some(format!("{{\"format\":{K_OUT_FORMAT},\"{key}\":[").into_bytes()),
            items: items.into_iter(),
            render,
            tail: Some(format!("],\"next\":{next}}}").into_bytes()),
            separate: false,
            pending: Vec::new(),
            sent: 0,
        }
    }

    /// The next piece into `pending`; `false` at the end.
    fn refill(&mut self) -> io::Result<bool> {
        self.pending.clear();
        self.sent = 0;
        if let Some(head) = self.head.take() {
            self.pending = head;
            return Ok(true);
        }
        if let Some(item) = self.items.next() {
            if self.separate {
                self.pending.push(b',');
            }
            self.separate = true;
            (self.render)(&item, &mut self.pending)?;
            return Ok(true);
        }
        match self.tail.take() {
            Some(tail) => {
                self.pending = tail;
                Ok(true)
            }
            None => Ok(false),
        }
    }
}

impl<T: Send> Producer for Records<T> {
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() {
            if self.sent == self.pending.len() && !self.refill()? {
                break;
            }
            let take = (self.pending.len() - self.sent).min(buf.len() - filled);
            buf[filled..filled + take].copy_from_slice(&self.pending[self.sent..self.sent + take]);
            self.sent += take;
            filled += take;
        }
        Ok(filled)
    }
}
