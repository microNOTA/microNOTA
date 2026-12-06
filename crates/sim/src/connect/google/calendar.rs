// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Calendar API of the fake: `calendarList`, `events.list` (window, `updatedMin`, `showDeleted`, `singleEvents`, sync tokens,
//! pages), `events.insert` with a client id (`409` for an id held, a cancelled event's included), `events.get`, `patch` and
//! `delete` (`If-Match` on the etag, `410` for a cancelled event, `403` for a calendar the user cannot write).

use nota_core::connect::conv::Verb;
use serde_json::{json, Value};

use super::json::{apply_event, calendar_json, etag, event_json};
use super::page::{fingerprint, page};
use super::store::{Cal, Event, Role, Slot};
use super::wire::{hex, pair, unhex, zone_known};
use super::{flag, gerr, instant, invalid, not_found, Call, FakeGoogle, Out};

/// How a list is ordered.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Start,
    Updated,
}

fn forbidden() -> Out {
    gerr(
        403,
        "forbidden",
        "You need to have writer access to this calendar.",
    )
}

/// The sync token: the calendar, the change counter it was made at and whether singleEvents was on.
fn sync_token(cal: &str, seq: u64, single: bool) -> String {
    hex(&format!("s|{cal}|{seq}|{single}"))
}

fn parse_sync(token: &str) -> Option<(String, u64, bool)> {
    let text = unhex(token)?;
    let parts: Vec<&str> = text.split('|').collect();
    let ["s", cal, seq, single] = parts[..] else {
        return None;
    };
    Some((cal.to_owned(), seq.parse().ok()?, single.parse().ok()?))
}

impl FakeGoogle {
    // ---- calendarList

    pub(super) fn calendar_list(&self, call: &Call<'_>) -> Out {
        if call.verb != Verb::Get {
            return FakeGoogle::method_not_allowed();
        }
        match self.try_calendar_list(call) {
            Ok(out) | Err(out) => out,
        }
    }

    fn try_calendar_list(&self, call: &Call<'_>) -> Result<Out, Out> {
        let names = [
            "minAccessRole",
            "maxResults",
            "pageToken",
            "showDeleted",
            "showHidden",
        ];
        FakeGoogle::only(call, &names)?;
        let size = self.page_size(call, 100, 250)?;
        let deleted = flag(call, "showDeleted", false)?;
        let hidden = flag(call, "showHidden", false)?;
        let min = match pair(&call.query, "minAccessRole") {
            None => None,
            Some(text) => {
                Some(Role::parse(text).ok_or_else(|| invalid("Invalid value for: minAccessRole"))?)
            }
        };
        let items: Vec<(String, Value)> = self
            .cals
            .iter()
            .enumerate()
            .filter(|(_, c)| (deleted || !c.deleted) && (hidden || !c.hidden))
            .filter(|(_, c)| min.is_none_or(|m| c.role >= m))
            .map(|(i, c)| (format!("{i:08}"), calendar_json(c)))
            .collect();
        let print = fingerprint(&call.segs.join("/"), &call.query);
        let (items, next) = page(items, pair(&call.query, "pageToken"), print, size, 0)?;
        let mut body = json!({
            "kind": "calendar#calendarList",
            "etag": "\"p33c4mnd0hi\"",
            "items": items,
        });
        if let Some(next) = next {
            body["nextPageToken"] = Value::String(next);
        }
        Ok(Out::json(200, &body))
    }

    pub(super) fn calendar_entry(&self, call: &Call<'_>, id: &str) -> Out {
        if call.verb != Verb::Get {
            return FakeGoogle::method_not_allowed();
        }
        match self.cal(id) {
            Some(c) => Out::json(200, &calendar_json(c)),
            None => not_found(),
        }
    }

    // ---- events

    pub(super) fn events_op(&mut self, call: &Call<'_>, cal: &str) -> Out {
        let Some(found) = self.cal(cal).cloned() else {
            return not_found();
        };
        match call.verb {
            Verb::Get => self.events_list(call, &found),
            Verb::Post => self.event_insert(call, &found),
            _ => FakeGoogle::method_not_allowed(),
        }
    }

