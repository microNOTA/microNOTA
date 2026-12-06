// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The agenda in the application: the index with the list, the full load and when it is asked for,
//! the record that changes memory only once the card has it, and the compaction that never runs
//! over a capture or a playback.

use super::*;
use crate::agenda::index::Index;
use crate::agenda::journal::{
    apply, snapshot_tie, BodyRow, MemoRow, Op, OriginRow, Outcome, Record, SourceRow, Src, TaskRow,
};
use crate::agenda::model::image::decode as decode_image;
use crate::agenda::model::Agenda;
use crate::organise::queue::{Entry as OrgEntry, StateFile};
use crate::params::K_JOURNAL_COMPACT;

fn task_row(n: u32, memo: u32) -> TaskRow {
    TaskRow {
        id: n,
        body: BodyRow {
            title: format!("Task {n}"),
            description: String::new(),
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

/// Memo `n`'s whole result with its task `n`, as the next record.
fn commit(seq: u64, n: u32) -> Record {
    Record {
        src: None,
        cmd: None,
        seq,
        at: 1_000 + seq as i64,
        op: Op::Commit {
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
                tasks: vec![task_row(n, n)],
                ..Outcome::default()
            },
        },
    }
}

fn agenda_of(records: &[Record]) -> Agenda {
    let mut agenda = Agenda::new();
    for record in records {
        apply(&mut agenda, record).expect("the record applies");
    }
    agenda
}

fn loaded(agenda: Agenda, seq: u64, journal_len: u64) -> StoreEvent {
    StoreEvent::AgendaLoaded {
        agenda: LoadedAgenda::new(agenda),
        seq,
        journal_len,
    }
}

fn index() -> Index {
    Index::build(&Agenda::new(), UnixSecs::new(1_760_000_000), &UTC).expect("a date")
}

fn loads(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| **e == Effect::Store(StoreCmd::Agenda(AgendaStore::Load)))
        .count()
}

fn is_loading(rig: &Rig) -> bool {
    matches!(rig.app.agenda_state(), AgendaState::Loading(_))
}

/// Home with three recordings, the agenda loaded and empty: the state of a device at rest.
fn at_rest() -> Rig {
    let mut rig = Rig::with_list(3, 1_000);
    assert!(is_loading(&rig));
    rig.store(1_100, loaded(Agenda::new(), 0, 0));
    assert!(rig.app.agenda().is_some());
    rig
}

fn appends(fx: &[Effect]) -> Vec<Record> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Agenda(AgendaStore::Append(record))) => {
                Some((**record).clone())
            }
            _ => None,
        })
        .collect()
}

fn compactions(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| {
            matches!(
                e,
                Effect::Store(StoreCmd::Agenda(AgendaStore::Compact { .. }))
            )
        })
        .count()
}

// --- the index and the first load ------------------------------------------------------------

#[test]
fn the_index_comes_with_the_list_and_the_full_load_follows_the_first_home_frame() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    assert!(rig.app.agenda_index().is_none());
    rig.store(300, StoreEvent::Index(Some(index())));
    assert_eq!(rig.app.agenda_index(), Some(&index()));
    assert_eq!(loads(&rig.effects), 0, "not before the list");
    let fx = rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
    assert!(fx.contains(&Effect::Render), "Home: {fx:?}");
    assert_eq!(loads(&fx), 0, "not while the frame is drawn: {fx:?}");
    assert!(matches!(rig.app.agenda_state(), AgendaState::Index(_)));
    let fx = rig.frame_done(1_900);
    assert_eq!(loads(&fx), 1, "once the panel has it: {fx:?}");
    assert!(is_loading(&rig));
    assert_eq!(
        rig.app.agenda_index(),
        Some(&index()),
        "on show while it loads"
    );
}

/// A wake that has the list but not yet the panel's answer for its first frame.
fn first_frame_drawn() -> Rig {
    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.store(300, StoreEvent::Index(Some(index())));
    rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
    rig
}

