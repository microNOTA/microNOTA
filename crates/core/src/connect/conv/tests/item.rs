// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Remote items, their limits and the packed batch.

use super::super::{Batcher, RemoteFields, RemoteItem, RemoteRef, RemoteReminder, When};
use crate::connect::{Reason, ID_MAX};
use crate::date::{CivilDate, Clock};
use crate::packed::Packed;
use crate::params::{K_CONN_BATCH, K_CONN_ITEM_MAX, K_CONN_LINK_MAX};
use crate::time::UnixSecs;

fn date(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).unwrap()
}

fn event(n: usize) -> RemoteItem {
    let mut link = RemoteRef::new(&format!("evt-{n}"), &format!("\"etag-{n}\""));
    link.href = Some(format!("/cal/evt-{n}.ics"));
    let fields = RemoteFields {
        list: Some("cal".to_owned()),
        title: format!("Dentist {n}"),
        notes: "Bring the \"card\", Straße 5".to_owned(),
        place: "Praxis".to_owned(),
        start: Some(When {
            date: date(2027, 3, 4),
            time: Clock::new(9, 30),
            zone: Some("Europe/Berlin".to_owned()),
        }),
        end: Some(When::day(date(2027, 3, 5))),
        priority: Some(4),
        tags: vec!["health".to_owned()],
        reminders: vec![
            RemoteReminder::Before(15),
            RemoteReminder::At(UnixSecs::new(1_800_000_000)),
        ],
        done: true,
        done_at: Some(UnixSecs::new(1_800_000_100)),
        repeats: true,
        ..RemoteFields::default()
    };
    RemoteItem {
        modified: Some(UnixSecs::new(1_799_999_000)),
        key: Some("n1e3f9a1c22t17".to_owned()),
        ..RemoteItem::new(link, fields)
    }
}

#[test]
fn a_link_needs_an_id_and_a_version_and_stays_within_its_limits() {
    assert_eq!(RemoteRef::new("a", "1").check(), Ok(()));
    assert_eq!(RemoteRef::new("", "1").check(), Err(Reason::Malformed));
    assert_eq!(RemoteRef::new("a", "").check(), Err(Reason::Malformed));
    assert_eq!(RemoteRef::new("a\nb", "1").check(), Err(Reason::Malformed));
    let mut with_href = RemoteRef::new("a", "1");
    with_href.href = Some("/x\u{7}".to_owned());
    assert_eq!(with_href.check(), Err(Reason::Malformed));

    assert_eq!(RemoteRef::new(&"i".repeat(ID_MAX), "1").check(), Ok(()));
    assert_eq!(
        RemoteRef::new(&"i".repeat(ID_MAX + 1), "1").check(),
        Err(Reason::TooLong)
    );

    let mut at = RemoteRef::new("id", "v");
    at.href = Some("h".repeat(K_CONN_LINK_MAX - 3));
    assert_eq!(at.len(), K_CONN_LINK_MAX);
    assert_eq!(at.check(), Ok(()));
    at.occ = Some("o".to_owned());
    assert_eq!(at.check(), Err(Reason::TooLong));
}

#[test]
fn an_item_over_its_text_limit_is_refused_whole() {
    let mut item = event(1);
    assert_eq!(item.check(), Ok(()));
    item.fields.notes = "n".repeat(K_CONN_ITEM_MAX);
    assert_eq!(item.check(), Err(Reason::TooLong));
    item.fields.notes.clear();
    assert_eq!(item.check(), Ok(()));
    item.link.version.clear();
    assert_eq!(item.check(), Err(Reason::Malformed));
}

#[test]
fn a_deletion_is_a_link_without_fields() {
    let gone = RemoteItem::gone(RemoteRef::new("a", "3"));
    assert!(gone.deleted);
    assert_eq!(gone.fields, RemoteFields::default());
    assert_eq!(gone.check(), Ok(()));
}

#[test]
fn debug_prints_sizes_and_never_text() {
    let text = format!("{:?}", event(7));
    for leaked in [
        "Dentist",
        "card",
        "Praxis",
        "evt-7",
        "etag-7",
        "health",
        "Berlin",
        "n1e3f9a1c22t17",
    ] {
        assert!(!text.contains(leaked), "{text}");
    }
    assert!(!format!("{:?}", RemoteRef::new("secret-id", "v")).contains("secret-id"));
}

#[test]
fn an_item_packs_and_reads_back_whole() {
    let items: Vec<_> = (0..3)
        .map(event)
        .chain([RemoteItem::gone(RemoteRef::new("d", "9"))])
        .collect();
    let packed = Packed::from_slice(&items).unwrap();
    let back: Vec<_> = packed.iter().map(Result::unwrap).collect();
    assert_eq!(back, items);
    let json = serde_json::to_string(&packed).unwrap();
    assert_eq!(
        serde_json::from_str::<Packed<RemoteItem>>(&json).unwrap(),
        packed
    );
}

#[test]
fn an_empty_field_costs_no_bytes_in_the_batch() {
    let bare = RemoteItem::new(RemoteRef::new("a", "1"), RemoteFields::default());
    let packed = Packed::from_slice(&[bare]).unwrap();
    assert!(packed.byte_len() < 80, "{} B", packed.byte_len());
}

#[test]
fn a_packed_item_with_a_date_that_does_not_exist_does_not_read() {
    for bad in [
        r#"{"link":{"id":"a","version":"1"},"fields":{"title":"t","start":{"date":"2027-02-30"}}}"#,
        r#"{"link":{"id":"a","version":"1"},"fields":{"title":"t","start":{"date":"2027-03-04","time":"24:00"}}}"#,
        r#"{"link":{"id":"a","version":"1"},"fields":{"title":"t","due":{"date":"tomorrow"}}}"#,
    ] {
        assert!(serde_json::from_str::<RemoteItem>(bad).is_err(), "{bad}");
    }
    let ok =
        r#"{"link":{"id":"a","version":"1"},"fields":{"title":"t","due":{"date":"2027-03-04"}}}"#;
    assert!(serde_json::from_str::<RemoteItem>(ok).is_ok());
}

#[test]
fn the_batcher_hands_back_a_batch_at_k_conn_batch_items() {
    let mut batcher = Batcher::new();
    assert!(batcher.is_empty());
    for n in 0..K_CONN_BATCH - 1 {
        assert!(batcher.push(&event(n)).unwrap().is_none());
    }
    assert_eq!(batcher.len(), K_CONN_BATCH - 1);
    let full = batcher.push(&event(99)).unwrap().unwrap();
    assert_eq!(full.len(), K_CONN_BATCH);
    assert!(batcher.is_empty());
    assert!(Batcher::new().finish().is_none());

    batcher.push(&event(1)).unwrap();
    batcher.push(&event(2)).unwrap();
    assert_eq!(batcher.finish().map(|b| b.len()), Some(2));
}
