// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)] // helpers of a test file, outside `#[test]` functions

//! The agenda in the application, end to end in virtual time: the real `App` and
//! `nota_storage::agenda` on an in-memory card. The index comes with the list, the full load
//! follows the first Home frame, a record changes memory only once the card has it, compaction
//! waits for a quiet moment, and `ORGANISE` is a setting that survives a restart.

mod common;

use common::{boot, long, recording_bytes, short};
use nota_core::agenda::index::Index;
use nota_core::agenda::journal::{
    snapshot_lines, BodyRow, Crc32, MemoRow, Op, OriginRow, Outcome, Record, SourceRow, TaskRow,
};
use nota_core::app::{
    AgendaFailure, AgendaState, AgendaStore, CommitError, Effect, Screen, StoreCmd,
};
use nota_core::params::K_JOURNAL_COMPACT;
use nota_core::settings::SettingsChange;
use nota_core::tz::UTC;
use nota_core::view::{SettingKey, SettingValue, ViewModel};
use nota_core::{Button, Settings, UnixSecs};
use nota_sim::{card_with, ms, World};
use nota_storage::agenda::{self, BASE_PATH, JOURNAL_PATH};
use nota_storage::{MemVfs, Persistence};

fn task_row(n: u32, memo: u32, description: &str) -> TaskRow {
    TaskRow {
        id: n,
        body: BodyRow {
            title: format!("Task {n}"),
            description: description.to_owned(),
            project_id: 1,
            labels: vec![],
            priority: 0,
            due_date: None,
            due_time: None,
            zone: None,
            date_phrase: String::new(),
            date_origin: OriginRow::Unknown,
            reminders: vec![],
        },
        done: false,
        done_at: None,
        series: None,
        source: SourceRow::Memo(memo),
        created: 100,
        changed: 100,
        remote_id: String::new(),
        link: None,
    }
}

/// Memo `n`'s whole result with its task `n`; `description` makes a record as long as wanted.
fn commit_op(n: u32, description: &str) -> Op {
    Op::Commit {
        memo: MemoRow {
            memo: n,
            title: format!("Memo {n}"),
            summary: vec!["First point".to_owned()],
            labels: vec![],
            people: vec![],
            projects: vec![],
            tasks: vec![n],
            events: vec![],
            changes: vec![],
            notes: vec![],
            model: "test-model".to_owned(),
            schema: 2,
            at: 200,
            usage: None,
        },
        outcome: Outcome {
            tasks: vec![task_row(n, n, description)],
            ..Outcome::default()
        },
    }
}

fn record(seq: u64, n: u32, description: &str) -> Record {
    Record {
        src: None,
        cmd: None,
        seq,
        at: 1_760_000_000 + seq as i64,
        op: commit_op(n, description),
    }
}

const RECORDINGS: [u32; 3] = [1, 2, 3];

fn recordings() -> MemVfs {
    card_with(&RECORDINGS.map(|n| (n, recording_bytes(30))))
}

/// The card of a device that has organised memo 1 and 2 (two records in the journal) and holds
/// an index of them.
fn card_with_agenda() -> MemVfs {
    let mut card = recordings();
    for (seq, n) in [(1, 1), (2, 2)] {
        agenda::append(&mut card, &record(seq, n, "")).expect("appended");
    }
    let (folded, _) = agenda::load_folded(&mut card).expect("folded");
    let index = Index::build(&folded.agenda, UnixSecs::new(1_760_000_000), &UTC).expect("a date");
    agenda::write_index(&mut card, &index.encode().expect("encodes")).expect("written");
    card
}

fn unstarted(card: MemVfs) -> World {
    let mut world = World::new(boot(true, true), Some(card));
    world.store_latency = ms(150);
    world
}

fn device(card: MemVfs) -> World {
    let mut world = unstarted(card);
    world.start();
    world
}

fn asked(world: &World) -> Vec<Effect> {
    world.asked()
}

fn position(effects: &[Effect], wanted: impl Fn(&Effect) -> bool) -> Option<usize> {
    effects.iter().position(wanted)
}

fn is_load(effect: &Effect) -> bool {
    *effect == Effect::Store(StoreCmd::Agenda(AgendaStore::Load))
}

