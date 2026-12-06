// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the fake CalDAV server holds: collections of objects with ETags, the change log that sync tokens point into, and the
//! check a `PUT` body must pass (a `VCALENDAR` with a supported component and a `UID`).

use std::collections::BTreeMap;

/// A component type a calendar collection holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comp {
    Event,
    Todo,
}

impl Comp {
    pub const fn name(self) -> &'static str {
        match self {
            Comp::Event => "VEVENT",
            Comp::Todo => "VTODO",
        }
    }
}

/// A `VCALENDAR` with one `VEVENT` (`DTSTART` in UTC), for tests that need an object a server accepts.
pub fn sample_event(uid: &str, summary: &str, start: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//fakedav//EN\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261119T100000Z\r\nDTSTART:{start}\r\nSUMMARY:{summary}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// A `VCALENDAR` with one `VTODO`.
pub fn sample_todo(uid: &str, summary: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//fakedav//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\nDTSTAMP:20261119T100000Z\r\nSUMMARY:{summary}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

/// An object as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub etag: String,
    pub data: String,
    pub uid: String,
}

/// A collection: a calendar (events or tasks) or a plain folder (an inbox, an outbox).
#[derive(Debug, Clone)]
pub(super) struct Coll {
    pub name: String,
    pub calendar: bool,
    pub comps: Vec<Comp>,
    pub writable: bool,
    pub objects: BTreeMap<String, Stored>,
    /// Every change in order: its number and the object's name; a name no longer in `objects` was deleted.
    log: Vec<(u64, String)>,
    seq: u64,
    epoch: u32,
}

impl Coll {
    pub fn new(name: &str, calendar: bool, comps: &[Comp]) -> Coll {
        Coll {
            name: name.to_owned(),
            calendar,
            comps: comps.to_vec(),
            writable: true,
            objects: BTreeMap::new(),
            log: Vec::new(),
            seq: 0,
            epoch: 0,
        }
    }

    pub fn put(&mut self, name: &str, stored: Stored) {
        self.objects.insert(name.to_owned(), stored);
        self.note(name);
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let had = self.objects.remove(name).is_some();
        if had {
            self.note(name);
        }
        had
    }

    fn note(&mut self, name: &str) {
        self.seq += 1;
        self.log.push((self.seq, name.to_owned()));
    }

    /// The number of the last change.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// The token for the collection as it is now.
    pub fn token(&self, id: &str) -> String {
        self.token_at(id, self.seq)
    }

    /// The token for the collection as it was after change number `seq`.
    pub fn token_at(&self, id: &str, seq: u64) -> String {
        format!("http://fakedav.invalid/sync/{id}/{}-{seq}", self.epoch)
    }

    /// Every token issued so far stops being valid: the server forgot its history.
    pub fn expire(&mut self) {
        self.epoch += 1;
    }

    /// The change number a token stands for; `None` when it is not one of this collection's current tokens.
    pub fn parse_token(&self, id: &str, token: &str) -> Option<u64> {
        let rest = token.strip_prefix("http://fakedav.invalid/sync/")?;
        let rest = rest.strip_prefix(id)?.strip_prefix('/')?;
        let (epoch, seq) = rest.split_once('-')?;
        let (epoch, seq): (u32, u64) = (epoch.parse().ok()?, seq.parse().ok()?);
        (epoch == self.epoch && seq <= self.seq).then_some(seq)
    }

    /// Whether a token is one this collection has not issued yet (the epoch is the current one, the change is ahead).
    pub fn is_future(&self, id: &str, token: &str) -> bool {
        let parsed = token
            .strip_prefix("http://fakedav.invalid/sync/")
            .and_then(|r| r.strip_prefix(id))
            .and_then(|r| r.strip_prefix('/'))
            .and_then(|r| r.split_once('-'))
            .and_then(|(e, n)| Some((e.parse::<u32>().ok()?, n.parse::<u64>().ok()?)));
        parsed.is_some_and(|(epoch, seq)| epoch == self.epoch && seq > self.seq)
    }

    /// The changes a report lists, oldest first: the change number, the name and whether the object is there. A first
    /// listing (`since` is `None`) holds the objects only.
    pub fn changes(&self, since: Option<u64>) -> Vec<(u64, String, bool)> {
        let mut last: Vec<&(u64, String)> = Vec::new();
        for entry in self
            .log
            .iter()
            .filter(|(n, _)| since.is_none_or(|s| *n > s))
        {
            last.retain(|(_, name)| *name != entry.1);
            last.push(entry);
        }
        last.into_iter()
            .map(|(n, name)| (*n, name.clone(), self.objects.contains_key(name)))
            .filter(|(_, _, alive)| since.is_some() || *alive)
            .collect()
    }

    pub fn uid_elsewhere(&self, uid: &str, name: &str) -> Option<&str> {
        self.objects
            .iter()
            .find(|(n, s)| s.uid == uid && n.as_str() != name)
            .map(|(n, _)| n.as_str())
    }
}

/// Why a `PUT` body is not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Bad {
    /// Not a `VCALENDAR` with a `UID`.
    Data,
    /// A component the collection does not hold.
    Component,
}

/// The `UID` of the object when it is a `VCALENDAR` of components the collection holds (`VTIMEZONE` always passes).
pub(super) fn check(data: &str, comps: &[Comp]) -> Result<String, Bad> {
    let unfolded = unfold(data);
    let mut lines = unfolded
        .iter()
        .map(String::as_str)
        .filter(|l| !l.is_empty());
    if !lines
        .next()
        .is_some_and(|l| l.eq_ignore_ascii_case("BEGIN:VCALENDAR"))
    {
        return Err(Bad::Data);
    }
    let mut depth = 1;
    let mut closed = false;
    let mut uid = None;
    let mut found = false;
    for line in lines {
        let upper = line.to_ascii_uppercase();
        if let Some(kind) = upper.strip_prefix("BEGIN:") {
            if depth == 1 && kind != "VTIMEZONE" {
                found = true;
                if !comps.iter().any(|c| c.name() == kind) {
                    return Err(Bad::Component);
                }
            }
            depth += 1;
        } else if upper.starts_with("END:") {
            depth -= 1;
            closed = depth == 0;
            if depth == 0 {
                break;
            }
        } else if depth == 2 && uid.is_none() {
            let (name, value) = line.split_once(':').unwrap_or((line, ""));
            if name
                .split(';')
                .next()
                .is_some_and(|n| n.eq_ignore_ascii_case("UID"))
            {
                uid = Some(value.to_owned());
            }
        }
    }
    match (closed && found, uid) {
        (true, Some(uid)) if !uid.is_empty() => Ok(uid),
        _ => Err(Bad::Data),
    }
}

/// Content lines with folded continuations joined (RFC 5545 §3.1), CR dropped.
pub(super) fn unfold(data: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in data.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        match (raw.strip_prefix([' ', '\t']), lines.last_mut()) {
            (Some(more), Some(last)) => last.push_str(more),
            _ => lines.push(raw.to_owned()),
        }
    }
    lines
}