#[test]
fn the_wake_paths_load_waits_for_the_panel_and_nothing_else_makes_it_wait() {
    let mut rig = first_frame_drawn();
    rig.advance_to(1_500);
    assert_eq!(loads(&rig.effects), 0, "the panel is busy with the frame");
    assert!(matches!(rig.app.agenda_state(), AgendaState::Index(_)));
    let fx = rig.frame_done(1_800);
    assert_eq!(loads(&fx), 1);
    let fx = rig.frame_done(2_000);
    assert_eq!(loads(&fx), 0, "once");

    // a screen that lists the agenda does not wait
    let mut rig = first_frame_drawn();
    let mut fx = Vec::new();
    rig.app.enter(at(500), Screen::Tasks, &mut fx);
    let fx = rig.send(500, Event::Tick);
    assert_eq!(loads(&fx), 1, "{fx:?}");

    // nor does the page, a reminder or a session
    let mut rig = first_frame_drawn();
    rig.app.want_agenda();
    let fx = rig.send(500, Event::Tick);
    assert_eq!(loads(&fx), 1, "{fx:?}");
    let fx = rig.frame_done(1_800);
    assert_eq!(loads(&fx), 0, "one load, not two");
}

#[test]
fn a_session_at_the_wake_does_not_wait_for_the_frame() {
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(TxBoot {
        transcribe: true,
        key_set: true,
        ..TxBoot::default()
    });
    rig.app.set_utc(Some(UnixSecs::new(1_790_000_000)));
    rig.start(0);
    rig.store(300, StoreEvent::TxStates(vec![super::tx::queued_entry(2)]));
    let fx = rig.store(
        400,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    assert!(rig.app.tx().is_running(), "a queued memo starts a session");
    assert_eq!(loads(&fx), 1, "{fx:?}");
}

#[test]
fn a_card_that_comes_back_after_the_first_frame_is_read_at_once() {
    let mut rig = first_frame_drawn();
    rig.frame_done(1_800);
    rig.store(2_000, StoreEvent::CardLost);
    rig.store(3_000, StoreEvent::CardAppeared);
    let fx = rig.store(3_100, StoreEvent::ListLoaded { ids: vec![id(1)] });
    assert_eq!(loads(&fx), 1, "{fx:?}");
}

#[test]
fn a_loaded_agenda_replaces_the_index_and_later_lists_do_not_load_again() {
    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.store(300, StoreEvent::Index(Some(index())));
    rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
    rig.frame_done(450);
    rig.store(900, loaded(agenda_of(&[commit(1, 1)]), 1, 120));
    assert_eq!(rig.app.agenda().map(|a| a.tasks().len()), Some(1));
    assert_eq!((rig.app.agenda_seq(), rig.app.journal_len()), (1, 120));
    assert!(rig.app.agenda_index().is_none(), "memory is the truth now");
    let before = rig.effects.len();
    rig.store(2_000, StoreEvent::Index(None));
    rig.store(2_001, StoreEvent::ListLoaded { ids: Vec::new() });
    assert_eq!(loads(&rig.effects[before..]), 0);
    assert!(rig.app.agenda().is_some(), "an index never replaces memory");
}

#[test]
fn a_session_a_screen_the_page_or_a_reminder_ask_for_the_load_at_once() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.store(1_200, StoreEvent::AgendaFailed(AgendaFailure::Load));
    assert!(matches!(rig.app.agenda_state(), AgendaState::Index(_)));
    assert_eq!(rig.app.agenda_failure(), Some(AgendaFailure::Load));
    let before = rig.effects.len();
    rig.advance_to(5_000);
    assert_eq!(
        loads(&rig.effects[before..]),
        0,
        "a failed load is not retried by itself"
    );

    // a screen that lists the agenda
    let mut fx = Vec::new();
    rig.app.enter(at(6_000), Screen::Tasks, &mut fx);
    let fx = rig.send(6_000, Event::Tick);
    assert_eq!(loads(&fx), 1, "{fx:?}");
    rig.store(6_100, StoreEvent::AgendaFailed(AgendaFailure::Load));

    // the page or a reminder call the same hook
    rig.app.want_agenda();
    let fx = rig.send(7_000, Event::Tick);
    assert_eq!(loads(&fx), 1);
    assert!(is_loading(&rig));
    let fx = rig.send(7_100, Event::Tick);
    assert_eq!(loads(&fx), 0, "one load at a time");
}