fn loads(world: &World) -> usize {
    asked(world).iter().filter(|e| is_load(e)).count()
}

fn compactions(world: &World) -> usize {
    asked(world)
        .iter()
        .filter(|e| {
            matches!(
                e,
                Effect::Store(StoreCmd::Agenda(AgendaStore::Compact { .. }))
            )
        })
        .count()
}

fn index_writes(world: &World) -> usize {
    asked(world)
        .iter()
        .filter(|e| {
            matches!(
                e,
                Effect::Store(StoreCmd::Agenda(AgendaStore::WriteIndex(_)))
            )
        })
        .count()
}

fn task_count(world: &World) -> Option<usize> {
    world.app.agenda().map(|a| a.tasks().len())
}

// --- the index with the list, the full load after the first Home frame -----------------------------------

#[test]
fn the_index_comes_with_the_list_and_the_agenda_loads_after_the_first_home_frame() {
    let mut world = device(card_with_agenda());
    // the list took 150 ms; its answers are the index, the states, the ids
    world.run_for(ms(200));
    assert_eq!(world.app.screen(), Screen::Home);
    assert!(
        matches!(world.app.agenda_state(), AgendaState::Loading(_)),
        "{:?}",
        world.app.agenda_state()
    );
    let held = world.app.agenda_index().expect("the index of the card");
    assert_eq!(held.memos().len(), 2, "its memo lines: no agenda read yet");
    assert!(task_count(&world).is_none());

    world.run_for(ms(300));
    assert!(matches!(world.app.agenda_state(), AgendaState::Loaded(_)));
    assert_eq!(task_count(&world), Some(2));
    assert_eq!(
        (world.app.agenda_seq(), world.app.journal_len() > 0),
        (2, true)
    );
    assert_eq!(loads(&world), 1);

    let effects = asked(&world);
    let home_frame = position(&effects, |e| *e == Effect::Render).expect("a frame");
    let load = position(&effects, is_load).expect("the load");
    assert!(
        home_frame < load,
        "the first frame comes first: {effects:?}"
    );
    assert!(
        world
            .frames
            .items()
            .iter()
            .any(|f| matches!(f, ViewModel::Home(_))),
        "Home was drawn"
    );
    assert_eq!(
        index_writes(&world),
        0,
        "the card's index was the current one"
    );
}

/// Memo `n`'s commit with its task due on the day of `1_760_000_000` (2025-10-09), as record `seq`.
fn due_record(seq: u64, n: u32) -> Record {
    let mut record = record(seq, n, "");
    if let Op::Commit { outcome, .. } = &mut record.op {
        let body = &mut outcome.tasks[0].body;
        body.due_date = Some("2025-10-09".to_owned());
        body.zone = Some("UTC".to_owned());
    }
    record
}

/// A card whose journal holds `journal` due tasks and whose index was built at `built` from the
/// first `indexed` of them.
fn card_with_due_tasks(journal: u64, indexed: u64, built: i64) -> MemVfs {
    let mut card = recordings();
    for seq in 1..=journal {
        agenda::append(&mut card, &due_record(seq, seq as u32)).expect("appended");
    }
    let mut partial = recordings();
    for seq in 1..=indexed {
        agenda::append(&mut partial, &due_record(seq, seq as u32)).expect("appended");
    }
    let (folded, _) = agenda::load_folded(&mut partial).expect("folded");
    let index = Index::build(&folded.agenda, UnixSecs::new(built), &UTC).expect("a date");
    agenda::write_index(&mut card, &index.encode().expect("encodes")).expect("written");
    card
}

fn home_frames(world: &World) -> Vec<nota_core::view::HomeView> {
    world
        .frames
        .items()
        .into_iter()
        .filter_map(|v| match v {
            ViewModel::Home(home) => Some(home),
            _ => None,
        })
        .collect()
}

#[test]
fn a_wake_draws_home_once_from_the_index_and_the_loaded_agenda_changes_nothing() {
    let mut world = device(card_with_due_tasks(2, 2, 1_760_000_000));
    world.run_for(ms(2_000));
    assert!(matches!(world.app.agenda_state(), AgendaState::Loaded(_)));
    let homes = home_frames(&world);
    assert_eq!(homes.len(), 1, "one Home frame for the whole wake");
    assert_eq!(
        homes[0].stats,
        Some(nota_core::view::HomeStats {
            tasks: 2,
            events: 0
        }),
        "the numbers are the index's"
    );
    assert_eq!(index_writes(&world), 0);
}

