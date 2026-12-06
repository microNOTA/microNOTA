// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Graph's delta query for the fake: the first request lists everything (events in a window, lists, tasks of a list) in pages
//! with `@odata.nextLink`, the last page carries `@odata.deltaLink`, and a request on a delta link lists what changed since, with
//! `@removed` for what went. Links are opaque (a hex text with the counter, the page and the window, padded on request); a link
//! older than the collection's floor is `410 syncStateNotFound`, one of another collection or that is none of ours is `400`.

use serde_json::{json, Value};

use super::api::Call;
use super::store::{Coll, Slot};
use super::wire::{hex, pair, unhex};
use super::{gerr, FakeGraph, Out, GRAPH_HOST};

/// Where a link continues.
pub(super) struct Cursor {
    pub born: u64,
    pub since: u64,
    pub upto: u64,
    pub offset: usize,
    pub coll: String,
    pub win: Option<(i64, i64)>,
    /// The first request asked for `$expand=linkedResources`: Graph encodes every query option into the links.
    pub expand: bool,
}

impl Cursor {
    fn text(&self, kind: char, pad: usize) -> String {
        let win = self
            .win
            .map_or_else(|| "-|-".to_owned(), |(a, b)| format!("{a}|{b}"));
        let mut t = hex(&format!(
            "{kind}|{}|{}|{}|{}|{}|{win}|{}",
            self.born,
            self.since,
            self.upto,
            self.offset,
            self.coll,
            u8::from(self.expand)
        ));
        while t.len() < pad {
            t.push('z');
        }
        t
    }

    fn parse(token: &str) -> Option<(char, Cursor)> {
        let text = unhex(token)?;
        let parts: Vec<&str> = text.split('|').collect();
        let [kind, born, since, upto, offset, coll, a, b, expand] = parts[..] else {
            return None;
        };
        let win = match (a.parse().ok(), b.parse().ok()) {
            (Some(a), Some(b)) => Some((a, b)),
            _ => None,
        };
        Some((
            kind.chars().next()?,
            Cursor {
                born: born.parse().ok()?,
                since: since.parse().ok()?,
                upto: upto.parse().ok()?,
                offset: offset.parse().ok()?,
                coll: coll.to_owned(),
                win,
                expand: expand == "1",
            },
        ))
    }
}

/// Whether a request asks for the linked resources: in its query, or in the link it was made from.
pub(super) fn expands(call: &Call<'_>) -> bool {
    let asked = pair(&call.query, "$expand").is_some_and(|e| e.contains("linkedResources"));
    let given = pair(&call.query, "$skiptoken").or_else(|| pair(&call.query, "$deltatoken"));
    asked || given.and_then(Cursor::parse).is_some_and(|(_, c)| c.expand)
}

impl FakeGraph {
    fn link(&self, base: &str, kind: char, cursor: &Cursor) -> String {
        let key = if kind == 'p' {
            "$skiptoken"
        } else {
            "$deltatoken"
        };
        format!(
            "https://{GRAPH_HOST}{base}?{key}={}",
            cursor.text(kind, self.link_pad),
        )
    }

    /// One page of a delta query over `coll` (named `name`, which a link of another collection must not match). `first_win` is the
    /// window of a first request; `render` makes the JSON of an entry (given the counter the link was made at, 0 for a first request) or
    /// `None` to leave it out. An entry made and deleted after the link is not told.
    pub(super) fn delta_out<T>(
        &self,
        coll: &Coll<T>,
        name: &str,
        call: &Call<'_>,
        first_win: Option<(i64, i64)>,
        render: impl Fn(&str, &Slot<T>, u64, Option<(i64, i64)>) -> Option<Value>,
    ) -> Out {
        let given = pair(&call.query, "$skiptoken").or_else(|| pair(&call.query, "$deltatoken"));
        let (since, upto, offset, win) = match given {
            None => (0, self.seq, 0, first_win),
            Some(token) => {
                let Some((kind, c)) = Cursor::parse(token) else {
                    return gerr(400, "BadRequest", "The delta link is not valid.");
                };
                if c.coll != name {
                    return gerr(
                        400,
                        "BadRequest",
                        "The delta link belongs to another resource.",
                    );
                }
                if c.born < coll.floor {
                    return gerr(
                        410,
                        "syncStateNotFound",
                        "The sync state generation is not found. Reset your sync state and retry.",
                    );
                }
                if kind == 'p' {
                    (c.since, c.upto, c.offset, c.win)
                } else {
                    (c.since, self.seq, 0, c.win)
                }
            }
        };
        let first = since == 0;
        let mut found: Vec<(&String, &Slot<T>)> = coll
            .slots
            .iter()
            .filter(|(_, s)| {
                s.seq > since && s.seq <= upto && !(s.gone && (first || s.born > since))
            })
            .collect();
        found.sort_by_key(|(id, s)| (s.seq, (*id).clone()));
        let size = self.page_size(call);
        let mut values = Vec::new();
        let mut used = 0;
        for (id, slot) in found.iter().skip(offset) {
            if values.len() >= size {
                break;
            }
            used += 1;
            if let Some(v) = render(id, slot, since, win) {
                values.push(v);
            }
        }
        let more = offset + used < found.len();
        let mut body = json!({
            "@odata.context": format!("https://{GRAPH_HOST}/v1.0/$metadata#Collection"),
            "value": values,
        });
        let expand = expands(call);
        let cursor = |offset| Cursor {
            born: upto,
            since: if more { since } else { upto },
            upto,
            offset,
            coll: name.to_owned(),
            win,
            expand,
        };
        if more {
            body["@odata.nextLink"] =
                Value::String(self.link(&call.base, 'p', &cursor(offset + used)));
        } else {
            body["@odata.deltaLink"] = Value::String(self.link(&call.base, 'd', &cursor(0)));
        }
        Out::json(200, &body)
    }
}
