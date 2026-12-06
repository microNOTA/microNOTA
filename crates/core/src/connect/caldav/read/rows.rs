// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a listing answer holds: the members of a collection with their `ETag`s, the ones that were deleted, the new `sync-token`
//! and whether the server cut the report short.
//!
//! The answers of `sync-collection`, `calendar-query` and a depth-1 `PROPFIND` are all `multistatus` documents of the same shape. A
//! property's value arrives before the `status` that says whether it holds, so a `propstat` is kept aside and merged into its response
//! only when its status is a success. At most [`ROWS_MAX`] rows are kept; an answer with more is refused (the body bound is far below).

use crate::text::xml::{Event, Prop, Reject};

/// Rows kept from one answer.
const ROWS_MAX: usize = 4_096;

/// One response of a listing.
#[derive(Debug, Default, Clone)]
pub(super) struct Row {
    /// The address as sent.
    pub href: String,
    pub etag: Option<String>,
    /// The response's own status: `404` is a member that was deleted.
    pub status: Option<u16>,
    /// A collection (the listed one, or a sub-collection), not an object.
    pub collection: bool,
}

/// Everything a listing answer held that the read uses.
#[derive(Debug, Default)]
pub(super) struct ListScan {
    pub rows: Vec<Row>,
    /// The `sync-token` outside any response: where the report stands now.
    pub token: Option<String>,
    /// A response with status `507`: the report was cut at the limit and `token` continues it.
    pub truncated: bool,
    inside: bool,
    now: Row,
    pending: Row,
}

impl ListScan {
    pub fn event(&mut self, event: Event<'_>) -> Result<(), Reject> {
        match event {
            Event::ResponseStart => {
                self.inside = true;
                self.now = Row::default();
            }
            Event::Href(href) => self.now.href = href.to_owned(),
            Event::PropstatStart => self.pending = Row::default(),
            Event::Text(Prop::Etag, text) if !text.is_empty() => {
                self.pending.etag = Some(text.to_owned());
            }
            Event::Text(Prop::SyncToken, text) if !self.inside && !text.is_empty() => {
                self.token = Some(text.to_owned());
            }
            Event::ResourceType(kind) => self.pending.collection |= kind.collection,
            Event::PropstatStatus(code) if (200..300).contains(&code) => {
                let got = std::mem::take(&mut self.pending);
                self.now.etag = self.now.etag.take().or(got.etag);
                self.now.collection |= got.collection;
            }
            Event::ResponseStatus(code) => {
                self.truncated |= code == 507;
                self.now.status = Some(code);
            }
            Event::ResponseEnd => {
                self.inside = false;
                let row = std::mem::take(&mut self.now);
                if row.status == Some(507) || row.href.is_empty() {
                    return Ok(());
                }
                if self.rows.len() >= ROWS_MAX {
                    return Err(Reject);
                }
                self.rows.push(row);
            }
            _ => {}
        }
        Ok(())
    }
}