#[test]
fn screens_that_list_the_agenda_are_the_three_that_exist() {
    for screen in [Screen::Tasks, Screen::Calendar, Screen::Projects] {
        assert!(screen.needs_agenda(), "{screen:?}");
    }
    for screen in [Screen::Home, Screen::Menu, Screen::Memos, Screen::SETTINGS] {
        assert!(!screen.needs_agenda(), "{screen:?}");
    }
}

#[test]
fn a_sync_session_asks_for_the_load() {
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(TxBoot {
        key_set: true,
        ..TxBoot::default()
    });
    rig.app.set_utc(Some(UnixSecs::new(1_790_000_000)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(vec![super::tx::queued_entry(2)]));
    rig.store(
        500,
        StoreEvent::ListLoaded {
            ids: vec![id(3), id(2), id(1)],
        },
    );
    assert!(!rig.app.tx().is_running(), "TRANSCRIBE is off");
    rig.store(600, StoreEvent::AgendaFailed(AgendaFailure::Load));
    rig.advance_to(2_000);
    assert!(matches!(rig.app.agenda_state(), AgendaState::Index(_)));
    let ticket = crate::web::Ticket::new(1);
    rig.send(
        3_000,
        Event::Web(crate::web::WebEvent::Settings {
            ticket,
            change: crate::settings::SettingsChange::Transcribe(true),
        }),
    );
    let fx = rig.send(3_010, Event::SettingsWritten(Ok(())));
    assert!(
        rig.app.tx().is_running(),
        "the page's switch starts the memo's session"
    );
    assert_eq!(loads(&fx), 1, "{fx:?}");
}

#[test]
fn a_damaged_master_copy_is_not_read_again_until_the_card_is_replaced() {
    let mut rig = at_rest();
    rig.store(1_200, StoreEvent::AgendaFailed(AgendaFailure::Damaged));
    rig.app.want_agenda();
    let fx = rig.send(2_000, Event::Tick);
    assert_eq!(loads(&fx), 0);
    assert_eq!(rig.app.agenda_failure(), Some(AgendaFailure::Damaged));
    rig.store(3_000, StoreEvent::NoCard);
    assert_eq!(rig.app.agenda_failure(), None);
    rig.store(4_000, StoreEvent::CardAppeared);
    rig.store(4_100, StoreEvent::ListLoaded { ids: vec![id(1)] });
    assert!(is_loading(&rig), "a new card is read");
}

#[test]
fn the_agenda_leaves_its_event_once_and_a_second_arrival_is_a_failed_load() {
    let event = loaded(Agenda::new(), 0, 0);
    let StoreEvent::AgendaLoaded { agenda: slot, .. } = event.clone() else {
        panic!("a load");
    };
    assert_eq!(format!("{slot:?}"), "LoadedAgenda(held)");
    assert!(slot.clone().into_agenda().is_some());
    assert!(slot.clone().into_agenda().is_none(), "taken once");
    assert_eq!(format!("{slot:?}"), "LoadedAgenda(taken)");

    let mut rig = Rig::with_list(1, 1_000);
    rig.store(1_100, event);
    assert_eq!(rig.app.agenda_failure(), Some(AgendaFailure::Load));
    assert!(rig.app.agenda().is_none());
    assert!(matches!(rig.app.agenda_state(), AgendaState::Index(_)));
}

#[test]
fn a_lost_card_forgets_the_agenda_and_the_next_list_reads_it_again() {
    let mut rig = at_rest();
    rig.store(2_000, StoreEvent::CardLost);
    assert!(rig.app.agenda().is_none());
    assert_eq!(rig.app.org().counts().queued, 0);
    rig.store(3_000, StoreEvent::CardAppeared);
    let fx = rig.store(3_100, StoreEvent::ListLoaded { ids: vec![id(1)] });
    assert_eq!(loads(&fx), 1);
}

// --- the load waits for a capture ---------------------------------------------------------------

#[test]
fn the_load_waits_while_a_capture_runs_and_follows_it() {
    let mut boot = boot();
    boot.wake = Wake::Record;
    let mut rig = Rig::new(boot);
    rig.start(0);
    assert!(matches!(rig.app.screen(), Screen::RecStarting));
    rig.app.want_agenda();
    let fx = rig.send(100, Event::Tick);
    assert_eq!(loads(&fx), 0, "no load in a capture's start");
    rig.store(
        200,
        StoreEvent::CaptureReady {
            id: id(1),
            started_at: Some(UnixSecs::new(1_760_000_000)),
            free_bytes: 1 << 30,
        },
    );
    rig.audio(300, AudioEvent::CaptureStarted);
    rig.advance_to(2_000);
    assert_eq!(loads(&rig.effects), 0, "none while it records");
    let fx = rig.audio(
        3_000,
        AudioEvent::CaptureFinished {
            id: id(1),
            samples: 16_000,
            end: crate::recording::CaptureEnd::User,
            kept: false,
        },
    );
    assert_eq!(loads(&fx), 0, "the list is asked for first: {fx:?}");
    let fx = rig.store(3_100, StoreEvent::ListLoaded { ids: Vec::new() });
    assert_eq!(loads(&fx), 1, "{fx:?}");
}

// --- RAM changes only on `Appended` ---------------------------------------------------------------

#[test]
fn a_record_changes_memory_only_when_the_card_has_it() {
    let mut rig = at_rest();
    rig.app.set_utc(Some(UnixSecs::new(1_760_000_000)));
    let mut fx = Vec::new();
    let seq = rig
        .app
        .agenda_commit(
            UnixSecs::new(1_760_000_100),
            Src::Voice,
            commit(1, 1).op,
            &mut fx,
        )
        .expect("accepted");
    assert_eq!(seq, 1);
    let sent = appends(&fx);
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].seq, sent[0].at), (1, 1_760_000_100));
    assert_eq!(
        rig.app.agenda().map(|a| a.tasks().len()),
        Some(0),
        "not yet"
    );
    assert_eq!(rig.app.agenda_seq(), 0);

    let fx = rig.store(
        1_300,
        StoreEvent::Appended {
            seq: 1,
            journal_len: 410,
        },
    );
    assert_eq!(rig.app.agenda().map(|a| a.tasks().len()), Some(1));
    assert_eq!((rig.app.agenda_seq(), rig.app.journal_len()), (1, 410));
    assert!(
        fx.iter().any(|e| matches!(
            e,
            Effect::Store(StoreCmd::Agenda(AgendaStore::WriteIndex(_)))
        )),
        "the index follows every applied record: {fx:?}"
    );
}

