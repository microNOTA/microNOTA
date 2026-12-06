// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A draft as an outbox line: the line holds the event as JSON, no
//! id (the body builder writes `<epoch>-<n>`), and a transcript as a reference the builder fills
//! from the `.TXT`.
//!
//! `entry(draft, src)` makes an outbox line; `data.text` is the reference `{"$text":memo,"len":n}`.

use super::Draft;
use crate::outlet::line::{Entry, Src};
use crate::outlet::wire::Data;

/// The line for `draft`, from the journal record or the memo fact it comes from (`src`). `None`
/// only when the event cannot be written as JSON, which no derived event does.
///
/// When the draft names a memo whose words go out (`fill_text`), `data.text` is the reference
/// `{"$text":<memo>,"len":<bytes>}`; otherwise the event has no `text` at all.
pub fn entry(draft: Draft, src: Src) -> Option<Entry> {
    let Draft {
        at,
        fill_text,
        event,
        ..
    } = draft;
    let memo = match &event.data {
        Data::Memo(record) => Some(record.id),
        _ => None,
    };
    let mut value = serde_json::to_value(&event).ok()?;
    if let (Some(memo), Data::Memo(record)) = (fill_text, &event.data) {
        let reference = serde_json::json!({ "$text": memo, "len": record.text_len });
        value
            .get_mut("data")?
            .as_object_mut()?
            .insert("text".into(), reference);
    }
    let json = serde_json::to_string(&value).ok()?;
    Some(Entry::event(event.kind, src, at, memo, json))
}
