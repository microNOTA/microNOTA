// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `NOTA/CONN/`: the state's load and save, the epoch rule, every power cut of a save, the listing of an
//! unfinished read, the store thread's `run`, and the wipe.

use nota_core::connect::{ConnSettings, ConnState, Epoch, First, Kind, ReadCursor};
use nota_core::UnixSecs;

use super::*;
use crate::memvfs::{MemVfs, Persistence};

fn epoch(n: u32) -> Epoch {
    Epoch::new(n).unwrap()
}

fn settings() -> ConnSettings {
    let mut s = ConnSettings::new(Kind::CalDav, epoch(0x3f9a_1c22));
    s.url = "https://dav.example.net/dav".to_owned();
    s.user = "greg".to_owned();
    s
}

fn state(token: &str) -> ConnState {
    let mut s = ConnState::new(Kind::CalDav, epoch(0x3f9a_1c22), UnixSecs::new(1_000));
    s.first = Some(First::Send);
    s.cursor = Some(ReadCursor {
        token: Some(token.to_owned()),
        ..ReadCursor::default()
    });
    s
}

fn token_of(state: &ConnState) -> String {
    state.cursor.as_ref().unwrap().token.clone().unwrap()
}

fn seen(href: &str, etag: &str) -> Seen {
    Seen {
        href: href.to_owned(),
        etag: etag.to_owned(),
    }
}

fn loaded(card: &mut MemVfs) -> Result<ConnState, Fresh> {
    load(card, Slot::Cal, &settings()).unwrap()
}

#[test]
fn the_names_are_the_slots_eight_three_names() {
    for slot in Slot::ALL {
        assert!(state_path(slot).ends_with(&format!("/{}", slot.state_file())));
        assert!(seen_path(slot).ends_with(&format!("/{}", slot.pending_file())));
        let temp = temp_path(slot);
        assert!(temp.ends_with(".TMP") && temp.starts_with(DIR));
        for path in [state_path(slot), temp, seen_path(slot)] {
            let name = path.rsplit('/').next().unwrap();
            let (stem, ext) = name.split_once('.').unwrap();
            assert!(stem.len() <= 8 && ext.len() <= 3, "{name}");
        }
    }
}

#[test]
fn a_state_is_saved_and_loaded_and_the_slots_are_apart() {
    let mut card = MemVfs::new();
    assert_eq!(loaded(&mut card), Err(Fresh::Missing));
    save(&mut card, Slot::Cal, &state("t1")).unwrap();
    assert_eq!(loaded(&mut card), Ok(state("t1")));
    assert_eq!(
        load(&mut card, Slot::Task, &settings()).unwrap(),
        Err(Fresh::Missing)
    );
    save(&mut card, Slot::Cal, &state("t2")).unwrap();
    assert_eq!(token_of(&loaded(&mut card).unwrap()), "t2");
    assert!(card.contents(temp_path(Slot::Cal)).is_none());
}

#[test]
fn another_epoch_or_provider_reads_as_a_first_sync() {
    let mut card = MemVfs::new();
    save(&mut card, Slot::Cal, &state("t1")).unwrap();
    let mut other = settings();
    other.epoch = epoch(0x3f9a_1c23);
    assert_eq!(
        load(&mut card, Slot::Cal, &other).unwrap(),
        Err(Fresh::Foreign)
    );
    let mut google = settings();
    google.kind = Kind::Google;
    assert_eq!(
        load(&mut card, Slot::Cal, &google).unwrap(),
        Err(Fresh::Foreign)
    );
    assert_eq!(
        loaded(&mut card),
        Ok(state("t1")),
        "the file is not touched"
    );
}