#[test]
fn an_index_of_an_earlier_day_gives_the_same_first_frame_and_is_written_again() {
    let two_days_before = 1_760_000_000 - 2 * 86_400;
    let mut world = device(card_with_due_tasks(2, 2, two_days_before));
    world.run_for(ms(2_000));
    assert!(matches!(world.app.agenda_state(), AgendaState::Loaded(_)));
    let homes = home_frames(&world);
    assert_eq!(homes.len(), 1, "the day moved on, the numbers did not");
    assert_eq!(homes[0].stats.map(|s| s.tasks), Some(2));
    assert_eq!(index_writes(&world), 1, "today's index replaces it");
}

#[test]
fn an_index_that_lacks_a_record_is_the_one_case_that_corrects_the_first_frame() {
    // the power went between the journal's line and the index's file: rare, and repaired by one
    // more frame and one write rather than left wrong
    let mut world = device(card_with_due_tasks(2, 1, 1_760_000_000));
    world.run_for(ms(2_000));
    assert!(matches!(world.app.agenda_state(), AgendaState::Loaded(_)));
    let tasks: Vec<_> = home_frames(&world)
        .iter()
        .map(|h| h.stats.map(|s| s.tasks))
        .collect();
    assert_eq!(tasks, [Some(1), Some(2)]);
    assert_eq!(index_writes(&world), 1);
}

#[test]
fn a_card_without_a_master_copy_loads_an_empty_agenda_and_a_list_never_loads_twice() {
    let mut world = device(recordings());
    world.run_for(ms(800));
    eprintln!(
        "{:?} {:?} {:?}",
        world.app.agenda_state(),
        world.app.agenda_failure(),
        world.app.screen()
    );
    for e in world.asked() {
        eprintln!("{e:?}");
    }
    assert_eq!(task_count(&world), Some(0));
    assert!(world.app.agenda_index().is_none());
    assert_eq!(loads(&world), 1);
    // the list is read again after the memo list changes, the agenda is not
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Menu);
    assert_eq!(loads(&world), 1);
    assert_eq!(task_count(&world), Some(0));
}

#[test]
fn a_damaged_snapshot_is_left_alone_and_never_read_again_by_itself() {
    let card = recordings();
    card.put(BASE_PATH, b"{\"kind\":\"nota-agenda\"}\n");
    let before = card.snapshot();
    let mut world = device(card.clone());
    world.run_for(ms(1_500));
    assert!(task_count(&world).is_none());
    assert_eq!(world.app.agenda_failure(), Some(AgendaFailure::Damaged));
    assert_eq!(loads(&world), 1, "once");
    assert_eq!(
        card.snapshot(),
        before,
        "nothing is written over a snapshot that cannot be read"
    );
}

#[test]
fn an_agenda_of_an_unknown_kind_stays_unavailable_and_is_left_alone() {
    // A master copy of an unknown kind is refused, memos stay.
    let mut card = card_with_agenda();
    let (folded, _) = agenda::load_folded(&mut card).expect("folded");
    let text: String = snapshot_lines(&folded.agenda, 2)
        .collect::<Result<Vec<_>, _>>()
        .expect("a snapshot is written")
        .concat();
    let (body, _) = text.rsplit_once("{\"end\"").expect("an end line");
    let body = body.replace("nota-agenda", "unknown-agenda");
    let old = format!(
        "{body}{{\"end\":{},\"crc\":\"{:08x}\"}}\n",
        body.lines().count(),
        Crc32::of(body.as_bytes())
    );
    card.put(BASE_PATH, old.as_bytes());
    let before = card.snapshot();
    let mut world = device(card.clone());
    world.run_for(ms(1_500));
    assert!(task_count(&world).is_none());
    assert_eq!(world.app.agenda_failure(), Some(AgendaFailure::Damaged));
    assert_eq!(loads(&world), 1, "once");
    assert_eq!(card.snapshot(), before, "nothing is written over it");
}