    fn events_list(&self, call: &Call<'_>, cal: &Cal) -> Out {
        match self.try_events_list(call, cal) {
            Ok(out) | Err(out) => out,
        }
    }

    fn try_events_list(&self, call: &Call<'_>, cal: &Cal) -> Result<Out, Out> {
        const NAMES: [&str; 10] = [
            "maxResults",
            "pageToken",
            "showDeleted",
            "singleEvents",
            "timeMin",
            "timeMax",
            "timeZone",
            "updatedMin",
            "orderBy",
            "syncToken",
        ];
        FakeGoogle::only(call, &NAMES)?;
        let q = &call.query;
        let sync = pair(q, "syncToken");
        if sync.is_some() {
            for name in ["timeMin", "timeMax", "updatedMin", "orderBy"] {
                if pair(q, name).is_some() {
                    return Err(invalid(&format!(
                        "The syncToken cannot be combined with {name}."
                    )));
                }
            }
        }
        let single = flag(call, "singleEvents", false)?;
        let show_deleted = flag(call, "showDeleted", false)?;
        let (time_min, time_max) = (instant(call, "timeMin")?, instant(call, "timeMax")?);
        let updated_min = instant(call, "updatedMin")?;
        if let (Some(a), Some(b)) = (time_min, time_max) {
            if b <= a {
                return Err(gerr(
                    400,
                    "timeRangeEmpty",
                    "The specified time range is empty.",
                ));
            }
        }
        if let (Some(min), Some(floor)) = (updated_min, self.updated_floor) {
            if min * 1_000 < floor {
                return Err(gerr(
                    410,
                    "updatedMinTooLongAgo",
                    "The requested minimum modification time lies too far in the past.",
                ));
            }
        }
        let order = match pair(q, "orderBy") {
            None => Order::Start,
            Some("startTime") if single => Order::Start,
            Some("startTime") => {
                return Err(invalid(
                    "The requested ordering is not available for the particular query.",
                ))
            }
            Some("updated") => Order::Updated,
            Some(_) => return Err(invalid("Invalid value for: orderBy")),
        };
        let zone = pair(q, "timeZone");
        if zone.is_some_and(|z| !zone_known(z)) {
            return Err(invalid("Invalid value for: timeZone"));
        }
        let size = self.page_size(call, 250, 2_500)?;
        let store = self.events.get(&cal.id).ok_or_else(not_found)?;
        if !single && store.slots.values().any(|s| s.value.series.is_some()) {
            return Err(invalid(
                "The fake lists a calendar's series only with singleEvents=true.",
            ));
        }
        let since = match sync {
            None => None,
            Some(token) => {
                let (_, seq, was_single) = parse_sync(token)
                    .filter(|(c, ..)| *c == cal.id)
                    .ok_or_else(|| invalid("Invalid sync token."))?;
                if seq < store.floor || was_single != single {
                    return Err(gerr(
                        410,
                        "fullSyncRequired",
                        "Sync token is no longer valid, a full sync is required.",
                    ));
                }
                Some(seq)
            }
        };
        let kept = |s: &&Slot<Event>| match since {
            Some(since) => s.seq > since,
            None => {
                let (start, end) = s.value.span(&cal.zone);
                (!s.gone || show_deleted || updated_min.is_some())
                    && time_min.is_none_or(|min| end > min)
                    && time_max.is_none_or(|max| start < max)
                    && updated_min.is_none_or(|min| s.value.updated >= min * 1_000)
            }
        };
        let items: Vec<(String, Value)> = store
            .slots
            .values()
            .filter(kept)
            .map(|s| {
                let key = match (since, order) {
                    (Some(_), _) => format!("{:020}", s.seq),
                    (None, Order::Updated) => format!("{:020}|{}", s.value.updated, s.value.id),
                    (None, Order::Start) => {
                        let at = s.value.span(&cal.zone).0 + 1_000_000_000_000;
                        format!("{at:020}|{}", s.value.id)
                    }
                };
                (key, event_json(s, cal, zone))
            })
            .collect();
        let print = fingerprint(&call.segs.join("/"), &call.query);
        let (items, next) = page(items, pair(q, "pageToken"), print, size, self.empty_pages)?;
        let mut body = json!({
            "kind": "calendar#events",
            "etag": format!("\"{}\"", self.now),
            "summary": cal.summary,
            "updated": super::wire::stamp_ms(self.now),
            "timeZone": cal.zone,
            "accessRole": cal.role.name(),
            "defaultReminders": [{"method": "popup", "minutes": 10}],
            "items": items,
        });
        match next {
            Some(next) => body["nextPageToken"] = Value::String(next),
            None => {
                let plain = time_min.is_none() && time_max.is_none() && updated_min.is_none();
                if plain && pair(q, "orderBy").is_none() {
                    body["nextSyncToken"] = Value::String(sync_token(&cal.id, self.seq, single));
                }
            }
        }
        Ok(Out::json(200, &body))
    }