#[test]
fn an_unreadable_state_is_a_first_sync_and_drops_the_listing() {
    for bad in [
        &b"not json"[..],
        br#"{"v":2,"kind":"caldav","epoch":"3f9a1c22","from":1}"#,
        &[0xff, 0xfe, 0x00],
        b"",
    ] {
        let mut card = MemVfs::new();
        card.put(state_path(Slot::Cal), bad);
        append_seen(&mut card, Slot::Cal, &[seen("/a", "1")]).unwrap();
        assert_eq!(loaded(&mut card), Err(Fresh::Unreadable), "{bad:?}");
        assert!(card.contents(seen_path(Slot::Cal)).is_none());
    }
    let mut card = MemVfs::new();
    card.put(state_path(Slot::Cal), &vec![b' '; STATE_MAX + 1]);
    assert_eq!(loaded(&mut card), Err(Fresh::Unreadable), "over the limit");
}

#[test]
fn a_first_sync_by_another_epoch_keeps_the_other_slots_listing() {
    let mut card = MemVfs::new();
    append_seen(&mut card, Slot::Task, &[seen("/a", "1")]).unwrap();
    assert_eq!(loaded(&mut card), Err(Fresh::Missing));
    assert_eq!(read_seen(&mut card, Slot::Task).unwrap().len(), 1);
}

#[test]
fn a_state_the_codec_refuses_is_not_written() {
    let mut card = MemVfs::new();
    save(&mut card, Slot::Cal, &state("t1")).unwrap();
    let mut huge = state("x");
    huge.margin = vec!["m".to_owned(); 1_000];
    assert!(save(&mut card, Slot::Cal, &huge).is_err());
    assert_eq!(loaded(&mut card), Ok(state("t1")));
}

#[test]
fn a_whole_temp_without_its_state_is_promoted_and_any_other_removed() {
    let mut source = MemVfs::new();
    save(&mut source, Slot::Cal, &state("new")).unwrap();
    let whole = source.contents(state_path(Slot::Cal)).unwrap();

    // a cut after the old state was removed
    let mut promoted = MemVfs::new();
    promoted.put(temp_path(Slot::Cal), &whole);
    assert_eq!(token_of(&loaded(&mut promoted).unwrap()), "new");
    assert!(promoted.contents(temp_path(Slot::Cal)).is_none());
    assert!(promoted.contents(state_path(Slot::Cal)).is_some());

    // a cut while the temp was written
    let mut torn = MemVfs::new();
    torn.put(temp_path(Slot::Cal), &whole[..whole.len() / 2]);
    assert_eq!(loaded(&mut torn), Err(Fresh::Missing));
    assert!(torn.contents(temp_path(Slot::Cal)).is_none());

    // the state is there: a leftover temp goes, the state stays
    let mut both = MemVfs::new();
    save(&mut both, Slot::Cal, &state("old")).unwrap();
    both.put(temp_path(Slot::Cal), &whole);
    assert_eq!(token_of(&loaded(&mut both).unwrap()), "old");
    assert!(both.contents(temp_path(Slot::Cal)).is_none());
}

/// Every power cut of a save, torn and whole, kept as written or synced only: the state is the old one or the new
/// one, never an unreadable file or none.
#[test]
fn a_power_cut_in_a_save_leaves_the_old_state_or_the_new_one() {
    let mut cuts = 0;
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 50, "never finished");
            let mut card = MemVfs::new();
            save(&mut card, Slot::Cal, &state("old")).unwrap();
            card.cut_power_after(cut, torn);
            let done = save(&mut card, Slot::Cal, &state("new")).is_ok() && !card.is_dead();
            for keep in [Persistence::Synced, Persistence::Written] {
                let mut back = card.reboot(keep);
                let got = token_of(&loaded(&mut back).unwrap_or_else(|why| {
                    panic!("cut {cut} torn {torn} {keep:?}: first sync ({why:?})")
                }));
                assert!(
                    got == "old" || got == "new",
                    "cut {cut} torn {torn} {keep:?}: {got}"
                );
                cuts += 1;
            }
            if done {
                break;
            }
        }
    }
    assert!(cuts > 6);
}

#[test]
fn the_first_save_of_a_card_that_has_no_folder_makes_it() {
    let mut card = MemVfs::new();
    save(&mut card, Slot::Task, &state("t")).unwrap();
    assert!(card.contents(state_path(Slot::Task)).is_some());
}