#[test]
fn a_failed_append_changes_nothing_and_the_next_record_gets_the_same_number() {
    let mut rig = at_rest();
    let mut fx = Vec::new();
    let op = commit(1, 1).op;
    rig.app
        .agenda_commit(
            UnixSecs::new(1_760_000_100),
            Src::Voice,
            op.clone(),
            &mut fx,
        )
        .expect("accepted");
    rig.store(1_300, StoreEvent::AgendaFailed(AgendaFailure::Append));
    assert_eq!(rig.app.agenda().map(|a| a.tasks().len()), Some(0));
    assert_eq!(rig.app.agenda_failure(), Some(AgendaFailure::Append));
    let mut fx = Vec::new();
    let seq = rig
        .app
        .agenda_commit(UnixSecs::new(1_760_000_200), Src::Voice, op, &mut fx)
        .expect("accepted again");
    assert_eq!(seq, 1);
}

#[test]
fn one_record_is_in_flight_and_a_refused_one_is_never_sent() {
    let mut rig = at_rest();
    let mut fx = Vec::new();
    let at = UnixSecs::new(1_760_000_100);
    rig.app
        .agenda_commit(at, Src::Voice, commit(1, 1).op, &mut fx)
        .expect("accepted");
    assert_eq!(
        rig.app
            .agenda_commit(at, Src::Voice, commit(2, 2).op, &mut fx),
        Err(CommitError::Busy)
    );
    rig.store(
        1_300,
        StoreEvent::Appended {
            seq: 1,
            journal_len: 100,
        },
    );
    let mut fx = Vec::new();
    let refused = rig
        .app
        .agenda_commit(at, Src::Voice, commit(2, 1).op, &mut fx);
    assert!(
        matches!(refused, Err(CommitError::Refused(_))),
        "memo 1 exists: {refused:?}"
    );
    assert!(fx.is_empty(), "nothing sent for a refused record");
    assert!(rig
        .app
        .agenda_commit(at, Src::Voice, commit(2, 2).op, &mut fx)
        .is_ok());
}

