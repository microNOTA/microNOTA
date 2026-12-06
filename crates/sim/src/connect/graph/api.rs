// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Graph's calendar side of the fake: the router for `/v1.0/me/…`, the sign-in check, `me/calendars`, `calendarView/delta`, and
//! the create, read, `PATCH` and `DELETE` of events (with `transactionId`, `If-Match` on the change key, `Prefer` for ids, body type
//! and page size). To Do is in `todo`.

use nota_core::connect::conv::{Auth, Verb};
use serde_json::{json, Value};

use super::json::{apply_event, calendar_json, event_json, immutable_id, removed_json, View};
use super::store::{Event, Slot};
use super::wire::{pair, parse_wall, zone_to_utc};
use super::{gerr, FakeGraph, Out, Route, Select, GRAPH_HOST};

/// The change key of an entity at a change counter.
pub(super) fn change_key(seq: u64) -> String {
    format!("DwAAABYAAA{seq:06x}")
}

/// The parts of `Prefer` the fake reads (the conversation sends one header, so the list is comma-separated inside it).
#[derive(Debug, Default)]
pub(super) struct Prefer {
    pub immutable: bool,
    pub text: bool,
    pub zone: Option<String>,
    pub page: Option<usize>,
}

impl Prefer {
    pub fn parse(value: Option<&str>) -> Prefer {
        let mut prefer = Prefer::default();
        let mut entries = Vec::new();
        let mut current = String::new();
        let mut quoted = false;
        for c in value.unwrap_or_default().chars() {
            match c {
                '"' => {
                    quoted = !quoted;
                    current.push(c);
                }
                ',' if !quoted => entries.push(std::mem::take(&mut current)),
                _ => current.push(c),
            }
        }
        entries.push(current);
        for entry in entries {
            let (key, val) = entry.split_once('=').unwrap_or((entry.as_str(), ""));
            let val = val.trim().trim_matches('"');
            match key.trim() {
                "IdType" => prefer.immutable = val == "ImmutableId",
                "outlook.body-content-type" => prefer.text = val == "text",
                "outlook.timezone" => prefer.zone = Some(val.to_owned()),
                "odata.maxpagesize" => prefer.page = val.parse().ok(),
                _ => {}
            }
        }
        prefer
    }
}

/// One request to the API host as the handlers see it.
pub(super) struct Call<'a> {
    pub verb: Verb,
    /// The path as sent, without its query.
    pub base: String,
    /// The segments after `/v1.0/me`, percent-decoded.
    pub segs: Vec<String>,
    pub query: Vec<(String, String)>,
    pub prefer: Prefer,
    pub content_type: Option<&'a str>,
    pub if_match: Option<&'a str>,
    pub body: &'a [u8],
}

/// What an API path names (the verb tells a read from a write).
pub(super) fn route_of(segs: &[&str]) -> Route {
    match segs {
        ["calendars"] => Route::Calendars,
        ["calendars", _, "calendarView", "delta"] => Route::CalendarView,
        ["calendars", _, "events"] => Route::Events,
        ["calendars", _, "events", _] | ["events", _] => Route::Event,
        ["todo", "lists"] => Route::Lists,
        ["todo", "lists", "delta"] => Route::ListsDelta,
        ["todo", "lists", _] => Route::List,
        ["todo", "lists", _, "tasks"] => Route::Tasks,
        ["todo", "lists", _, "tasks", "delta"] => Route::TasksDelta,
        ["todo", "lists", _, "tasks", _] => Route::Task,
        ["todo", "lists", _, "tasks", _, "linkedResources"] => Route::Linked,
        _ => Route::Unknown,
    }
}

pub(super) fn not_found() -> Out {
    gerr(
        404,
        "ErrorItemNotFound",
        "The specified object was not found in the store.",
    )
}

fn denied() -> Out {
    gerr(
        403,
        "ErrorAccessDenied",
        "Access is denied. Check credentials and try again.",
    )
}

impl FakeGraph {
    fn check_token(&mut self, auth: Auth) -> Option<Out> {
        let expired = "Access token has expired or is not yet valid.";
        let why = if auth != Auth::Bearer {
            Some("Access token is empty.")
        } else if !self.oauth.access_ok {
            Some(expired)
        } else {
            match self.oauth.access_left {
                Some(0) => {
                    self.oauth.access_ok = false;
                    Some(expired)
                }
                Some(n) => {
                    self.oauth.access_left = Some(n - 1);
                    None
                }
                None => None,
            }
        };
        why.map(|m| gerr(401, "InvalidAuthenticationToken", m))
    }

