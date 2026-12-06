// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An item as the other side holds it, before the device's rules touch it:
//! [`RemoteItem`] with its [`RemoteRef`] and [`RemoteFields`], and
//! [`Batch`], the `Packed` list of at most `K_CONN_BATCH` of them that goes from `tx` to the App (no `String`
//! per field in the small heap).
//!
//! The fields are what the three kinds share, already in the device's terms (priority 0 to 5, a date and a time of day with
//! the zone the other side named, a reminder before or at). Attendees are not here: they are never read.
//! `Debug` prints sizes only; a title, a place or an id never reaches a log through it.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::super::{Reason, ID_MAX};
use crate::date::{CivilDate, Clock};
use crate::packed::{Packed, Unpackable};
use crate::params::{K_CONN_BATCH, K_CONN_ITEM_MAX, K_CONN_LINK_MAX};
use crate::time::UnixSecs;

/// The other side's name for an item (what a link holds of it): `id`, `v` (`ETag`, `changeKey`, `updated`),
/// the CalDAV `href` and the occurrence id `o` of a series instance.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRef {
    pub id: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occ: Option<String>,
}

impl RemoteRef {
    pub fn new(id: &str, version: &str) -> RemoteRef {
        RemoteRef {
            id: id.to_owned(),
            version: version.to_owned(),
            href: None,
            occ: None,
        }
    }

    /// The link's text: the four parts together (`K_CONN_LINK_MAX`).
    pub fn len(&self) -> usize {
        self.id.len()
            + self.version.len()
            + self.href.as_deref().map_or(0, str::len)
            + self.occ.as_deref().map_or(0, str::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the item can be linked: an id and a version (an empty one would read as "unchanged"), no control
    /// character, the id within `ID_MAX`, all together within `K_CONN_LINK_MAX`.
    pub fn check(&self) -> Result<(), Reason> {
        let parts = [
            Some(self.id.as_str()),
            Some(self.version.as_str()),
            self.href.as_deref(),
            self.occ.as_deref(),
        ];
        if self.id.is_empty()
            || self.version.is_empty()
            || parts
                .iter()
                .flatten()
                .any(|p| p.chars().any(char::is_control))
        {
            return Err(Reason::Malformed);
        }
        if self.id.len() > ID_MAX || self.len() > K_CONN_LINK_MAX {
            return Err(Reason::TooLong);
        }
        Ok(())
    }
}

impl fmt::Debug for RemoteRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RemoteRef({} B)", self.len())
    }
}

/// A date, with a time of day unless it is a whole day, and the zone the other side gave it in (`None`: floating, the
/// device's own). For a whole-day event's `end` the date is the exclusive one, as all three providers state it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "WhenRow", into = "WhenRow")]
pub struct When {
    pub date: CivilDate,
    pub time: Option<Clock>,
    pub zone: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct WhenRow {
    date: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    zone: Option<String>,
}

impl From<When> for WhenRow {
    fn from(w: When) -> WhenRow {
        WhenRow {
            date: w.date.to_string(),
            time: w.time.map(|t| t.to_string()),
            zone: w.zone,
        }
    }
}

impl TryFrom<WhenRow> for When {
    type Error = &'static str;

    fn try_from(row: WhenRow) -> Result<When, &'static str> {
        let time = match row.time.as_deref() {
            None => None,
            Some(text) => Some(Clock::parse(text).ok_or("not a time")?),
        };
        Ok(When {
            date: CivilDate::parse(&row.date).ok_or("not a date")?,
            time,
            zone: row.zone,
        })
    }
}

impl When {
    pub fn day(date: CivilDate) -> When {
        When {
            date,
            time: None,
            zone: None,
        }
    }

    fn text_len(&self) -> usize {
        self.zone.as_deref().map_or(0, str::len)
    }
}

/// A reminder of the other side (marked `o` on the device).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteReminder {
    /// This many minutes before the start (or the due time).
    Before(u32),
    /// At this moment.
    At(#[serde(with = "secs")] UnixSecs),
}

mod secs {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::time::UnixSecs;

