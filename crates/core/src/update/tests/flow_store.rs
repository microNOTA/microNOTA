// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `upd.*` encodings and their typed accessors (the port's API and the platform use):
//! names and kinds, round trips through a key-value store, the caps, and what a damaged value reads as.

use super::flow::{at, v, Mem, T0};
use crate::params::{UpdateChannel, P_UPD_CHANNEL};
use crate::update::flow::store::{
    channel_code, channel_of, BadFiles, FailedList, Key, Kind, Kv, LookFailure, LookStatus,
    StoredOffer, UpdState, Value, Write, MAX_BAD_FILES, MAX_FAILED,
};

fn full_state() -> UpdState {
    UpdState {
        look: at(T0),
        result: Some(LookStatus::Failed(LookFailure::BadAnswer)),
        channel: UpdateChannel::Preview,
        data_gen: 3,
        failed: FailedList::default().with(v("0.2.0")).with(v("0.3.0-rc.1")),
        offer: Some(StoredOffer {
            version: v("0.4.0"),
            published: at(T0 - 1000),
            notes_url: Some("https://github.com/microNOTA/microNOTA/releases/tag/v0.4.0".into()),
        }),
        bad_files: BadFiles::default().with([7; 32]).with([9; 32]),
    }
}

#[test]
fn the_keys_are_the_plans_and_fit_the_nvs() {
    let names: Vec<&str> = Key::ALL.iter().map(|k| k.name()).collect();
    assert_eq!(
        names,
        [
            "upd.look",
            "upd.res",
            "upd.chan",
            "upd.gen",
            "upd.fail",
            "upd.offer",
            "upd.bad"
        ]
    );
    for key in Key::ALL {
        assert!(key.name().len() <= 15, "{}", key.name());
    }
    assert_eq!(Key::Look.kind(), Kind::U32);
    assert_eq!(Key::Chan.kind(), Kind::U8);
    assert_eq!(Key::Fail.kind(), Kind::Blob);
    assert_eq!(Key::Offer.kind(), Kind::Str);
}

#[test]
fn every_write_stores_the_kind_of_its_key() {
    let state = full_state();
    let writes = [
        Write::Look(state.look),
        Write::Result(LookStatus::Answered),
        Write::Chan(state.channel),
        Write::Gen(2),
        Write::Fail(state.failed.clone()),
        Write::Offer(state.offer.clone()),
        Write::Bad(state.bad_files.clone()),
    ];
    for write in writes {
        let kind = match write.value().expect("a value") {
            Value::U8(_) => Kind::U8,
            Value::U32(_) => Kind::U32,
            Value::Blob(_) => Kind::Blob,
            Value::Str(_) => Kind::Str,
        };
        assert_eq!(kind, write.key().kind(), "{:?}", write.key());
    }
    assert_eq!(Write::Offer(None).value(), None, "no offer erases the key");
}

#[test]
fn a_state_comes_back_from_the_store_as_it_went_in() {
    let mut kv = Mem::default();
    let mut state = UpdState::default();
    let full = full_state();
    for write in [
        Write::Look(full.look),
        Write::Result(full.result.expect("result")),
        Write::Chan(full.channel),
        Write::Gen(full.data_gen),
        Write::Fail(full.failed.clone()),
        Write::Offer(full.offer.clone()),
        Write::Bad(full.bad_files.clone()),
    ] {
        state.commit(write, &mut kv).expect("stored");
    }
    assert_eq!(state, full);
    assert_eq!(UpdState::load(&mut kv), full);
}

#[test]
fn an_empty_store_is_the_default_and_a_cleared_offer_is_erased() {
    let mut kv = Mem::default();
    assert_eq!(UpdState::load(&mut kv), UpdState::default());
    assert_eq!(UpdState::default().channel, P_UPD_CHANNEL);
    let mut state = full_state();
    state
        .commit(Write::Offer(state.offer.clone()), &mut kv)
        .expect("stored");
    assert!(kv.map.contains_key("upd.offer"));
    state.commit(Write::Offer(None), &mut kv).expect("erased");
    assert!(!kv.map.contains_key("upd.offer"));
}

#[test]
fn a_failed_write_is_reported_and_the_memory_still_follows() {
    let mut kv = Mem {
        fail_writes: true,
        ..Mem::default()
    };
    let mut state = UpdState::default();
    assert!(state.commit(Write::Gen(5), &mut kv).is_err());
    assert_eq!(state.data_gen, 5, "the boot goes on with what it knows");
}

#[test]
fn a_value_of_the_wrong_kind_or_damaged_reads_as_the_default() {
    let mut kv = Mem::default();
    kv.map.insert("upd.look", Value::U8(9));
    kv.map.insert("upd.res", Value::U8(77));
    kv.map.insert("upd.chan", Value::U8(200));
    kv.map.insert("upd.gen", Value::Str("x".into()));
    kv.map.insert("upd.fail", Value::U32(1));
    kv.map
        .insert("upd.offer", Value::Str("not a version|x|y".into()));
    kv.map.insert("upd.bad", Value::Blob(vec![1; 31]));
    assert_eq!(UpdState::load(&mut kv), UpdState::default());
}

