// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Google's paging for the fake: `maxResults`, `nextPageToken` and `pageToken`. A token holds the sort key of the last item given
//! (so an item added or removed between two pages moves nothing), a fingerprint of the query (a token of another query is
//! refused) and how many empty pages are still owed (Google may answer a page with no items and a token).

use super::wire::{fnv, hex, unhex};
use super::{invalid, Out};

/// Where a page continues.
struct Cursor {
    after: Option<String>,
    empties: u32,
    fingerprint: u64,
}

impl Cursor {
    fn text(&self) -> String {
        hex(&format!(
            "{}|{}|{}",
            self.fingerprint,
            self.empties,
            self.after.as_deref().unwrap_or("-")
        ))
    }

    fn parse(token: &str) -> Option<Cursor> {
        let text = unhex(token)?;
        let mut parts = text.splitn(3, '|');
        let fingerprint = parts.next()?.parse().ok()?;
        let empties = parts.next()?.parse().ok()?;
        let after = parts.next().filter(|a| *a != "-").map(str::to_owned);
        Some(Cursor {
            after,
            empties,
            fingerprint,
        })
    }
}

/// A fingerprint of a query: its path and pairs, without the paging ones.
pub(super) fn fingerprint(path: &str, query: &[(String, String)]) -> u64 {
    let mut parts: Vec<String> = query
        .iter()
        .filter(|(k, _)| k != "pageToken" && k != "maxResults")
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    parts.sort();
    fnv(&format!("{path}?{}", parts.join("&")))
}

/// One page of `items` (already filtered; they are ordered by their key here): at most `size` items after the token's position, and the
/// token of the next page when items remain. A first request answers `empties` empty pages first.
pub(super) fn page<T>(
    items: Vec<(String, T)>,
    token: Option<&str>,
    fingerprint: u64,
    size: usize,
    empties: u32,
) -> Result<(Vec<T>, Option<String>), Out> {
    let bad = || invalid("Invalid value for: pageToken.");
    let cursor = match token {
        None => Cursor {
            after: None,
            empties,
            fingerprint,
        },
        Some(text) => Cursor::parse(text)
            .filter(|c| c.fingerprint == fingerprint)
            .ok_or_else(bad)?,
    };
    if cursor.empties > 0 {
        let next = Cursor {
            empties: cursor.empties - 1,
            ..cursor
        };
        return Ok((Vec::new(), Some(next.text())));
    }
    let mut rest: Vec<(String, T)> = items
        .into_iter()
        .filter(|(key, _)| cursor.after.as_ref().is_none_or(|a| key > a))
        .collect();
    rest.sort_by(|a, b| a.0.cmp(&b.0));
    let more = rest.len() > size;
    rest.truncate(size);
    let next = match (more, rest.last()) {
        (true, Some((key, _))) => Some(
            Cursor {
                after: Some(key.clone()),
                empties: 0,
                fingerprint,
            }
            .text(),
        ),
        _ => None,
    };
    Ok((rest.into_iter().map(|(_, v)| v).collect(), next))
}