// --- the listing --------------------------------------------------------------------------------

#[test]
fn a_listing_keeps_its_lines_in_order_across_batches() {
    let mut card = MemVfs::new();
    assert!(read_seen(&mut card, Slot::Cal).unwrap().is_empty());
    assert_eq!(
        append_seen(
            &mut card,
            Slot::Cal,
            &[seen("/a.ics", "\"1\""), seen("/b.ics", "")]
        )
        .unwrap(),
        Kept::Lines(2)
    );
    assert_eq!(
        append_seen(&mut card, Slot::Cal, &[seen("/c.ics", "W/\"x y\"")]).unwrap(),
        Kept::Lines(3)
    );
    assert_eq!(
        read_seen(&mut card, Slot::Cal).unwrap(),
        [
            seen("/a.ics", "\"1\""),
            seen("/b.ics", ""),
            seen("/c.ics", "W/\"x y\"")
        ]
    );
    assert!(read_seen(&mut card, Slot::Task).unwrap().is_empty());
    assert_eq!(
        card.contents(seen_path(Slot::Cal)).unwrap(),
        b"/a.ics \"1\"\n/b.ics \n/c.ics W/\"x y\"\n"
    );
}

#[test]
fn spaces_percents_and_control_characters_round_trip() {
    let mut card = MemVfs::new();
    let odd = [
        seen("/my cal/a b.ics", "e\tt\nag 100%"),
        seen("%41", "%"),
        seen("/ünï/日本", "ü"),
        seen("x", "\r\n"),
    ];
    append_seen(&mut card, Slot::Cal, &odd).unwrap();
    assert_eq!(read_seen(&mut card, Slot::Cal).unwrap(), odd);
    let text = String::from_utf8(card.contents(seen_path(Slot::Cal)).unwrap()).unwrap();
    assert_eq!(text.lines().count(), 4, "one line each: {text:?}");
}