#[test]
fn nothing_is_committed_before_the_agenda_is_loaded() {
    let mut rig = Rig::with_list(1, 1_000);
    let mut fx = Vec::new();
    assert_eq!(
        rig.app.agenda_commit(
            UnixSecs::new(1_760_000_100),
            Src::Voice,
            commit(1, 1).op,
            &mut fx
        ),
        Err(CommitError::NotLoaded)
    );
    assert!(fx.is_empty());
}

#[test]
fn an_appended_answer_for_a_record_nobody_sent_is_ignored() {
    let mut rig = at_rest();
    rig.store(
        1_300,
        StoreEvent::Appended {
            seq: 7,
            journal_len: 10,
        },
    );
    assert_eq!((rig.app.agenda_seq(), rig.app.journal_len()), (0, 0));
}

#[test]
fn the_result_text_is_made_from_the_agenda_and_its_debug_hides_it() {
    let mut rig = Rig::with_list(1, 1_000);
    rig.store(1_100, loaded(agenda_of(&[commit(1, 1)]), 1, 100));
    let mut fx = Vec::new();
    assert!(rig.app.agenda_write_result(id(1), &mut fx));
    assert!(!rig.app.agenda_write_result(id(9), &mut fx), "no such memo");
    let [Effect::Store(StoreCmd::Agenda(AgendaStore::WriteResult(memo, text)))] = &fx[..] else {
        panic!("one write expected: {fx:?}");
    };
    assert_eq!(*memo, id(1));
    assert!(text.as_str().contains("Memo 1"));
    let shown = format!("{fx:?}");
    assert!(
        !shown.contains("Memo 1") && !shown.contains("First point"),
        "{shown}"
    );
}

fn write_indexes(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| {
            matches!(
                e,
                Effect::Store(StoreCmd::Agenda(AgendaStore::WriteIndex(_)))
            )
        })
        .count()
}

#[test]
fn a_load_writes_the_index_again_unless_the_card_already_holds_the_one_it_makes() {
    let utc = UnixSecs::new(1_760_000_000);
    let current = Index::build(&Agenda::new(), utc, &UTC).expect("a date");
    for (held, writes) in [(None, 1), (Some(current.clone()), 0)] {
        let mut rig = Rig::new(boot());
        rig.app.set_utc(Some(utc));
        rig.start(0);
        rig.store(300, StoreEvent::Index(held));
        rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
        rig.frame_done(450);
        let fx = rig.store(500, loaded(Agenda::new(), 0, 0));
        assert_eq!(write_indexes(&fx), writes);
    }
    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
    rig.frame_done(450);
    let fx = rig.store(500, loaded(Agenda::new(), 0, 0));
    assert_eq!(write_indexes(&fx), 0, "no clock, no index");
}

#[test]
fn a_zone_change_builds_the_index_again_or_drops_the_one_held() {
    let zone = |name: &str| crate::settings::ZoneName::parse(name).expect("a zone");
    let change = |rig: &mut Rig, t: u64, name: &str| {
        let ticket = crate::web::Ticket::new(3);
        rig.send(
            t,
            Event::Web(crate::web::WebEvent::Settings {
                ticket,
                change: crate::settings::SettingsChange::SetZone(zone(name)),
            }),
        );
        rig.send(t + 10, Event::SettingsWritten(Ok(())))
    };
    let mut rig = at_rest();
    rig.app.set_utc(Some(UnixSecs::new(1_760_000_000)));
    let fx = change(&mut rig, 2_000, "Europe/Berlin");
    assert_eq!(write_indexes(&fx), 1, "{fx:?}");

    let mut rig = Rig::new(boot());
    rig.start(0);
    rig.store(300, StoreEvent::Index(Some(index())));
    rig.store(400, StoreEvent::ListLoaded { ids: Vec::new() });
    rig.store(450, StoreEvent::AgendaFailed(AgendaFailure::Load));
    let fx = change(&mut rig, 2_000, "Europe/Berlin");
    assert!(rig.app.agenda_index().is_none(), "built for the old zone");
    assert_eq!(loads(&fx), 1, "read again with the agenda");
}

