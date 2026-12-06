// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What one answer hands on: remote items in batches, refusals in order, and the lines of a listing.
//!
//! An answer's output is staged here and committed only when the answer ended whole, so a request that is tried again never leaves
//! half of its items behind.

use crate::connect::conv::{Batcher, Refusal, RemoteItem, Step};
use crate::connect::{Reason, Seen, ID_MAX};

/// What the conversation hands to its caller, in order.
#[derive(Default)]
pub(super) struct Out {
    pub steps: Vec<Step>,
    pub listed: Vec<Seen>,
    batcher: Batcher,
    /// Items made in this answer.
    pub items: usize,
}

impl Out {
    pub fn item(&mut self, item: &RemoteItem) {
        match self.batcher.push(item) {
            Ok(full) => {
                self.items += 1;
                if let Some(batch) = full {
                    self.steps.push(Step::Items(batch));
                }
            }
            Err(_) => self.refuse(fit(&item.link.id), Reason::TooLong),
        }
    }

    /// A refusal; `id` is what the state can keep (`None`: it cannot be named, so nothing is recorded).
    pub fn refuse(&mut self, id: Option<String>, reason: Reason) {
        let Some(id) = id else { return };
        self.flush();
        self.steps.push(Step::Refused(Refusal { id, reason }));
    }

    /// The items waiting become a batch.
    pub fn flush(&mut self) {
        if let Some(batch) = std::mem::take(&mut self.batcher).finish() {
            self.steps.push(Step::Items(batch));
        }
    }

    pub fn list(&mut self, href: &str, etag: &str) {
        self.listed.push(Seen {
            href: href.to_owned(),
            etag: etag.to_owned(),
        });
    }
}

/// `text` as an id the state keeps: cut at `ID_MAX` bytes on a character boundary (an address that long only has to be recognised).
pub(super) fn fit(text: &str) -> Option<String> {
    let mut end = text.len().min(ID_MAX);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (end > 0).then(|| text[..end].to_owned())
}

/// The name a refusal goes by: the `UID`, else the address.
pub(super) fn name(uid: Option<&str>, href: &str) -> Option<String> {
    uid.and_then(fit).or_else(|| fit(href))
}
