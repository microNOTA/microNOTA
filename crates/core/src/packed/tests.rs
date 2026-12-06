// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `Packed`: records come back as they went in, the list is the JSON array of
//! them on the wire, and a record that does not pack leaves it as it was.

use serde::{Deserialize, Serialize};

use super::{Packed, Unpackable};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Row {
    id: u32,
    title: String,
    tags: Vec<String>,
    when: Option<String>,
}

fn row(id: u32) -> Row {
    Row {
        id,
        title: format!("Straße \"{id}\"\n\t\u{1f600}"),
        tags: (0..id % 3).map(|t| format!("tag {t}")).collect(),
        when: (id % 2 == 0).then(|| "2026-11-03".to_owned()),
    }
}

fn rows(n: u32) -> Vec<Row> {
    (0..n).map(row).collect()
}

#[test]
fn records_come_back_in_order_and_whole() {
    let all = rows(50);
    let list = Packed::from_slice(&all).expect("packs");
    assert_eq!(list.len(), 50);
    assert!(!list.is_empty());
    let back: Vec<Row> = list.iter().collect::<Result<_, _>>().expect("unpacks");
    assert_eq!(back, all);
    for (at, want) in all.iter().enumerate() {
        assert_eq!(&list.get(at).expect("one"), want);
    }
}

#[test]
fn a_list_without_records_is_empty_and_reads_nothing() {
    let list: Packed<Row> = Packed::new();
    assert!(list.is_empty());
    assert_eq!(list.byte_len(), 0);
    assert_eq!(list.iter().count(), 0);
    assert_eq!(list.get(0), Err(Unpackable));
}

#[test]
fn a_place_past_the_end_is_an_error_not_a_guess() {
    let list = Packed::from_slice(&rows(3)).expect("packs");
    assert_eq!(list.get(3), Err(Unpackable));
    assert_eq!(list.get(usize::MAX), Err(Unpackable));
}

#[test]
fn the_same_records_pack_to_the_same_bytes() {
    let a = Packed::from_slice(&rows(20)).expect("packs");
    let b = Packed::from_slice(&rows(20)).expect("packs");
    assert_eq!(a, b);
    assert_eq!(a, a.clone());
    let c = Packed::from_slice(&rows(19)).expect("packs");
    assert_ne!(a, c);
}

#[test]
fn on_the_wire_it_is_the_json_array_of_its_records() {
    let all = rows(7);
    let list = Packed::from_slice(&all).expect("packs");
    let text = serde_json::to_string(&list).expect("writes");
    assert_eq!(text, serde_json::to_string(&all).expect("writes"));
    let back: Packed<Row> = serde_json::from_str(&text).expect("reads");
    assert_eq!(back, list);
    let plain: Vec<Row> = serde_json::from_str(&text).expect("reads");
    assert_eq!(plain, all);
}

#[test]
fn an_empty_array_is_an_empty_list() {
    let list: Packed<Row> = serde_json::from_str("[]").expect("reads");
    assert!(list.is_empty());
    assert_eq!(serde_json::to_string(&list).expect("writes"), "[]");
}

#[test]
fn a_record_of_the_wrong_shape_is_a_read_error() {
    assert!(serde_json::from_str::<Packed<Row>>("[{\"id\":1}]").is_err());
    assert!(serde_json::from_str::<Packed<Row>>("{}").is_err());
}

#[test]
fn a_record_that_does_not_pack_leaves_the_list_as_it_was() {
    /// Writes half of a record, then fails.
    #[derive(Deserialize)]
    struct Broken(bool);

    impl Serialize for Broken {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            use serde::ser::{Error, SerializeSeq};
            let mut seq = s.serialize_seq(None)?;
            seq.serialize_element(&1)?;
            if self.0 {
                return Err(S::Error::custom("no"));
            }
            seq.end()
        }
    }

    let mut list = Packed::new();
    list.push(&Broken(false)).expect("packs");
    let bytes = list.byte_len();
    assert_eq!(list.push(&Broken(true)), Err(Unpackable));
    assert_eq!(list.len(), 1);
    assert_eq!(list.byte_len(), bytes, "the half record is gone");
    list.push(&Broken(false)).expect("packs after");
    assert_eq!(list.len(), 2);
}

#[test]
fn debug_names_no_word_of_a_record() {
    let list = Packed::from_slice(&[row(1)]).expect("packs");
    assert_eq!(format!("{list:?}"), "Packed(1)");
}

#[test]
fn a_large_list_keeps_its_records_apart() {
    let all = rows(5_000);
    let list = Packed::from_slice(&all).expect("packs");
    assert_eq!(list.len(), 5_000);
    assert_eq!(list.get(4_999).expect("last"), all[4_999]);
    assert_eq!(list.get(0).expect("first"), all[0]);
    assert_eq!(list.get(2_500).expect("middle"), all[2_500]);
}