    fn event_out(&self, slot: &Slot<Event>, cal: &Cal, zone: Option<&str>) -> Out {
        let mut out = Out::json(200, &event_json(slot, cal, zone));
        out.etag = Some(etag(slot.seq, slot.value.updated));
        out
    }

    fn event_insert(&mut self, call: &Call<'_>, cal: &Cal) -> Out {
        const NAMES: [&str; 5] = [
            "sendUpdates",
            "sendNotifications",
            "supportsAttachments",
            "conferenceDataVersion",
            "maxAttendees",
        ];
        if let Err(out) = FakeGoogle::only(call, &NAMES) {
            return out;
        }
        if cal.role < Role::Writer {
            return forbidden();
        }
        let body = match self.json_body(call) {
            Ok(b) => b,
            Err(out) => return out,
        };
        let mut event = Event::new("", 0, 0);
        if let Err(out) = apply_event(&mut event, &body, true, &cal.zone) {
            return out;
        }
        let held = self
            .events
            .get(&cal.id)
            .is_some_and(|e| e.slots.contains_key(&event.id));
        if !event.id.is_empty() && held {
            return gerr(409, "duplicate", "The requested identifier already exists.");
        }
        let id = self.add_event(&cal.id, event);
        match self.events.get(&cal.id).and_then(|e| e.slots.get(&id)) {
            Some(slot) => self.event_out(slot, cal, None),
            None => not_found(),
        }
    }

    pub(super) fn event_op(&mut self, call: &Call<'_>, cal: &str, id: &str) -> Out {
        const NAMES: [&str; 7] = [
            "sendUpdates",
            "sendNotifications",
            "supportsAttachments",
            "conferenceDataVersion",
            "maxAttendees",
            "timeZone",
            "alwaysIncludeEmail",
        ];
        if let Err(out) = FakeGoogle::only(call, &NAMES) {
            return out;
        }
        let Some(cal) = self.cal(cal).cloned() else {
            return not_found();
        };
        let Some(slot) = self
            .events
            .get(&cal.id)
            .and_then(|e| e.slots.get(id))
            .cloned()
        else {
            return not_found();
        };
        let current = etag(slot.seq, slot.value.updated);
        match call.verb {
            Verb::Get => {
                let zone = pair(&call.query, "timeZone");
                self.event_out(&slot, &cal, zone)
            }
            Verb::Patch | Verb::Delete => {
                if cal.role < Role::Writer {
                    return forbidden();
                }
                if slot.gone {
                    return gerr(410, "deleted", "Resource has been deleted");
                }
                if let Some(out) = FakeGoogle::precondition(call, &current) {
                    return out;
                }
                if call.verb == Verb::Delete {
                    self.remove_event(&cal.id, id);
                    return Out::status(204);
                }
                self.event_patch(call, &cal, &slot, id)
            }
            _ => FakeGoogle::method_not_allowed(),
        }
    }

    fn event_patch(&mut self, call: &Call<'_>, cal: &Cal, slot: &Slot<Event>, id: &str) -> Out {
        let body = match self.json_body(call) {
            Ok(b) => b,
            Err(out) => return out,
        };
        let mut event = slot.value.clone();
        if let Err(out) = apply_event(&mut event, &body, false, &cal.zone) {
            return out;
        }
        self.edit_event(&cal.id, id, |e| *e = event);
        match self.events.get(&cal.id).and_then(|e| e.slots.get(id)) {
            Some(now) => self.event_out(now, cal, None),
            None => not_found(),
        }
    }
}