// --- the organise states ------------------------------------------------------------------------------

#[test]
fn the_organise_states_are_built_when_the_agenda_is_here_and_again_with_every_list() {
    let mut rig = Rig::with_list(3, 1_000);
    let entries = vec![
        OrgEntry {
            id: id(3),
            file: StateFile::Queued,
            has_transcript: true,
        },
        OrgEntry {
            id: id(2),
            file: StateFile::Absent,
            has_transcript: true,
        },
        OrgEntry {
            id: id(1),
            file: StateFile::Queued,
            has_transcript: true,
        },
    ];
    rig.store(1_050, StoreEvent::OrgStates(entries.clone()));
    assert_eq!(
        rig.app.org().counts().queued,
        0,
        "memory decides: not before the load"
    );
    rig.store(1_100, loaded(agenda_of(&[commit(1, 1)]), 1, 100));
    let counts = rig.app.org().counts();
    assert_eq!(
        (counts.queued, counts.organised),
        (1, 1),
        "memo 1 committed, memo 3 waits"
    );
    assert!(rig.app.org().workable());
    rig.store(2_000, StoreEvent::OrgStates(vec![entries[0]]));
    assert_eq!(
        rig.app.org().counts().organised,
        0,
        "memo 1 is gone from the card"
    );
}

// --- compaction ----------------------------------------------------------------------------------

fn due() -> u64 {
    K_JOURNAL_COMPACT.get() + 1
}

#[test]
fn the_journal_passing_the_limit_asks_for_a_compaction_at_a_quiet_moment() {
    let mut rig = Rig::with_list(1, 1_000);
    let fx = rig.store(1_100, loaded(agenda_of(&[commit(1, 1)]), 1, due()));
    assert_eq!(compactions(&fx), 1, "{fx:?}");
    let sent = fx
        .iter()
        .find_map(|e| match e {
            Effect::Store(StoreCmd::Agenda(AgendaStore::Compact {
                seq,
                snapshot,
                image,
            })) => Some((*seq, snapshot.clone(), image.clone())),
            _ => None,
        })
        .expect("the compaction");
    assert_eq!(sent.0, 1);
    let lines: Vec<_> = sent.1.as_str().lines().collect();
    assert!(
        lines.first().is_some_and(|l| l.contains("nota-agenda")),
        "a whole snapshot"
    );
    assert!(
        lines.last().is_some_and(|l| l.contains("\"end\"")),
        "with its end line"
    );
    let image = sent.2.expect("the image goes with the snapshot");
    let tie = snapshot_tie(sent.1.as_str().len() as u64, sent.1.as_str().as_bytes()).unwrap();
    let (seq, agenda) = decode_image(image.as_bytes(), tie).expect("tied to that snapshot");
    assert_eq!(seq, 1);
    assert!(agenda.memo(id(1)).is_some());
    let fx = rig.send(1_200, Event::Tick);
    assert_eq!(compactions(&fx), 0, "one at a time");
    rig.store(1_300, StoreEvent::Compacted);
    assert_eq!(rig.app.journal_len(), 0);
}

#[test]
fn a_journal_under_the_limit_is_not_compacted() {
    let mut rig = Rig::with_list(1, 1_000);
    rig.store(
        1_100,
        loaded(agenda_of(&[commit(1, 1)]), 1, K_JOURNAL_COMPACT.get()),
    );
    assert_eq!(compactions(&rig.effects), 0, "past the limit, not at it");
}