#[test]
fn the_channel_codes_round_trip_and_an_unknown_one_is_the_default() {
    for channel in [UpdateChannel::Stable, UpdateChannel::Preview] {
        assert_eq!(channel_of(channel_code(channel)), channel);
    }
    assert_eq!(channel_of(2), P_UPD_CHANNEL);
}

#[test]
fn the_failed_list_keeps_eight_the_newest_and_a_repeat_moves_to_the_end() {
    let mut list = FailedList::default();
    for minor in 0..12 {
        list = list.with(v(&format!("0.{minor}.0")));
    }
    assert_eq!(list.versions().len(), MAX_FAILED);
    assert_eq!(list.versions()[0], v("0.4.0"));
    assert!(!list.contains(&v("0.3.0")));
    let again = list.with(v("0.4.0"));
    assert_eq!(again.versions().len(), MAX_FAILED);
    assert_eq!(again.versions()[MAX_FAILED - 1], v("0.4.0"));
    assert_eq!(FailedList::decode(&again.encode()), again);
}

#[test]
fn a_stored_failed_list_drops_what_is_no_version_and_keeps_the_last_eight() {
    let text = "0.1.0\ngarbage\n\n0.2.0\n0.2.0\n1.2\n0.3.0-rc.1";
    let list = FailedList::decode(text.as_bytes());
    assert_eq!(list.versions(), [v("0.1.0"), v("0.2.0"), v("0.3.0-rc.1")]);
    assert!(FailedList::decode(&[0xFF, 0xFE]).versions().is_empty());
    let many: String = (0..20).map(|n| format!("1.{n}.0\n")).collect();
    assert_eq!(
        FailedList::decode(many.as_bytes()).versions().len(),
        MAX_FAILED
    );
}

#[test]
fn bad_files_keep_four_and_whole_hashes_only() {
    let mut list = BadFiles::default();
    for n in 0..9u8 {
        list = list.with([n; 32]);
    }
    assert_eq!(list.len(), MAX_BAD_FILES);
    assert!(list.contains(&[8; 32]) && !list.contains(&[4; 32]));
    assert_eq!(BadFiles::decode(&list.encode()), list);
    let mut bytes = list.encode();
    bytes.extend_from_slice(&[1; 17]);
    assert_eq!(BadFiles::decode(&bytes), list, "a cut tail is dropped");
}

#[test]
fn the_offer_is_a_version_a_time_and_a_notes_link() {
    let offer = full_state().offer.expect("offer");
    let text = offer.encode();
    assert!(text.starts_with("0.4.0|"), "{text}");
    assert_eq!(StoredOffer::decode(&text), Some(offer));
    let bare = StoredOffer {
        version: v("1.0.0"),
        published: None,
        notes_url: None,
    };
    assert_eq!(bare.encode(), "1.0.0|0|");
    assert_eq!(StoredOffer::decode("1.0.0"), Some(bare.clone()));
    assert_eq!(StoredOffer::decode(&bare.encode()), Some(bare));
}

#[test]
fn a_notes_link_that_is_not_plain_https_is_dropped_but_the_offer_stays() {
    for url in [
        "http://github.com/x",
        "https://github.com/x y",
        "https://github.com/\"x",
        "javascript:alert(1)",
        &format!("https://{}", "a".repeat(300)),
    ] {
        let got = StoredOffer::decode(&format!("0.2.0|0|{url}")).expect("the version stays");
        assert_eq!(got.notes_url, None, "{url}");
    }
    let with_bar = StoredOffer::decode("0.2.0|5|https://github.com/a|b").expect("offer");
    assert_eq!(
        with_bar.notes_url.as_deref(),
        Some("https://github.com/a|b")
    );
}

#[test]
fn the_data_generation_never_goes_down() {
    let state = UpdState {
        data_gen: 3,
        ..UpdState::default()
    };
    assert_eq!(state.raise_gen(2), None, "a downgrade keeps the highest");
    assert_eq!(state.raise_gen(3), None);
    assert_eq!(state.raise_gen(4), Some(Write::Gen(4)));
}

#[test]
fn a_failed_version_is_added_to_the_list_and_a_new_key_forgets_reported_files() {
    let mut state = full_state();
    let write = state.mark_failed(v("0.9.0"));
    state.apply(&write);
    assert!(state.failed.contains(&v("0.9.0")) && state.failed.contains(&v("0.2.0")));
    assert_eq!(
        state.forget_bad_files(),
        Some(Write::Bad(BadFiles::default()))
    );
    assert_eq!(UpdState::default().forget_bad_files(), None);
}

#[test]
fn the_store_port_sees_only_upd_keys() {
    let mut kv = Mem::default();
    UpdState::default()
        .commit(Write::Look(at(T0)), &mut kv)
        .expect("stored");
    assert!(kv.map.keys().all(|k| k.starts_with("upd.")));
    assert_eq!(kv.get(Key::Look), Some(Value::U32(T0 as u32)));
}