// --- RAM changes only on `Appended` -------------------------------------------------------------------------

#[test]
fn a_record_is_on_the_card_before_memory_has_it_and_survives_a_power_cut() {
    let mut world = device(card_with_agenda());
    world.run_for(ms(800));
    assert_eq!(task_count(&world), Some(2));
    let sent = world.commit(commit_op(3, "")).expect("accepted");
    assert_eq!(sent, 3);
    assert_eq!(
        task_count(&world),
        Some(2),
        "memory waits for the card's answer"
    );
    assert_eq!(world.app.agenda_seq(), 2);
    assert_eq!(
        world.commit(commit_op(3, "")),
        Err(CommitError::Busy),
        "one record on its way at a time"
    );

    world.run_for(ms(200));
    assert_eq!(task_count(&world), Some(3), "the card answered");
    assert_eq!(world.app.agenda_seq(), 3);
    assert_eq!(
        index_writes(&world),
        1,
        "the index follows the applied record"
    );

    // the card holds it whole after a power cut at any moment after the answer
    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    assert_eq!(task_count(&back), Some(3));
    assert_eq!(back.app.agenda_seq(), 3);
    let index = agenda::load_index(&mut back.card().clone()).expect("the index was written");
    assert_eq!(index.memos().len(), 3);
}

#[test]
fn a_failed_append_changes_nothing_and_the_record_can_be_sent_again() {
    let mut world = device(card_with_agenda());
    world.run_for(ms(800));
    let before = world.card().snapshot();
    world.card().cut_power();
    assert_eq!(world.commit(commit_op(3, "")), Ok(3));
    world.run_for(ms(300));
    assert_eq!(world.app.agenda_failure(), Some(AgendaFailure::Append));
    assert_eq!(task_count(&world), Some(2));
    assert_eq!(world.app.agenda_seq(), 2);
    assert_eq!(world.card().snapshot(), before, "no half line on the card");
    assert_eq!(
        world.commit(commit_op(3, "")),
        Ok(3),
        "the same number again"
    );
}

#[test]
fn a_record_the_agenda_refuses_never_reaches_the_card() {
    let mut world = device(card_with_agenda());
    world.run_for(ms(800));
    let before = world.card().snapshot();
    let refused = world.commit(commit_op(1, ""));
    assert!(
        matches!(refused, Err(CommitError::Refused(_))),
        "memo 1 is organised: {refused:?}"
    );
    world.run_for(ms(300));
    assert_eq!(world.card().snapshot(), before);
    assert_eq!(world.commit(commit_op(3, "")), Ok(3));
}

#[test]
fn nothing_is_committed_before_the_agenda_is_in_memory() {
    let mut world = device(card_with_agenda());
    world.run_for(ms(200));
    assert_eq!(world.commit(commit_op(3, "")), Err(CommitError::NotLoaded));
}

// --- the organise states, rebuilt from the card and the agenda ---------------------------------------------

#[test]
fn the_organise_states_follow_the_card_and_the_agenda() {
    let mut card = card_with_agenda();
    let third = nota_core::RecordingId::new(3).expect("id");
    let queued = agenda::org_line(nota_core::organise::queue::Stored::Queued, None);
    agenda::write_org_state(&mut card, third, &queued).expect("written");
    nota_storage::transcript::write_transcript(&mut card, third, "words").expect("written");
    let mut world = device(card);
    world.run_for(ms(800));
    let counts = world.app.org().counts();
    assert_eq!((counts.organised, counts.queued, counts.failed), (2, 1, 0));
    assert!(world.app.org().workable());
}

#[test]
fn a_queued_memo_without_a_transcript_reads_as_failed_and_is_not_written() {
    let mut card = card_with_agenda();
    let third = nota_core::RecordingId::new(3).expect("id");
    let queued = agenda::org_line(nota_core::organise::queue::Stored::Queued, None);
    agenda::write_org_state(&mut card, third, &queued).expect("written");
    let mut world = device(card.clone());
    world.run_for(ms(800));
    let counts = world.app.org().counts();
    assert_eq!((counts.organised, counts.queued, counts.failed), (2, 0, 1));
    assert!(!world.app.org().workable());
    assert!(
        card.contents(nota_core::card_path!("ORG/R0000003.OGS"))
            .is_some(),
        "the card is as it was"
    );
}