    pub fn serialize<S: Serializer>(t: &UnixSecs, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_i64(t.get())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<UnixSecs, D::Error> {
        i64::deserialize(d).map(UnixSecs::new)
    }

    pub mod opt {
        use serde::{Deserialize, Deserializer, Serializer};

        use crate::time::UnixSecs;

        pub fn serialize<S: Serializer>(t: &Option<UnixSecs>, s: S) -> Result<S::Ok, S::Error> {
            match t {
                Some(t) => s.serialize_i64(t.get()),
                None => s.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<UnixSecs>, D::Error> {
            Ok(Option::<i64>::deserialize(d)?.map(UnixSecs::new))
        }
    }
}

/// What the three providers share of an event or a task. An empty text and `None` mean "the other side has
/// none"; the keep rule decides what a missing field does to the device's value.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFields {
    /// The id of the calendar or list it belongs to (Graph and Google read each list on its own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    pub title: String,
    /// `DESCRIPTION`, `body`, `description` / `notes`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    /// `LOCATION`, `location.displayName`, `location` (events).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub place: String,
    /// Events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<When>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<When>,
    /// Tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<When>,
    /// The device's scale, 0 to 5, after the kind's mapping back (`None`: the other side has no priority).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reminders: Vec<RemoteReminder>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "secs::opt")]
    pub done_at: Option<UnixSecs>,
    /// The other side holds a series and this is its current instance (it reads as that task).
    #[serde(default, skip_serializing_if = "is_false")]
    pub repeats: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl RemoteFields {
    /// The bytes of text the item holds, for `K_CONN_ITEM_MAX`.
    pub fn text_len(&self) -> usize {
        let when = |w: &Option<When>| w.as_ref().map_or(0, When::text_len);
        self.list.as_deref().map_or(0, str::len)
            + self.title.len()
            + self.notes.len()
            + self.place.len()
            + when(&self.start)
            + when(&self.end)
            + when(&self.due)
            + self.tags.iter().map(String::len).sum::<usize>()
    }
}

impl fmt::Debug for RemoteFields {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RemoteFields({} B)", self.text_len())
    }
}

/// One item read from the other side.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteItem {
    pub link: RemoteRef,
    /// When the other side says it changed (`LAST-MODIFIED`, `lastModifiedDateTime`, `updated`); `None` if it does not.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "secs::opt")]
    pub modified: Option<UnixSecs>,
    /// The other side deleted it (a tombstone of a delta, `status: cancelled`, a `404` in a multiget); `fields` are empty.
    #[serde(default, skip_serializing_if = "is_false")]
    pub deleted: bool,
    /// The create key of this device and epoch the item carries: a read that meets it links instead of importing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub fields: RemoteFields,
}

impl RemoteItem {
    pub fn new(link: RemoteRef, fields: RemoteFields) -> RemoteItem {
        RemoteItem {
            link,
            modified: None,
            deleted: false,
            key: None,
            fields,
        }
    }

    /// A deletion: the link alone.
    pub fn gone(link: RemoteRef) -> RemoteItem {
        RemoteItem {
            deleted: true,
            ..RemoteItem::new(link, RemoteFields::default())
        }
    }

    /// Whether the item is within the limits that need no device rule: a usable link and text within `K_CONN_ITEM_MAX`.
    /// An item that fails is that item's refusal and the read goes on.
    pub fn check(&self) -> Result<(), Reason> {
        self.link.check()?;
        if self.fields.text_len() + self.key.as_deref().map_or(0, str::len) > K_CONN_ITEM_MAX {
            return Err(Reason::TooLong);
        }
        Ok(())
    }
}

impl fmt::Debug for RemoteItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "RemoteItem({:?}, {:?}{})",
            self.link,
            self.fields,
            if self.deleted { ", deleted" } else { "" }
        )
    }
}

/// At most `K_CONN_BATCH` items, packed as JSON text in two large blocks.
pub type Batch = Packed<RemoteItem>;

/// Fills a [`Batch`]: `push` hands back the full batch when the `K_CONN_BATCH`-th item went in, `finish` the rest.
#[derive(Default)]
pub struct Batcher {
    batch: Batch,
}

impl Batcher {
    pub fn new() -> Batcher {
        Batcher::default()
    }

    pub fn push(&mut self, item: &RemoteItem) -> Result<Option<Batch>, Unpackable> {
        self.batch.push(item)?;
        Ok((self.batch.len() >= K_CONN_BATCH).then(|| std::mem::take(&mut self.batch)))
    }

    pub fn len(&self) -> usize {
        self.batch.len()
    }

    pub fn is_empty(&self) -> bool {
        self.batch.is_empty()
    }

    /// The items waiting, if any.
    pub fn finish(self) -> Option<Batch> {
        (!self.batch.is_empty()).then_some(self.batch)
    }
}

/// An item the conversation could not use, for `ConnState::refuse` (`id` is the remote id or the href, at most `ID_MAX`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub id: String,
    pub reason: Reason,
}
