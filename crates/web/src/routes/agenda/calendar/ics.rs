// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `GET /e/{id}.ics`: one event as
//! an iCalendar file, a chunked `text/calendar` download. The file is `nota_core::data::ics`'s;
//! the zone it is told in is the event's own, else the device's.
//!
//! `GET /e/{id}.ics` (`Part::Ics`; chunked `text/calendar`, `attachment`, 404 for a gone or undated
//! event, 405 `GET, HEAD`); `Held` is a producer over finished text, for `EventDetail::{zone,
//! created, ics()}`; **Download .ics** on the edit card; `/e/1` and `/e/1.ics` are in the sweep's
//! `PAGES`.

use std::io;

use nota_core::agenda::model::EventId;

use super::{failed, found, rejected};
use crate::backend::{IsoWeek, WebBackend, YearMonth};
use crate::http::{Body, Producer, Reject, Request, Response, StatusCode};
use crate::pages::{problem, strings};

mod span;

/// The device's name when the status does not give one: the first part of every `UID`'s domain.
const DEFAULT_HOST: &str = "nota";

/// A body built before the route returned, handed out in pieces.
pub(in crate::routes) struct Held {
    bytes: Vec<u8>,
    sent: usize,
}

impl Held {
    pub(in crate::routes) fn new(text: String) -> Held {
        Held {
            bytes: text.into_bytes(),
            sent: 0,
        }
    }
}

impl Producer for Held {
    fn fill(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let take = (self.bytes.len() - self.sent).min(buf.len());
        buf[..take].copy_from_slice(&self.bytes[self.sent..self.sent + take]);
        self.sent += take;
        Ok(take)
    }
}

/// The download of one event; 404 for an event that is gone and for one with no date (it has no
/// place in a calendar).
pub(super) fn download(backend: &dyn WebBackend, id: EventId) -> Response {
    let detail = match found(backend, id) {
        Ok(detail) => detail,
        Err(answer) => return answer,
    };
    let host = backend.host().unwrap_or_else(|| DEFAULT_HOST.to_owned());
    let Some(text) = nota_core::data::ics::file(&detail.ics(), &host, backend.settings().zone)
    else {
        return super::page(StatusCode::NOT_FOUND, problem(strings::EVENT_NO_ICS));
    };
    let name = strings::event_ics_name(detail.id.get());
    Response::new(StatusCode::OK)
        .header("Content-Type", "text/calendar; charset=utf-8")
        .header(
            "Content-Disposition",
            format!("attachment; filename=\"{name}\""),
        )
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(Body::Chunked(Box::new(Held::new(text))))
}

/// `GET /calendar.ics?week=YYYY-Www` or `?month=YYYY-MM`: the file of
/// every event on the days of the span, `VTIMEZONE`s for the zones its timed events use. The
/// month wins over the week, as on the page; neither is a bad request (the file is of a named
/// span, so it needs no clock). A span with no event has no file (404), as an undated event has
/// none: a calendar with no component is not a valid one.
pub(super) fn span(request: &Request<'_>, backend: &dyn WebBackend) -> Response {
    let query = request.query();
    let (name, from, to) = if let Some(text) = query.get("month") {
        let Some(month) = YearMonth::parse(text) else {
            return rejected(Reject::BadRequest);
        };
        let (from, to) = month.span();
        (strings::cal_ics_name("month", &month.code()), from, to)
    } else if let Some(text) = query.get("week") {
        let Some((week, (from, to))) =
            IsoWeek::parse(text).and_then(|week| Some((week, week.span()?)))
        else {
            return rejected(Reject::BadRequest);
        };
        (strings::cal_ics_name("week", &week.code()), from, to)
    } else {
        return rejected(Reject::BadRequest);
    };
    let events = match backend.calendar_events(from, to) {
        Ok(events) => events,
        Err(error) => return failed(error, backend),
    };
    if events.iter().all(|event| !event.ics().dated()) {
        return super::page(StatusCode::NOT_FOUND, problem(strings::CAL_NO_ICS));
    }
    let host = backend.host().unwrap_or_else(|| DEFAULT_HOST.to_owned());
    let file = span::SpanFile::new(events, host, backend.settings().zone);
    Response::new(StatusCode::OK)
        .header("Content-Type", "text/calendar; charset=utf-8")
        .header(
            "Content-Disposition",
            format!("attachment; filename=\"{name}\""),
        )
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(Body::Chunked(Box::new(file)))
}

#[cfg(test)]
mod tests;