#[test]
fn no_compaction_during_a_capture_and_it_follows_the_capture() {
    let mut rig = at_rest();
    rig.long(Button::A, 2_000);
    rig.store(
        2_200,
        StoreEvent::CaptureReady {
            id: id(4),
            started_at: Some(UnixSecs::new(1_760_000_000)),
            free_bytes: 1 << 30,
        },
    );
    rig.audio(2_300, AudioEvent::CaptureStarted);
    assert!(
        rig.app.screen() == Screen::Recording,
        "{:?}",
        rig.app.screen()
    );
    let mut fx = Vec::new();
    rig.app
        .agenda_commit(
            UnixSecs::new(1_760_000_100),
            Src::Voice,
            commit(1, 1).op,
            &mut fx,
        )
        .expect("accepted");
    rig.store(
        2_400,
        StoreEvent::Appended {
            seq: 1,
            journal_len: due(),
        },
    );
    rig.advance_to(4_000);
    assert_eq!(compactions(&rig.effects), 0, "a capture runs");
    rig.audio(
        4_100,
        AudioEvent::CaptureFinished {
            id: id(4),
            samples: 16_000,
            end: crate::recording::CaptureEnd::User,
            kept: false,
        },
    );
    rig.store(
        4_200,
        StoreEvent::ListLoaded {
            ids: vec![id(3), id(2), id(1)],
        },
    );
    assert_eq!(compactions(&rig.effects), 1, "after the capture");
}

#[test]
fn no_compaction_during_a_playback_and_it_follows_the_playback() {
    let mut rig = super::playback::detail();
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    rig.store(2_700, loaded(agenda_of(&[commit(1, 1)]), 1, 100));
    let mut fx = Vec::new();
    rig.app
        .agenda_commit(
            UnixSecs::new(1_760_000_100),
            Src::Voice,
            commit(2, 2).op,
            &mut fx,
        )
        .expect("accepted");
    rig.store(
        2_800,
        StoreEvent::Appended {
            seq: 2,
            journal_len: due(),
        },
    );
    rig.advance_to(4_000);
    assert_eq!(compactions(&rig.effects), 0, "a playback is open");
    rig.long(Button::A, 5_000);
    assert_ne!(rig.app.screen(), Screen::MemoDetail);
    rig.advance_to(6_000);
    assert_eq!(compactions(&rig.effects), 1, "after the playback");
}

#[test]
fn a_failed_compaction_is_not_retried_until_the_journal_grows() {
    let mut rig = Rig::with_list(1, 1_000);
    rig.store(1_100, loaded(agenda_of(&[commit(1, 1)]), 1, due()));
    assert_eq!(compactions(&rig.effects), 1);
    rig.store(1_200, StoreEvent::AgendaFailed(AgendaFailure::Compact));
    rig.advance_to(5_000);
    assert_eq!(compactions(&rig.effects), 1, "no retry of its own");
    let mut fx = Vec::new();
    rig.app
        .agenda_commit(
            UnixSecs::new(1_760_000_100),
            Src::Voice,
            commit(2, 2).op,
            &mut fx,
        )
        .expect("accepted");
    rig.store(
        5_100,
        StoreEvent::Appended {
            seq: 2,
            journal_len: due() + 300,
        },
    );
    assert_eq!(compactions(&rig.effects), 2, "a new record tries again");
}

#[test]
fn nothing_is_compacted_while_a_record_is_on_its_way_to_the_card() {
    let mut rig = at_rest();
    let mut fx = Vec::new();
    rig.app
        .agenda_commit(
            UnixSecs::new(1_760_000_100),
            Src::Voice,
            commit(1, 1).op,
            &mut fx,
        )
        .expect("accepted");
    rig.store(
        1_300,
        StoreEvent::Appended {
            seq: 1,
            journal_len: due(),
        },
    );
    assert_eq!(compactions(&rig.effects), 1);
    rig.store(1_400, StoreEvent::Compacted);
    let mut fx = Vec::new();
    rig.app
        .agenda_commit(
            UnixSecs::new(1_760_000_200),
            Src::Voice,
            commit(2, 2).op,
            &mut fx,
        )
        .expect("accepted");
    rig.advance_to(2_000);
    assert_eq!(
        compactions(&rig.effects),
        1,
        "the record in flight comes first"
    );
}