    pub(super) fn api(&mut self, call: &Call<'_>, auth: Auth) -> Out {
        if let Some(out) = self.check_token(auth) {
            return out;
        }
        let s: Vec<&str> = call.segs.iter().map(String::as_str).collect();
        let route = route_of(&s);
        match (route, call.verb, s.as_slice()) {
            (Route::Calendars, Verb::Get, _) => self.calendars(call),
            (Route::CalendarView, Verb::Get, [_, cal, ..]) => self.view_delta(call, cal),
            (Route::Events, Verb::Post, [_, cal, ..]) => self.create_event(call, cal),
            (Route::Event, _, [_, cal, _, id]) => self.event_op(call, Some(cal), id),
            (Route::Event, _, [_, id]) => self.event_op(call, None, id),
            (Route::Unknown, ..) => gerr(
                400,
                "BadRequest",
                &format!(
                    "Resource not found for the segment '{}'.",
                    s.first().copied().unwrap_or("")
                ),
            ),
            _ => self.todo(call, route, &s),
        }
    }

    // ---- shared pieces

    pub(super) fn page_size(&self, call: &Call<'_>) -> usize {
        let top = pair(&call.query, "$top").and_then(|t| t.parse().ok());
        self.page
            .or(call.prefer.page)
            .or(top)
            .unwrap_or(50)
            .clamp(1, 1_000)
    }

    pub(super) fn view(&self, call: &Call<'_>) -> Result<View, Out> {
        let select = match (pair(&call.query, "$select"), self.select) {
            (Some(_), Select::Refuse) => {
                return Err(gerr(
                    400,
                    "BadRequest",
                    "The query option $select is not supported here.",
                ))
            }
            (Some(list), Select::Honour) => {
                Some(list.split(',').map(|s| s.trim().to_owned()).collect())
            }
            _ => None,
        };
        if call.prefer.zone.as_deref().is_some_and(|z| z != "UTC") {
            return Err(gerr(
                400,
                "ErrorInvalidTimeZone",
                "The fake answers in UTC only.",
            ));
        }
        Ok(View {
            immutable: call.prefer.immutable,
            text: call.prefer.text,
            select,
            linked: pair(&call.query, "$expand").is_some_and(|e| e.contains("linkedResources")),
        })
    }

    pub(super) fn json_body(&self, call: &Call<'_>) -> Result<Value, Out> {
        if call.body.len() > self.item_max {
            return Err(gerr(
                413,
                "RequestEntityTooLarge",
                "The request is too large.",
            ));
        }
        if !call
            .content_type
            .is_some_and(|t| t.starts_with("application/json"))
        {
            return Err(gerr(
                415,
                "UnsupportedMediaType",
                "The request needs a Content-Type of application/json.",
            ));
        }
        serde_json::from_slice(call.body)
            .map_err(|_| gerr(400, "BadRequest", "Unable to read JSON request payload."))
    }

    pub(super) fn etag_of(seq: u64) -> String {
        format!("W/\"{}\"", change_key(seq))
    }

    /// `412` when the request names another version than the entity has.
    pub(super) fn precondition(call: &Call<'_>, seq: u64) -> Option<Out> {
        call.if_match
            .filter(|tag| *tag != FakeGraph::etag_of(seq))
            .map(|_| {
                gerr(
                    412,
                    "PreconditionFailed",
                    "The If-Match header does not match the current version.",
                )
            })
    }

    // ---- calendars

    fn calendars(&self, call: &Call<'_>) -> Out {
        let size = self
            .page
            .or_else(|| pair(&call.query, "$top").and_then(|t| t.parse().ok()))
            .unwrap_or(usize::MAX);
        let skip: usize = pair(&call.query, "$skip")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let all: Vec<Value> = self.cals.iter().map(calendar_json).collect();
        let shown: Vec<Value> = all.iter().skip(skip).take(size).cloned().collect();
        let mut body = json!({
            "@odata.context": format!("https://{GRAPH_HOST}/v1.0/$metadata#me/calendars"),
            "value": shown,
        });
        if skip.saturating_add(size) < all.len() {
            body["@odata.nextLink"] = Value::String(format!(
                "https://{GRAPH_HOST}{}?$top={size}&$skip={}",
                call.base,
                skip + size
            ));
        }
        Out::json(200, &body)
    }

    // ---- the calendar view

    fn window(call: &Call<'_>) -> Result<(i64, i64), Out> {
        let get = |name: &str| {
            let text = pair(&call.query, name).ok_or_else(|| {
                gerr(
                    400,
                    "BadRequest",
                    &format!("The parameter {name} is required for the calendarView."),
                )
            })?;
            let wall = parse_wall(text).ok_or_else(|| {
                gerr(
                    400,
                    "BadRequest",
                    &format!("The parameter {name} cannot be read."),
                )
            })?;
            wall.offset
                .map_or_else(|| zone_to_utc(wall.secs, "UTC"), |o| Some(wall.secs - o))
                .ok_or_else(|| gerr(400, "BadRequest", "The window cannot be read."))
        };
        let (start, end) = (get("startDateTime")?, get("endDateTime")?);
        if end < start {
            return Err(gerr(400, "BadRequest", "The window ends before it starts."));
        }
        Ok((start, end))
    }