// --- compaction ------------------------------------------------------------------------------------------------

/// Appends commits of memos 1.. until the journal passes `limit` bytes (by less than a record).
fn fill_journal(card: &mut MemVfs, from: u32, limit: u64) -> u32 {
    let mut n = from;
    while agenda::journal_len(card).expect("size") <= limit {
        agenda::append(card, &record(u64::from(n), n, &"x".repeat(1_500))).expect("appended");
        n += 1;
    }
    n - 1
}

#[test]
fn a_journal_past_the_limit_is_folded_into_a_snapshot_at_a_quiet_moment() {
    let mut card = recordings();
    let last = fill_journal(&mut card, 1, K_JOURNAL_COMPACT.get());
    let before = agenda::load_folded(&mut card.clone()).expect("folded").0;
    let mut world = device(card.clone());
    world.run_for(ms(2_000));
    assert_eq!(task_count(&world), Some(last as usize));
    assert_eq!(compactions(&world), 1);
    assert_eq!(world.app.journal_len(), 0);
    let mut after = card.clone();
    assert!(
        nota_storage::Vfs::stat(&mut after, JOURNAL_PATH).is_err(),
        "the journal went with it"
    );
    let (folded, len) = agenda::load_folded(&mut after).expect("folded");
    assert_eq!((folded.seq, len), (u64::from(last), 0));
    let text = |a| {
        snapshot_lines(a, 0)
            .collect::<Result<String, _>>()
            .expect("a snapshot")
    };
    assert_eq!(
        text(&folded.agenda),
        text(&before.agenda),
        "the same agenda"
    );
    // a record after the snapshot continues the numbers
    world.commit(commit_op(last + 1, "")).expect("accepted");
    world.run_for(ms(300));
    assert_eq!(world.app.agenda_seq(), u64::from(last) + 1);
}

#[test]
fn a_compaction_that_fails_leaves_the_old_files_and_is_not_repeated_by_itself() {
    let mut card = recordings();
    fill_journal(&mut card, 1, K_JOURNAL_COMPACT.get());
    let mut world = device(card.clone());
    // the list at 150 ms, the load read at once; the card dies before the answer arrives
    world.run_for(ms(200));
    assert_eq!(loads(&world), 1);
    card.cut_power();
    world.run_for(ms(3_000));
    assert_eq!(compactions(&world), 1, "once, and not again by itself");
    assert_eq!(world.app.agenda_failure(), Some(AgendaFailure::Compact));
}

#[test]
fn no_load_and_no_compaction_during_a_capture() {
    let mut card = recordings();
    fill_journal(&mut card, 1, K_JOURNAL_COMPACT.get());
    let mut world = unstarted(card.clone()).wake_to_record(Persistence::Synced);
    world.store_latency = ms(150);
    world.start();
    world.run_for(ms(1_500));
    assert_eq!(world.app.screen(), Screen::Recording);
    world.app.want_agenda(); // a reminder, the page: asked for, not served in a capture
    world.run_for(ms(500));
    assert_eq!(loads(&world), 0, "the capture first");
    assert_eq!(compactions(&world), 0);
    assert!(task_count(&world).is_none());

    // the press that woke the device is let go; a long A then stops the capture
    world.press(Button::A, ms(10));
    world.run_for(ms(500));
    world.press(Button::A, ms(700));
    world.run_for(ms(3_000));
    assert_ne!(world.app.screen(), Screen::Recording);
    assert_eq!(loads(&world), 1, "after the capture");
    assert!(task_count(&world).is_some());
    if compactions(&world) == 0 {
        // the kept memo opens at once without the sample screens: its playback is open
        assert_eq!(world.app.screen(), Screen::MemoDetail);
        long(&mut world, Button::A);
        world.run_for(ms(1_000));
    }
    assert_eq!(compactions(&world), 1, "and then the compaction");
    let effects = asked(&world);
    let stopped = position(&effects, |e| {
        matches!(e, Effect::Store(StoreCmd::LoadList { .. }))
    })
    .expect("the list after the capture");
    let load = position(&effects, is_load).expect("the load");
    let compact = position(&effects, |e| {
        matches!(
            e,
            Effect::Store(StoreCmd::Agenda(AgendaStore::Compact { .. }))
        )
    })
    .expect("the compaction");
    assert!(stopped < load && load < compact, "{effects:?}");
}