#[test]
fn a_line_that_cannot_be_written_refuses_its_whole_batch() {
    let mut card = MemVfs::new();
    append_seen(&mut card, Slot::Cal, &[seen("/a", "1")]).unwrap();
    for bad in [seen("", "1"), seen(&"h".repeat(SEEN_LINE_MAX), "1")] {
        let e = append_seen(&mut card, Slot::Cal, &[seen("/b", "1"), bad]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
    }
    assert_eq!(read_seen(&mut card, Slot::Cal).unwrap(), [seen("/a", "1")]);
}

#[test]
fn a_torn_tail_is_not_read_and_never_joins_the_next_line() {
    let mut card = MemVfs::new();
    append_seen(&mut card, Slot::Cal, &[seen("/a", "1")]).unwrap();
    let mut bytes = card.contents(seen_path(Slot::Cal)).unwrap();
    bytes.extend_from_slice(b"/bbb");
    card.put(seen_path(Slot::Cal), &bytes);
    assert_eq!(read_seen(&mut card, Slot::Cal).unwrap(), [seen("/a", "1")]);
    assert_eq!(
        append_seen(&mut card, Slot::Cal, &[seen("/c", "3")]).unwrap(),
        Kept::Lines(2)
    );
    assert_eq!(
        read_seen(&mut card, Slot::Cal).unwrap(),
        [seen("/a", "1"), seen("/c", "3")],
        "a torn href is neither read nor glued to /c"
    );
    // a torn etag: the href was listed, so the next append closes its line (its etag is short, which only
    // makes the item be fetched again)
    card.put(seen_path(Slot::Cal), b"/a 1\n/b etag-hal");
    append_seen(&mut card, Slot::Cal, &[seen("/c", "3")]).unwrap();
    assert_eq!(
        read_seen(&mut card, Slot::Cal).unwrap(),
        [seen("/a", "1"), seen("/b", "etag-hal"), seen("/c", "3")]
    );
    // a torn escape is not a line
    card.put(seen_path(Slot::Cal), b"/a 1\n/b %4");
    append_seen(&mut card, Slot::Cal, &[seen("/c", "3")]).unwrap();
    assert_eq!(
        read_seen(&mut card, Slot::Cal).unwrap(),
        [seen("/a", "1"), seen("/c", "3")]
    );
}

#[test]
fn a_listing_over_the_limit_is_full_and_writes_nothing() {
    let mut card = MemVfs::new();
    let batch: Vec<Seen> = (0..K_CONN_SEEN_MAX - 1)
        .map(|i| seen(&format!("/{i}"), "e"))
        .collect();
    assert_eq!(
        append_seen(&mut card, Slot::Cal, &batch).unwrap(),
        Kept::Lines(K_CONN_SEEN_MAX - 1)
    );
    let before = card.contents(seen_path(Slot::Cal)).unwrap();
    assert_eq!(
        append_seen(&mut card, Slot::Cal, &[seen("/x", "1"), seen("/y", "1")]).unwrap(),
        Kept::Full
    );
    assert_eq!(card.contents(seen_path(Slot::Cal)).unwrap(), before);
    assert_eq!(
        append_seen(&mut card, Slot::Cal, &[seen("/x", "1")]).unwrap(),
        Kept::Lines(K_CONN_SEEN_MAX)
    );
    assert_eq!(
        append_seen(&mut card, Slot::Cal, &[seen("/z", "1")]).unwrap(),
        Kept::Full
    );
    assert_eq!(
        read_seen(&mut card, Slot::Cal).unwrap().len(),
        K_CONN_SEEN_MAX
    );
}

#[test]
fn a_listing_over_the_byte_limit_is_full() {
    let mut card = MemVfs::new();
    let long = seen(&"h".repeat(1_000), &"e".repeat(400));
    let mut kept = 0;
    while let Kept::Lines(n) =
        append_seen(&mut card, Slot::Cal, std::slice::from_ref(&long)).unwrap()
    {
        kept = n;
        assert!(kept <= K_CONN_SEEN_MAX);
    }
    assert!(kept > 100 && kept < K_CONN_SEEN_MAX, "{kept}");
    let size = card.contents(seen_path(Slot::Cal)).unwrap().len() as u64;
    assert!(size <= SEEN_MAX_BYTES, "{size}");
}

#[test]
fn clearing_ends_the_listing_and_a_missing_one_is_fine() {
    let mut card = MemVfs::new();
    clear_seen(&mut card, Slot::Cal).unwrap();
    append_seen(&mut card, Slot::Cal, &[seen("/a", "1")]).unwrap();
    clear_seen(&mut card, Slot::Cal).unwrap();
    assert!(read_seen(&mut card, Slot::Cal).unwrap().is_empty());
    assert_eq!(
        append_seen(&mut card, Slot::Cal, &[seen("/b", "1")]).unwrap(),
        Kept::Lines(1),
        "a new listing starts at one"
    );
}

/// A cut in an append leaves the lines before it, and the batch whole or not at all as far as the lines are whole.
#[test]
fn a_power_cut_in_an_append_keeps_the_earlier_lines() {
    let first = [seen("/a", "1"), seen("/b", "2")];
    let batch = [seen("/c", "3"), seen("/d", "4")];
    let mut cuts = 0;
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 50, "never finished");
            let mut card = MemVfs::new();
            append_seen(&mut card, Slot::Cal, &first).unwrap();
            card.cut_power_after(cut, torn);
            let done = append_seen(&mut card, Slot::Cal, &batch).is_ok() && !card.is_dead();
            for keep in [Persistence::Synced, Persistence::Written] {
                let mut back = card.reboot(keep);
                let got = read_seen(&mut back, Slot::Cal).unwrap();
                assert_eq!(&got[..2], &first, "cut {cut} torn {torn} {keep:?}");
                assert!(
                    got.len() <= 4 && got[2..] == batch[..got.len() - 2],
                    "cut {cut} torn {torn} {keep:?}: {got:?}"
                );
                // and the listing goes on from whatever is there
                append_seen(&mut back, Slot::Cal, &[seen("/e", "5")]).unwrap();
                assert_eq!(
                    read_seen(&mut back, Slot::Cal).unwrap().last(),
                    Some(&seen("/e", "5"))
                );
                cuts += 1;
            }
            if done {
                break;
            }
        }
    }
    assert!(cuts > 4);
}