    fn view_delta(&self, call: &Call<'_>, cal: &str) -> Out {
        let Some(coll) = self.events.get(cal) else {
            return not_found();
        };
        let view = match self.view(call) {
            Ok(v) => v,
            Err(out) => return out,
        };
        let given = pair(&call.query, "$skiptoken").or_else(|| pair(&call.query, "$deltatoken"));
        let first = if given.is_none() {
            match Self::window(call) {
                Ok(w) => Some(w),
                Err(out) => return out,
            }
        } else {
            None
        };
        self.delta_out(
            coll,
            &format!("ev/{cal}"),
            call,
            first,
            |id, slot, since, win| {
                if slot.gone {
                    return Some(removed_json(&view.event_id(id), "deleted"));
                }
                let (from, to) = win?;
                let e = &slot.value;
                if e.start < to && e.end > from {
                    Some(event_json(slot, &view))
                } else if since == 0 || slot.born > since {
                    None
                } else {
                    Some(removed_json(&view.event_id(id), "deleted"))
                }
            },
        )
    }

    // ---- events

    fn calendar(&self, id: &str) -> Result<&super::store::Cal, Out> {
        self.cals.iter().find(|c| c.id == id).ok_or_else(not_found)
    }

    fn find_event(&self, cal: Option<&str>, id: &str) -> Result<(String, Slot<Event>), Out> {
        let id = immutable_id(id);
        let hit = |cid: &String| {
            self.events
                .get(cid)
                .and_then(|c| c.slots.get(&id))
                .filter(|s| !s.gone)
                .map(|s| (cid.clone(), s.clone()))
        };
        match cal {
            Some(c) => {
                self.calendar(c)?;
                hit(&c.to_owned()).ok_or_else(not_found)
            }
            None => self.events.keys().find_map(hit).ok_or_else(not_found),
        }
    }

    fn event_answer(&self, status: u16, slot: &Slot<Event>, view: &View) -> Out {
        let mut out = Out::json(status, &event_json(slot, view));
        out.etag = Some(FakeGraph::etag_of(slot.seq));
        out.location = (status == 201).then(|| {
            format!(
                "https://{GRAPH_HOST}/v1.0/me/events/{}",
                view.event_id(&slot.value.id)
            )
        });
        out
    }

    fn create_event(&mut self, call: &Call<'_>, cal: &str) -> Out {
        let view = match self.view(call) {
            Ok(v) => v,
            Err(out) => return out,
        };
        match self.calendar(cal) {
            Ok(c) if !c.can_edit => return denied(),
            Ok(_) => {}
            Err(out) => return out,
        }
        let body = match self.json_body(call) {
            Ok(b) => b,
            Err(out) => return out,
        };
        let mut event = Event::new("", 0, 0);
        if let Err(out) = apply_event(&mut event, &body, true, self.title_max) {
            return out;
        }
        if let (true, Some(txn)) = (self.dedupe, &event.txn) {
            let held = self.events.get(cal).and_then(|c| {
                c.slots
                    .values()
                    .find(|s| !s.gone && s.value.txn.as_ref() == Some(txn))
            });
            if let Some(slot) = held {
                return self.event_answer(201, &slot.clone(), &view);
            }
        }
        let id = self.add_event(cal, event);
        match self.find_event(Some(cal), &id) {
            Ok((_, slot)) => self.event_answer(201, &slot, &view),
            Err(out) => out,
        }
    }

    fn event_op(&mut self, call: &Call<'_>, cal: Option<&str>, id: &str) -> Out {
        let view = match self.view(call) {
            Ok(v) => v,
            Err(out) => return out,
        };
        let (cid, slot) = match self.find_event(cal, id) {
            Ok(found) => found,
            Err(out) => return out,
        };
        if call.verb == Verb::Get {
            return self.event_answer(200, &slot, &view);
        }
        if self.calendar(&cid).is_ok_and(|c| !c.can_edit) {
            return denied();
        }
        if let Some(out) = FakeGraph::precondition(call, slot.seq) {
            return out;
        }
        match call.verb {
            Verb::Delete => {
                self.remove_event(&cid, &slot.value.id);
                Out::status(204)
            }
            Verb::Patch => {
                let body = match self.json_body(call) {
                    Ok(b) => b,
                    Err(out) => return out,
                };
                let mut event = slot.value.clone();
                if let Err(out) = apply_event(&mut event, &body, false, self.title_max) {
                    return out;
                }
                event.exception = event.series.is_some();
                self.edit_event(&cid, &slot.value.id, |e| *e = event);
                match self.find_event(Some(&cid), &slot.value.id) {
                    Ok((_, now)) => self.event_answer(200, &now, &view),
                    Err(out) => out,
                }
            }
            _ => gerr(405, "ErrorInvalidMethod", "The method is not allowed."),
        }
    }
}