#[test]
fn no_compaction_during_a_playback_and_it_follows_the_playback() {
    // just under the limit: the next record is the one that passes it
    let mut card = recordings();
    let mut n = 1;
    while agenda::journal_len(&mut card).expect("size") + 2_000 < K_JOURNAL_COMPACT.get() {
        agenda::append(&mut card, &record(u64::from(n), n, &"x".repeat(1_500))).expect("appended");
        n += 1;
    }
    let mut after = card.clone();
    let mut world = device(card);
    world.run_for(ms(2_000));
    assert_eq!(compactions(&world), 0, "under the limit");
    assert!(!agenda::load(&mut after).expect("loads").from_image);
    // Memos, then the newest memo, then the playback
    long(&mut world, Button::B);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::Memos);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(
        world.commit(commit_op(n, &"y".repeat(3_000))),
        Ok(u64::from(n))
    );
    world.run_for(ms(1_000));
    assert_eq!(world.app.agenda_seq(), u64::from(n));
    assert!(world.app.journal_len() > K_JOURNAL_COMPACT.get());
    world.run_for(ms(3_000));
    assert_eq!(compactions(&world), 0, "a memo is open");
    // back to the list: the memo is closed, the quiet moment has come
    long(&mut world, Button::A);
    world.run_for(ms(1_000));
    assert_eq!(compactions(&world), 1);
    // the compaction left the binary image beside the new snapshot: the next start reads it, and it
    // holds the agenda the device has
    let loaded = agenda::load(&mut after).expect("loads");
    assert!(
        loaded.from_image,
        "the card holds an image of the new snapshot"
    );
    assert_eq!(loaded.snapshot.seq, u64::from(n));
    assert_eq!(
        loaded.snapshot.agenda.tasks().len(),
        world.app.agenda().expect("loaded").tasks().len()
    );
}

// --- ORGANISE -------------------------------------------------------------------------------------

fn organise_row(world: &World) -> SettingValue {
    let ViewModel::Settings(view) = common::last_frame(world) else {
        panic!("Settings is not on show");
    };
    view.rows
        .into_iter()
        .find(|row| row.key == SettingKey::Organise)
        .expect("the ORGANISE row")
        .value
}

#[test]
fn organise_is_on_by_default_changes_on_the_device_and_survives_a_restart() {
    let mut world = device(recordings());
    world.run_for(ms(800));
    assert!(world.app.organise(), "absent means on");
    common::chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::SETTINGS);
    assert_eq!(organise_row(&world), SettingValue::Toggle(true));
    // the cursor to the row, then B long flips it
    let row = nota_core::settings::tree::rows(
        nota_core::view::SettingsLevel::Top,
        &nota_core::settings::UiSettings::DEFAULT,
        world.app.settings_present(),
    )
    .iter()
    .position(|key| *key == SettingKey::Organise)
    .expect("ORGANISE");
    for _ in 0..row {
        short(&mut world, Button::B);
    }
    long(&mut world, Button::B);
    assert!(!world.app.organise());
    assert_eq!(organise_row(&world), SettingValue::Toggle(false));
    world.run_for(ms(3_000));
    assert_eq!(
        world.settings.clone().organise(),
        Ok(false),
        "written once it settled"
    );

    let mut again = world.reboot(Persistence::Synced);
    again.start();
    again.run_for(ms(1_000));
    assert!(!again.app.organise(), "the stored value is read at boot");
}

#[test]
fn the_setting_the_page_changes_reaches_the_flash_and_the_screen() {
    let mut world = device(recordings());
    world.run_for(ms(800));
    let ticket = nota_core::web::Ticket::new(5);
    world.request(nota_core::web::WebEvent::Settings {
        ticket,
        change: SettingsChange::Organise(false),
    });
    world.run_for(ms(300));
    assert_eq!(
        world.reply_to(ticket),
        Some(nota_core::web::WebReply::Saved)
    );
    assert!(!world.app.organise());
    assert_eq!(world.settings.clone().organise(), Ok(false));
}