// --- remove, wipe and the store thread ----------------------------------------------------------

#[test]
fn a_disconnect_removes_the_slots_files_only() {
    let mut card = MemVfs::new();
    for slot in Slot::ALL {
        save(&mut card, slot, &state("t")).unwrap();
        append_seen(&mut card, slot, &[seen("/a", "1")]).unwrap();
    }
    card.put(temp_path(Slot::Cal), b"junk");
    remove(&mut card, Slot::Cal).unwrap();
    for path in [
        state_path(Slot::Cal),
        temp_path(Slot::Cal),
        seen_path(Slot::Cal),
    ] {
        assert!(card.contents(path).is_none(), "{path}");
    }
    assert!(card.contents(state_path(Slot::Task)).is_some());
    assert!(card.contents(seen_path(Slot::Task)).is_some());
    remove(&mut card, Slot::Cal).unwrap();
}

#[test]
fn the_card_wipe_of_a_reset_removes_the_folder() {
    let mut card = MemVfs::new();
    for slot in Slot::ALL {
        save(&mut card, slot, &state("t")).unwrap();
        append_seen(&mut card, slot, &[seen("/a", "1")]).unwrap();
    }
    crate::wipe_tree(&mut card, "").unwrap();
    assert!(matches!(
        card.stat(DIR),
        Err(e) if e.kind() == io::ErrorKind::NotFound
    ));
    for slot in Slot::ALL {
        assert_eq!(
            load(&mut card, slot, &settings()).unwrap(),
            Err(Fresh::Missing)
        );
    }
}

#[test]
fn the_store_threads_commands_answer_and_a_dead_card_fails() {
    let mut card = MemVfs::new();
    let slot = Slot::Cal;
    let ask = |card: &mut MemVfs, cmd: ConnStore| {
        let (event, error) = run(card, &cmd);
        assert!(error.is_none(), "{cmd:?}: {error:?}");
        event
    };
    assert_eq!(
        ask(
            &mut card,
            ConnStore::Load {
                slot,
                settings: settings()
            }
        ),
        ConnEvent::Loaded {
            slot,
            state: Err(Fresh::Missing)
        }
    );
    assert_eq!(
        ask(
            &mut card,
            ConnStore::Save {
                slot,
                state: Box::new(state("t"))
            }
        ),
        ConnEvent::Saved(slot)
    );
    assert_eq!(
        ask(
            &mut card,
            ConnStore::Load {
                slot,
                settings: settings()
            }
        ),
        ConnEvent::Loaded {
            slot,
            state: Ok(Box::new(state("t")))
        }
    );
    assert_eq!(
        ask(
            &mut card,
            ConnStore::Seen {
                slot,
                lines: vec![seen("/a", "1")]
            }
        ),
        ConnEvent::Kept { slot, full: false }
    );
    assert_eq!(
        ask(&mut card, ConnStore::ReadSeen(slot)),
        ConnEvent::SeenRead {
            slot,
            lines: vec![seen("/a", "1")]
        }
    );
    assert_eq!(
        ask(&mut card, ConnStore::ClearSeen(slot)),
        ConnEvent::Cleared(slot)
    );
    assert_eq!(
        ask(&mut card, ConnStore::Remove(slot)),
        ConnEvent::Cleared(slot)
    );
    card.cut_power();
    let (event, error) = run(
        &mut card,
        &ConnStore::Save {
            slot,
            state: Box::new(state("u")),
        },
    );
    assert_eq!(
        event,
        ConnEvent::Failed {
            slot,
            op: ConnOp::Save
        }
    );
    assert!(error.is_some());
}
