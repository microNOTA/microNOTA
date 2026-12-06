// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a multiget answer holds: one response per object, each with its `ETag` and its `calendar-data`, read in pieces.
//!
//! The scanner hands the object over in `Data` pieces; the reader turns them into events and [`Object`] keeps what the device maps.
//! The `ETag` can come before or after the data, so an object is mapped when its response ends. A response answered `404` is a
//! deletion; one whose object does not read (or is over its bound) is that object's refusal and the others carry on. Hrefs of the
//! responses that ended are kept so that a request that was cut short asks again for the rest only.

use super::map::{self, Env};
use super::object::Object;
use super::out::{name, Out};
use crate::connect::Reason;
use crate::params::K_CONN_ITEM_MAX;
use crate::pause;
use crate::text::ical::{self, Reader};
use crate::text::xml::{Event, Prop, Reject};

/// Items one answer may make before the rest is left for another request (a series of a hundred occurrences is a hundred).
pub(super) const ITEMS_MAX: usize = 400;

/// One response as far as it is read.
#[derive(Debug, Default)]
struct Response {
    href: String,
    etag: Option<String>,
    pending: Option<String>,
    status: Option<u16>,
    /// Bytes of `calendar-data` seen.
    seen: usize,
    open: bool,
    data: bool,
    bad: Option<Reason>,
}

pub(super) struct FetchScan {
    reader: Reader,
    object: Object,
    now: Response,
    /// Addresses (as sent) of the responses that ended.
    pub completed: Vec<String>,
}

impl FetchScan {
    pub fn new() -> FetchScan {
        FetchScan {
            reader: Reader::new(K_CONN_ITEM_MAX),
            object: Object::default(),
            now: Response::default(),
            completed: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        self.reader.reset();
        self.object.reset();
        self.now = Response::default();
        self.completed.clear();
    }

    pub fn event(&mut self, event: Event<'_>, env: &Env<'_>, out: &mut Out) -> Result<(), Reject> {
        match event {
            Event::ResponseStart => self.now = Response::default(),
            Event::Href(href) => self.now.href = href.to_owned(),
            Event::PropstatStart => self.now.pending = None,
            Event::Text(Prop::Etag, text) if !text.is_empty() => {
                self.now.pending = Some(text.to_owned());
            }
            Event::PropstatStatus(code) if (200..300).contains(&code) => {
                let etag = self.now.pending.take();
                self.now.etag = self.now.etag.take().or(etag);
            }
            Event::ResponseStatus(code) => self.now.status = Some(code),
            Event::DataStart => self.start(),
            Event::Data(piece) => self.data(piece),
            Event::DataEnd => self.finish(),
            Event::ResponseEnd => self.end(env, out),
            _ => {}
        }
        Ok(())
    }

    fn start(&mut self) {
        pause::point();
        self.reader.reset();
        self.object.reset();
        self.now.seen = 0;
        self.now.open = true;
        self.now.bad = None;
    }

    fn data(&mut self, piece: &str) {
        if !self.now.open || self.now.bad.is_some() {
            return;
        }
        self.now.seen += piece.len();
        let object = &mut self.object;
        let fed = self.reader.feed(piece.as_bytes(), &mut |event| {
            object.event(&event);
            Ok(())
        });
        if let Err(error) = fed {
            self.now.bad = Some(reason_of(error));
        }
    }

    fn finish(&mut self) {
        if !self.now.open {
            return;
        }
        self.now.open = false;
        if self.now.bad.is_some() || self.now.seen == 0 {
            return;
        }
        let object = &mut self.object;
        let ended = self.reader.finish(&mut |event| {
            object.event(&event);
            Ok(())
        });
        match ended {
            Ok(()) => self.now.data = true,
            Err(error) => self.now.bad = Some(reason_of(error)),
        }
    }

    fn end(&mut self, env: &Env<'_>, out: &mut Out) {
        let now = std::mem::take(&mut self.now);
        if now.href.is_empty() {
            return;
        }
        self.completed.push(now.href.clone());
        if now.status == Some(404) {
            return map::gone(env, &now.href, out);
        }
        if let Some(reason) = now.bad {
            return out.refuse(name(None, &now.href), reason);
        }
        if let (true, Some(etag)) = (now.data, now.etag.as_deref()) {
            map::object(&self.object, self.reader.zones(), env, &now.href, etag, out);
        }
    }

    /// Enough items for this answer.
    pub fn is_full(out: &Out) -> bool {
        out.items >= ITEMS_MAX
    }
}

fn reason_of(error: ical::Error) -> Reason {
    match error {
        ical::Error::TooLong => Reason::TooLong,
        _ => Reason::Malformed,
    }
}
