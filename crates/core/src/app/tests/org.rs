// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Organising in the application: the queue
//! and the transcript that joins it, the session that is held for it, the memo that is started once
//! the agenda is in memory, the commit that changes memory only when the card has the record, the
//! failures, the hints and the logs.

use super::tx::{answer, joined, on, queued_entry, text};
use super::*;
use crate::agenda::arena::Id;
use crate::agenda::journal::{BodyRow, Op, OriginRow, Record, SourceRow, Src, TaskRow};
use crate::agenda::model::{Agenda, ProjectId, Source, Task, TaskBody, TaskId, When};
use crate::date::CivilDate;
use crate::organise::answer::{OrgOutcome, OrgReason};
use crate::organise::queue::{Entry as OrgEntry, OrgState, StateFile, Stored as OrgStored};
use crate::organise::rounds::{OrgCmd, Wire};
use crate::organise::schema::{
    ChangeDraft, ChangeKind, ChangeMatch, DateOrigin, FollowUp, Round1, TaskDraft,
};
use crate::params::{P_SET_ASIDE, P_TX_AWAKE_MAX, P_TX_RETRY_WAIT};
use crate::transcribe::answer::{Class, NetKind, Problem, Transient};
use crate::transcribe::session::{EndReason, HintKinds, Hints, SkipReason, TxCmd, TxStore};
use crate::web::{NetCmd, NetEvent};

pub(super) const UTC_NOW: i64 = 1_790_000_000;
/// Words the user said and the model wrote: none of them may reach a log.
const SAID: &str = "water the zebra cactus on Friday";
const TITLE: &str = "Cactus watering";
const TASK: &str = "Water the zebra cactus";

pub(super) fn org_entry(n: u32) -> OrgEntry {
    OrgEntry {
        id: id(n),
        file: StateFile::Queued,
        has_transcript: true,
    }
}

fn draft() -> Round1 {
    Round1 {
        language: "en".into(),
        title: TITLE.into(),
        summary: vec!["Plants need water".into()],
        tags: vec![],
        people: vec![],
        projects: vec![],
        events: vec![],
        tasks: vec![TaskDraft {
            title: TASK.into(),
            description: None,
            project: None,
            tags: vec![],
            priority: 0,
            due_date: None,
            due_time: None,
            day_part: None,
            weekend: false,
            date_phrase: None,
            date_origin: DateOrigin::Unknown,
            reminders: vec![],
            repeat: None,
        }],
        changes: vec![],
    }
}

pub(super) fn org_cmds(fx: &[Effect]) -> Vec<OrgCmd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Org(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

fn tx_cmds(fx: &[Effect]) -> Vec<TxCmd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Tx(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn agenda_cmds(fx: &[Effect]) -> Vec<AgendaStore> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Agenda(cmd)) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn appended(fx: &[Effect]) -> Vec<Record> {
    agenda_cmds(fx)
        .into_iter()
        .filter_map(|cmd| match cmd {
            AgendaStore::Append(record) => Some(*record),
            _ => None,
        })
        .collect()
}

pub(super) fn reads(fx: &[Effect]) -> Vec<RecordingId> {
    agenda_cmds(fx)
        .into_iter()
        .filter_map(|cmd| match cmd {
            AgendaStore::ReadMemo(id) => Some(id),
            _ => None,
        })
        .collect()
}

pub(super) fn org_marks(fx: &[Effect]) -> Vec<(RecordingId, OrgStored)> {
    agenda_cmds(fx)
        .into_iter()
        .filter_map(|cmd| match cmd {
            AgendaStore::MarkOrg { id, state, .. } => Some((id, state)),
            _ => None,
        })
        .collect()
}

/// The memos whose done line goes to the store together with their `.OGS` queued line.
pub(super) fn done_queued(fx: &[Effect]) -> Vec<RecordingId> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Tx(TxStore::MarkDoneQueued(id, _, _))) => Some(*id),
            _ => None,
        })
        .collect()
}

fn net_cmds(fx: &[Effect]) -> Vec<NetCmd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Net(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

fn round1_answer(n: u32, draft: Round1) -> Event {
    round1_outcome(n, OrgOutcome::Answer(draft))
}

fn round1_outcome(n: u32, outcome: OrgOutcome<Round1>) -> Event {
    Event::Org(OrgEvent::Answer {
        job: id(n),
        round: 1,
        reply: Box::new(OrgReply::Round1(outcome)),
        usage: crate::usage::Usage::ZERO,
    })
}

fn transient(retry_after: Option<Millis>) -> OrgOutcome<Round1> {
    OrgOutcome::Transient(Transient::http(500, retry_after))
}

pub(super) fn memo_read(n: u32, transcript: Option<&str>) -> StoreEvent {
    StoreEvent::MemoRead {
        id: id(n),
        recorded_at: Some(UnixSecs::new(UTC_NOW - 3_600)),
        transcript: transcript.map(|t| Payload::new(t.to_owned())),
        audio: None,
    }
}

pub(super) fn loaded(agenda: Agenda) -> StoreEvent {
    StoreEvent::AgendaLoaded {
        agenda: LoadedAgenda::new(agenda),
        seq: 0,
        journal_len: 0,
    }
}

pub(super) fn appended_event(seq: u64) -> StoreEvent {
    StoreEvent::Appended {
        seq,
        journal_len: 100,
    }
}

/// A device that woke with the memos `queued` waiting to be organised (their transcripts are on the
/// card) and nothing waiting to be transcribed: the wake trigger starts a session for organising
/// alone. The list is loaded; the agenda is still being asked for.
pub(super) fn woke_with(queued: &[u32]) -> (Rig, Vec<Effect>) {
    let newest = queued.iter().copied().max().unwrap_or(1);
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(Vec::new()));
    rig.store(
        410,
        StoreEvent::OrgStates(queued.iter().copied().map(org_entry).collect()),
    );
    let ids: Vec<_> = (1..=newest).rev().map(id).collect();
    let fx = rig.store(500, StoreEvent::ListLoaded { ids });
    rig.deliver_meta(510);
    (rig, fx)
}

/// The session is online: joined, the clock synced.
pub(super) fn online(rig: &mut Rig) {
    rig.send(3_500, Event::Net(joined()));
    rig.send(4_000, Event::Net(NetEvent::Sync(Ok(()))));
}

/// A session for organising memo 2 with the agenda in memory and the first request out.
fn requested() -> (Rig, Vec<Effect>) {
    let (mut rig, _) = woke_with(&[2]);
    online(&mut rig);
    rig.store(4_100, loaded(Agenda::new()));
    let fx = rig.store(4_200, memo_read(2, Some(SAID)));
    (rig, fx)
}

/// A session for organising memo 2, whose line on the card counts `fails` failed sessions, with the
/// first request out.
fn requested_after(fails: u8) -> (Rig, Vec<Effect>) {
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(Vec::new()));
    let entry = OrgEntry {
        file: StateFile::from(OrgStored::queued(fails)),
        ..org_entry(2)
    };
    rig.store(410, StoreEvent::OrgStates(vec![entry]));
    rig.store(
        500,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    rig.deliver_meta(510);
    online(&mut rig);
    rig.store(4_100, loaded(Agenda::new()));
    let fx = rig.store(4_200, memo_read(2, Some(SAID)));
    (rig, fx)
}

fn timed_out() -> OrgOutcome<Round1> {
    OrgOutcome::Transient(Transient::net(NetKind::Timeout))
}

// --- the shared session ----------------------------------------------------------------------

#[test]
fn a_queued_memo_alone_starts_a_session_and_asks_for_the_agenda() {
    let (rig, fx) = woke_with(&[2]);
    assert_eq!(
        net_cmds(&fx).len(),
        1,
        "the work condition counts the organise queue"
    );
    assert!(rig.app.tx().is_running());
    assert!(
        matches!(rig.app.agenda_state(), AgendaState::Loading(_)),
        "the session asks for the agenda at once"
    );
}

#[test]
fn nothing_queued_for_organising_and_nothing_to_transcribe_starts_no_session() {
    let (_, fx) = woke_with(&[]);
    assert!(net_cmds(&fx).is_empty());
}

#[test]
fn with_organise_off_a_queued_memo_starts_nothing() {
    let mut rig = Rig::new(boot());
    rig.app.set_organise(false);
    rig.app.set_transcription(on());
    rig.start(0);
    rig.store(410, StoreEvent::OrgStates(vec![org_entry(2)]));
    let fx = rig.store(
        500,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    assert!(net_cmds(&fx).is_empty(), "queued memos stay queued");
}

#[test]
fn a_session_does_not_start_for_organising_without_a_key() {
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(TxBoot {
        key_set: false,
        ..on()
    });
    rig.start(0);
    rig.store(410, StoreEvent::OrgStates(vec![org_entry(2)]));
    let fx = rig.store(
        500,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    assert!(net_cmds(&fx).is_empty());
    assert_eq!(rig.app.tx().last_skip(), Some(SkipReason::NoKey));
}

#[test]
fn the_session_is_kept_while_the_agenda_loads_and_organising_starts_when_it_is_here() {
    let (mut rig, _) = woke_with(&[2]);
    online(&mut rig);
    assert!(
        rig.app.tx().is_organising(),
        "no transcription work, but organising holds the session"
    );
    assert!(
        org_cmds(&rig.effects).is_empty() && reads(&rig.effects).is_empty(),
        "nothing starts before the agenda is loaded"
    );
    let fx = rig.store(4_100, loaded(Agenda::new()));
    assert_eq!(reads(&fx), [id(2)], "the transcript is read by the store");
    assert!(
        org_marks(&fx).is_empty(),
        "working is never written to the card"
    );
    assert_eq!(rig.app.org().state(id(2)), OrgState::Working);
}

#[test]
fn the_first_request_carries_the_transcript_and_prints_no_word_of_it() {
    let (rig, fx) = requested();
    let cmds = org_cmds(&fx);
    let [OrgCmd::Send {
        job,
        round,
        wire,
        body,
    }] = &cmds[..]
    else {
        panic!("one request: {fx:?}");
    };
    assert_eq!((*job, *round, *wire), (id(2), 1, Wire::Round1));
    assert!(String::from_utf8_lossy(body).contains(SAID));
    assert!(
        !format!("{fx:?}").contains("zebra"),
        "the transcript's words are not in a printed effect"
    );
    assert_eq!(rig.app.organiser().in_flight(), 1);
}

#[test]
fn a_whole_answer_is_committed_in_one_record_and_applied_when_the_card_has_it() {
    let (mut rig, _) = requested();
    let fx = rig.send(6_000, round1_answer(2, draft()));
    let records = appended(&fx);
    assert_eq!(records.len(), 1, "one record for the whole result");
    assert_eq!(
        (records[0].src, records[0].cmd.as_deref()),
        (Some(Src::Voice), None),
        "a memo's result is the voice's"
    );
    let Op::Commit { memo, outcome } = &records[0].op else {
        panic!("a commit");
    };
    assert_eq!((memo.memo, memo.title.as_str()), (2, TITLE));
    assert_eq!(outcome.tasks.len(), 1);
    assert!(
        rig.app.agenda().expect("loaded").memo(id(2)).is_none(),
        "memory changes only on Appended"
    );
    let fx = rig.store(6_100, appended_event(1));
    let agenda = rig.app.agenda().expect("loaded");
    assert!(agenda.memo(id(2)).is_some());
    assert_eq!(agenda.tasks().len(), 1);
    let cmds = agenda_cmds(&fx);
    assert!(cmds
        .iter()
        .any(|c| matches!(c, AgendaStore::WriteResult(m, _) if *m == id(2))));
    assert!(cmds.iter().any(|c| matches!(c, AgendaStore::WriteIndex(_))));
    assert!(cmds.contains(&AgendaStore::ClearOrg(id(2))));
    assert_eq!(rig.app.org().state(id(2)), OrgState::Organised);
}

#[test]
fn the_session_ends_when_the_last_memo_is_organised() {
    let (mut rig, _) = requested();
    rig.send(6_000, round1_answer(2, draft()));
    let fx = rig.store(6_100, appended_event(1));
    assert!(!rig.app.tx().is_running());
    assert_eq!(rig.app.tx().last_end(), Some(EndReason::Empty));
    assert_eq!(
        org_cmds(&fx),
        [OrgCmd::End],
        "the connections close with the session"
    );
    assert!(
        net_cmds(&fx).is_empty(),
        "the radio waits for the thread that holds a connection: {fx:?}"
    );
    let fx = rig.send(6_150, Event::Org(OrgEvent::Ended));
    assert_eq!(
        net_cmds(&fx),
        [NetCmd::Stop],
        "the radio goes as soon as the thread has closed its connection"
    );
    let fx = rig.send(6_160, Event::Org(OrgEvent::Ended));
    assert!(net_cmds(&fx).is_empty(), "once");
}

#[test]
fn the_radio_stays_up_under_the_org_threads_open_connection_until_it_has_ended() {
    // `esp_tls_conn_destroy` closing a socket after the Wi-Fi netif was destroyed
    // frees a receive buffer through the freed netif; the radio goes down only after `Ended`
    let (mut rig, _) = requested();
    rig.send(6_000, round1_answer(2, draft()));
    let before = rig.effects.len();
    let fx = rig.store(6_100, appended_event(1));
    assert_eq!(org_cmds(&fx), [OrgCmd::End]);
    rig.advance_to(20_000);
    let seen = net_cmds(&rig.effects[before..]);
    assert!(
        seen.is_empty(),
        "no stop before the thread's `Ended`: {seen:?}"
    );
    let fx = rig.send(20_100, Event::Org(OrgEvent::Ended));
    assert_eq!(net_cmds(&fx), [NetCmd::Stop]);
}

// --- a transcript that was just written -----------------------------------------------------

/// A session that transcribes memo 2 and organises it, with the agenda in memory.
fn transcribing() -> Rig {
    transcribing_with(Agenda::new())
}

fn transcribing_with(agenda: Agenda) -> Rig {
    transcribing_with_vocab(agenda, "")
}

fn transcribing_with_vocab(agenda: Agenda, vocab: &str) -> Rig {
    let mut rig = Rig::new(boot());
    rig.app
        .set_vocab(crate::vocab::Vocabulary::from_stored(vocab));
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(vec![queued_entry(2)]));
    rig.store(
        500,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    rig.deliver_meta(510);
    rig.store(600, loaded(agenda));
    online(&mut rig);
    rig
}

#[test]
fn a_stored_transcript_joins_the_organise_queue_and_holds_the_session() {
    let mut rig = transcribing();
    rig.send(8_000, answer(2, text(SAID)));
    let fx = rig.store(8_100, StoreEvent::TranscriptWritten(id(2)));
    assert!(org_marks(&fx).is_empty(), "not a command of its own");
    assert_eq!(
        done_queued(&fx),
        [id(2)],
        "the card learns it at once, in the command of the done line"
    );
    assert!(
        !tx_cmds(&fx).contains(&TxCmd::End),
        "transcribing is over, organising is not"
    );
    assert_eq!(reads(&fx), [id(2)], "the same step starts it");
}

#[test]
fn a_transcript_is_not_queued_without_organise_or_a_key() {
    for (organise, key_set) in [(false, true), (true, false)] {
        let mut rig = transcribing();
        rig.app.set_organise(organise);
        rig.app.tx_cfg.key_set = key_set;
        rig.send(8_000, answer(2, text(SAID)));
        let fx = rig.store(8_100, StoreEvent::TranscriptWritten(id(2)));
        assert!(
            org_marks(&fx).is_empty() && reads(&fx).is_empty(),
            "organise {organise}, key {key_set}"
        );
    }
}

// --- failures --------------------------------------------------------------------------------

#[test]
fn a_failed_append_keeps_the_memo_queued_and_changes_nothing() {
    let (mut rig, _) = requested();
    rig.send(6_000, round1_answer(2, draft()));
    let fx = rig.store(6_100, StoreEvent::AgendaFailed(AgendaFailure::Append));
    assert!(rig.app.agenda().expect("loaded").memo(id(2)).is_none());
    assert_eq!(rig.app.org().state(id(2)), OrgState::Queued);
    assert_eq!(
        org_marks(&fx),
        [(id(2), OrgStored::Queued), (id(2), OrgStored::queued(1))],
        "the line is written again, then the failed session at its end"
    );
    assert!(
        reads(&fx).is_empty(),
        "the memo is not tried again in this session"
    );
    rig.advance_to(6_100 + P_TX_RETRY_WAIT.get() + 100);
    assert_eq!(reads(&rig.effects).len(), 1, "not waited for");
}

/// a refused commit writes the *queued* line again with the failed sessions in a row
/// the memo has, so the rewrite does not clear the count.
#[test]
fn a_refused_commit_writes_the_queued_line_again_with_the_memos_count() {
    let (mut rig, _) = requested();
    rig.send(6_000, round1_answer(2, draft()));
    rig.app.org.set_fails(id(2), 2);
    let on_card = StateFile::Retry(std::num::NonZeroU8::new(2).expect("two"));
    rig.app.org_patch(id(2), on_card, true);
    let fx = rig.store(6_100, StoreEvent::AgendaFailed(AgendaFailure::Append));
    let marks = org_marks(&fx);
    assert_eq!(
        marks.first(),
        Some(&(id(2), OrgStored::queued(2))),
        "the count is kept by the rewrite"
    );
    assert!(
        matches!(marks.last(), Some((_, OrgStored::SetAside(_)))),
        "and the third failed session sets it aside when the session ends: {marks:?}"
    );
}

/// a memo queued after failed sessions is work (the card's file is `Q` with `|f<n>`);
/// a set-aside memo is not, and the boot repair does not touch it.
#[test]
fn a_counted_queued_memo_starts_a_session_and_a_set_aside_memo_does_not() {
    let woke = |file: StateFile| {
        let mut rig = Rig::new(boot());
        rig.app.set_transcription(on());
        rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
        rig.start(0);
        rig.store(400, StoreEvent::TxStates(Vec::new()));
        rig.store(
            410,
            StoreEvent::OrgStates(vec![OrgEntry {
                file,
                ..org_entry(2)
            }]),
        );
        let fx = rig.store(
            500,
            StoreEvent::ListLoaded {
                ids: vec![id(2), id(1)],
            },
        );
        (rig, fx)
    };
    let (mut rig, fx) = woke(StateFile::from(OrgStored::queued(2)));
    assert_eq!(net_cmds(&fx).len(), 1, "a session for the counted memo");
    rig.store(600, loaded(Agenda::new()));
    assert_eq!(rig.app.org().state(id(2)), OrgState::Queued);
    assert_eq!(rig.app.org().fails(id(2)), 2);

    let aside = OrgReason::Transient(crate::transcribe::answer::Class::http(503));
    let (_, fx) = woke(StateFile::SetAside(aside));
    assert!(net_cmds(&fx).is_empty(), "not tried by itself");

    // even listed as a transcript no step mentions, the boot repair leaves it set aside
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(Vec::new()));
    let since = UnixSecs::new(UTC_NOW - 7_200);
    rig.store(
        405,
        StoreEvent::OrgCard(OrgCard {
            since: Some(since),
            unmentioned: vec![(id(2), UnixSecs::new(UTC_NOW - 3_600))],
        }),
    );
    let entry = OrgEntry {
        file: StateFile::SetAside(aside),
        ..org_entry(2)
    };
    rig.store(410, StoreEvent::OrgStates(vec![entry]));
    rig.store(
        500,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    rig.deliver_meta(510);
    rig.frame_done(520);
    let fx = rig.store(600, loaded(Agenda::new()));
    assert_eq!(rig.app.org().state(id(2)), OrgState::SetAside(aside));
    assert!(org_marks(&fx).is_empty() && net_cmds(&fx).is_empty());
}

/// each request of the organiser carries the failed sessions in a row the memo's
/// line held (`fs` of `k=org`).
#[cfg(feature = "fieldlog")]
#[test]
fn a_request_is_noted_with_the_memos_failed_sessions() {
    use crate::fieldlog::{Note, Step};
    let (rig, fx) = requested_after(2);
    assert_eq!(org_cmds(&fx).len(), 1, "the first request is out");
    assert!(
        rig.app.field_notes().contains(&Note::Fails {
            step: Step::Org,
            memo: 2,
            fs: 2
        }),
        "{:?}",
        rig.app.field_notes()
    );
}

/// the refused commit and the memo's way through the queue are notes for the
/// field log (`cl=commit`, `k=q`).
#[cfg(feature = "fieldlog")]
#[test]
fn a_refused_commit_and_the_queue_changes_are_noted_for_the_field_log() {
    use crate::fieldlog::{Note, QueueEv, Step};
    let (mut rig, _) = requested();
    rig.send(6_000, round1_answer(2, draft()));
    rig.store(6_100, StoreEvent::AgendaFailed(AgendaFailure::Append));
    assert!(
        rig.app
            .field_notes()
            .contains(&Note::CommitFailed { memo: 2 }),
        "{:?}",
        rig.app.field_notes()
    );
    assert!(
        rig.app.field_notes().contains(&Note::Queue {
            step: Step::Org,
            memo: 2,
            ev: QueueEv::Skipped
        }),
        "the memo left working without an answer: {:?}",
        rig.app.field_notes()
    );
    rig.advance_to(6_100 + P_TX_RETRY_WAIT.get() + 100);
    assert!(
        !rig.app.field_notes().iter().any(|n| matches!(
            n,
            Note::Queue {
                step: Step::Org,
                memo: 2,
                ev: QueueEv::Taken
            }
        )),
        "not taken again in the session: {:?}",
        rig.app.field_notes()
    );
}

#[test]
fn a_transient_answer_counts_a_try_and_the_session_does_not_wait_for_the_retry() {
    let (mut rig, _) = requested();
    let fx = rig.send(6_000, round1_outcome(2, transient(None)));
    assert!(reads(&fx).is_empty());
    assert_eq!(rig.app.org().state(id(2)), OrgState::Queued);
    assert!(
        !rig.app.tx().is_organising(),
        "a wait for the retry holds nothing"
    );
    assert_eq!(rig.app.org_next_deadline(), None, "and arms no timer");
    rig.advance_to(6_000 + P_TX_RETRY_WAIT.get() + 10);
    assert_eq!(reads(&rig.effects).len(), 1, "tried again at the next wake");
}

#[test]
fn a_retry_after_header_sets_the_wait_of_the_memo_not_of_the_board() {
    let (mut rig, _) = requested();
    rig.send(
        6_000,
        round1_outcome(2, transient(Some(Millis::from_secs(90)))),
    );
    rig.advance_to(6_000 + 90_100);
    assert_eq!(reads(&rig.effects).len(), 1, "not waited for");
}

#[test]
fn tries_used_up_leave_the_memo_queued_and_the_session_ends() {
    let (mut rig, _) = requested();
    let mut t = 6_000;
    for round in 0..3 {
        rig.send(t, round1_outcome(2, transient(None)));
        t += P_TX_RETRY_WAIT.get() + 100;
        if round < 2 {
            rig.advance_to(t);
            rig.store(t, memo_read(2, Some(SAID)));
            t += 100;
        }
    }
    assert_eq!(rig.app.org().state(id(2)), OrgState::Queued, "next session");
    assert!(!rig.app.tx().is_running(), "P_ORG_TRIES per session");
}

#[test]
fn a_memo_the_service_refuses_is_failed_and_the_card_says_why() {
    let (mut rig, _) = requested();
    let fx = rig.send(
        6_000,
        round1_outcome(2, OrgOutcome::MemoPermanent(OrgReason::Refused)),
    );
    assert_eq!(
        rig.app.org().state(id(2)),
        OrgState::Failed(OrgReason::Refused)
    );
    assert_eq!(
        org_marks(&fx),
        [(id(2), OrgStored::Failed(OrgReason::Refused))],
        "only the state line; the transcript stays"
    );
    assert!(!rig.app.tx().is_running(), "the failed memo is no work");
}

#[test]
fn a_service_problem_from_organising_pauses_both_queues_and_ends_the_session() {
    let (mut rig, _) = requested();
    let fx = rig.send(
        6_000,
        round1_outcome(2, OrgOutcome::ServiceProblem(Problem::NoCredit)),
    );
    assert!(
        fx.contains(&Effect::PersistSettings(SettingsChange::TxProblem(Some(
            Problem::NoCredit
        ))))
    );
    assert_eq!(rig.app.tx_config().problem, Some(Problem::NoCredit));
    assert_eq!(
        rig.app.org().state(id(2)),
        OrgState::Queued,
        "the organise queue pauses too"
    );
    assert!(!rig.app.tx().is_running());
    assert_eq!(org_cmds(&fx).last(), Some(&OrgCmd::End));
}

// --- the settings and the limits -------------------------------------------------------------

#[test]
fn organise_switched_off_lets_the_running_memo_finish_and_commit() {
    let (mut rig, _) = requested();
    rig.app.set_organise(false);
    let fx = rig.send(6_000, round1_answer(2, draft()));
    assert_eq!(appended(&fx).len(), 1, "in-flight jobs finish");
}

#[test]
fn organise_switched_off_starts_no_further_memo() {
    let (mut rig, _) = woke_with(&[2, 3]);
    online(&mut rig);
    rig.app.set_organise(false);
    let fx = rig.store(4_100, loaded(Agenda::new()));
    assert!(reads(&fx).is_empty());
}

#[test]
fn the_awake_limit_ends_an_organising_session_and_queues_the_jobs_again() {
    let (mut rig, _) = requested();
    let first = rig
        .app
        .timers
        .get(Timer::Idle)
        .expect("the idle sleep is armed");
    rig.advance_to(first.get() + 500);
    let limit = rig.app.tx_awake_at.expect("armed").get();
    assert_eq!(limit, first.saturating_add(P_TX_AWAKE_MAX).get());
    let before = rig.effects.len();
    rig.advance_to(limit);
    let fx = rig.effects[before..].to_vec();
    assert!(
        org_cmds(&fx).contains(&OrgCmd::Cancel(id(2))) && org_cmds(&fx).contains(&OrgCmd::End),
        "the awake limit covers organising"
    );
    assert_eq!(rig.app.org().state(id(2)), OrgState::Queued);
    assert_eq!(rig.app.tx().last_end(), Some(EndReason::AwakeMax));
}

#[test]
fn a_new_memo_for_transcription_resumes_a_session_that_only_organising_holds() {
    let (mut rig, _) = requested();
    assert!(rig.app.tx().is_organising());
    let mut fx = Vec::new();
    rig.app.tx_recording_kept(at(5_000), id(3), &mut fx);
    rig.app.tx_recording_trigger(at(5_000), &mut fx);
    assert_eq!(
        tx_cmds(&fx),
        [
            TxCmd::Begin,
            super::product_hints(),
            TxCmd::Upload { id: id(3), part: 0 }
        ]
    );
}

// --- hints, deletes, the card, the logs -----------------------------------------------------

fn agenda_with_projects(names: &[(&str, bool)]) -> Agenda {
    let mut agenda = Agenda::new();
    for (i, (name, archived)) in names.iter().enumerate() {
        let now = UnixSecs::new(1_000 + i as i64);
        let project = agenda.add_project(name, "", now).expect("room");
        if *archived {
            agenda.archive_project(project, true, now).expect("exists");
        }
    }
    agenda
}

#[test]
fn the_uploads_carry_the_project_names_newest_first_without_archived_ones() {
    let agenda = agenda_with_projects(&[("Garden", false), ("Taxes", true), ("House", false)]);
    let mut rig = transcribing_with(agenda);
    assert_eq!(
        tx_cmds(&rig.effects),
        [
            TxCmd::Begin,
            TxCmd::Hints(Hints(
                vec![
                    "microNOTA".into(),
                    "Nota".into(),
                    "House".into(),
                    "Garden".into()
                ],
                HintKinds {
                    product: 2,
                    vocab: 0,
                    projects: 2,
                    ..HintKinds::default()
                }
            )),
            TxCmd::Upload { id: id(2), part: 0 }
        ],
        "the names are in place before the first upload"
    );
    assert!(
        !format!("{:?}", rig.effects).contains("Garden"),
        "the item's words are not in a printed effect"
    );
    let again = rig.send(4_400, Event::Tick);
    assert!(tx_cmds(&again).is_empty(), "only when they change");
}

/// the aliases of the projects the hints name go after every project
/// name and are counted apart; an archived project's aliases are not sent.
#[test]
fn the_uploads_carry_the_aliases_after_the_project_names() {
    let mut agenda = agenda_with_projects(&[("Garden", false), ("Taxes", true), ("House", false)]);
    for (name, aliases) in [
        ("Garden", &["Yard", "Greens"][..]),
        ("Taxes", &["Revenue"]),
        ("House", &["Home"]),
    ] {
        let id = agenda.project_by_name(name).expect("made above");
        agenda.set_aliases(id, aliases).expect("free aliases");
    }
    let rig = transcribing_with(agenda);
    assert_eq!(
        tx_cmds(&rig.effects)[1],
        TxCmd::Hints(Hints(
            [
                "microNOTA",
                "Nota",
                "House",
                "Garden",
                "Home",
                "Yard",
                "Greens"
            ]
            .map(String::from)
            .to_vec(),
            HintKinds {
                product: 2,
                vocab: 0,
                projects: 2,
                aliases: 3
            }
        )),
        "names first so the cut takes aliases first; Taxes is archived"
    );
    assert!(
        !format!("{:?}", rig.effects).contains("Yard"),
        "the item's words are not in a printed effect"
    );
}

fn hints_of(fx: &[Effect]) -> Vec<Vec<String>> {
    tx_cmds(fx)
        .into_iter()
        .filter_map(|cmd| match cmd {
            TxCmd::Hints(Hints(names, _)) => Some(names),
            _ => None,
        })
        .collect()
}

#[test]
fn the_hints_hold_the_product_the_vocabulary_and_the_projects_in_that_order() {
    // the order of the hints
    let agenda = agenda_with_projects(&[("microNOTA", false)]);
    let rig = transcribing_with_vocab(agenda, "Vikunja\nE-Ink");
    assert_eq!(
        hints_of(&rig.effects),
        [["microNOTA", "Nota", "Vikunja", "E-Ink"]],
        "once, before the first upload"
    );
}

#[test]
fn a_change_of_the_vocabulary_under_a_running_session_sends_the_hints_again() {
    let agenda = agenda_with_projects(&[("House", false)]);
    let mut rig = transcribing_with_vocab(agenda, "Vikunja");
    let ticket = crate::web::Ticket::new(1);
    let edit = crate::vocab::VocabEdit::Add("E-Ink".into());
    let fx = rig.send(
        5_000,
        Event::Web(crate::web::WebEvent::Vocab { ticket, edit }),
    );
    assert!(
        hints_of(&fx).is_empty(),
        "stored first, applied after the write"
    );
    let fx = rig.send(5_010, Event::SettingsWritten(Ok(())));
    assert_eq!(
        hints_of(&fx),
        [["microNOTA", "Nota", "Vikunja", "E-Ink", "House"]]
    );
    let again = rig.send(5_100, Event::Tick);
    assert!(hints_of(&again).is_empty(), "only when they change");
    let edit = crate::vocab::VocabEdit::Remove("E-Ink".into());
    let ticket = crate::web::Ticket::new(2);
    rig.send(
        5_200,
        Event::Web(crate::web::WebEvent::Vocab { ticket, edit }),
    );
    let fx = rig.send(5_210, Event::SettingsWritten(Ok(())));
    assert_eq!(hints_of(&fx), [["microNOTA", "Nota", "Vikunja", "House"]]);
    assert!(
        !format!("{:?}", rig.effects).contains("Vikunja"),
        "the words are not in a printed effect"
    );
}

#[test]
fn a_deleted_memo_is_forgotten_by_the_organiser() {
    let (mut rig, _) = requested();
    let mut fx = Vec::new();
    rig.app.tx_deleted(id(2), &mut fx);
    assert!(
        org_cmds(&fx).contains(&OrgCmd::Cancel(id(2))),
        "the request is dropped"
    );
    assert_eq!(rig.app.org().state(id(2)), OrgState::NotOrganised);
    let late = rig.send(6_000, round1_answer(2, draft()));
    assert!(appended(&late).is_empty(), "its late answer is discarded");
}

#[test]
fn losing_the_card_stops_the_running_job() {
    let (mut rig, _) = requested();
    rig.store(5_000, StoreEvent::CardLost);
    assert!(!rig.app.organiser().busy());
}

#[test]
fn no_word_of_the_memo_reaches_an_effect_or_an_event_print() {
    let (mut rig, _) = requested();
    rig.send(6_000, round1_answer(2, draft()));
    rig.store(6_100, appended_event(1));
    let printed = format!("{:?}", rig.effects);
    for word in ["zebra", "cactus", "Cactus", "Friday"] {
        assert!(!printed.contains(word), "{word} in {printed}");
    }
    let event = format!(
        "{:?} {:?}",
        round1_answer(2, draft()),
        memo_read(2, Some(SAID))
    );
    assert!(!event.contains("zebra") && !event.contains("Cactus"));
}

#[test]
fn compaction_waits_for_a_commit_in_flight() {
    let (mut rig, _) = requested();
    let fx = rig.send(6_000, round1_answer(2, draft()));
    assert_eq!(appended(&fx).len(), 1);
    rig.app.agenda_books.journal_len = crate::params::K_JOURNAL_COMPACT.get() + 1;
    let fx = rig.send(6_050, Event::Tick);
    assert!(
        !agenda_cmds(&fx)
            .iter()
            .any(|c| matches!(c, AgendaStore::Compact { .. })),
        "no compaction under a session's commit"
    );
    let fx = rig.store(
        6_100,
        StoreEvent::Appended {
            seq: 1,
            journal_len: crate::params::K_JOURNAL_COMPACT.get() + 1,
        },
    );
    assert!(
        agenda_cmds(&fx)
            .iter()
            .any(|c| matches!(c, AgendaStore::Compact { .. })),
        "and it follows when the commit is done"
    );
}

// --- changes, a record in flight, the settings -----------------------------------------------

fn follow_up_event(n: u32, matched: i64) -> Event {
    Event::Org(OrgEvent::Answer {
        job: id(n),
        round: 2,
        reply: Box::new(OrgReply::FollowUp(OrgOutcome::Answer(FollowUp {
            changes: vec![ChangeMatch {
                change: 0,
                matches: vec![matched],
                clear: true,
                possible: vec![matched],
                question: None,
            }],
        }))),
        usage: crate::usage::Usage::ZERO,
    })
}

fn dentist_agenda() -> Agenda {
    let mut agenda = Agenda::new();
    let zone = agenda.intern_zone("UTC").expect("zone");
    let title = agenda.add_text("Call the dentist").expect("text");
    let body = TaskBody {
        due: Some(When {
            date: CivilDate::new(2026, 10, 30).expect("date"),
            clock: None,
            zone,
        }),
        ..TaskBody::new(title, ProjectId::INBOX)
    };
    agenda
        .add_task(|id| Task::new(id, body, Source::Page, UnixSecs::new(1_000)))
        .expect("room");
    agenda
}

fn done_change_draft() -> Round1 {
    Round1 {
        tasks: Vec::new(),
        changes: vec![ChangeDraft {
            kind: ChangeKind::Done,
            phrase: "the dentist call".into(),
            all: false,
            new_date: None,
            new_time: None,
            day_part: None,
            weekend: false,
            date_origin: DateOrigin::Unknown,
        }],
        ..draft()
    }
}

#[test]
fn a_change_takes_the_follow_up_with_the_candidates_of_the_agenda_as_it_is_then() {
    let (mut rig, _) = woke_with(&[2]);
    online(&mut rig);
    rig.store(4_100, loaded(dentist_agenda()));
    rig.store(4_200, memo_read(2, Some("the dentist call is done")));
    let fx = rig.send(6_000, round1_answer(2, done_change_draft()));
    let cmds = org_cmds(&fx);
    let [OrgCmd::Send {
        round, wire, body, ..
    }] = &cmds[..]
    else {
        panic!("the follow-up: {fx:?}");
    };
    assert_eq!(
        (*round, *wire),
        (2, Wire::FollowUp),
        "the follow-up is the second round"
    );
    assert!(
        String::from_utf8_lossy(body).contains("Call the dentist"),
        "the candidate is shown"
    );
    assert!(appended(&fx).is_empty(), "nothing is committed half-way");
    let fx = rig.send(7_000, follow_up_event(2, 1));
    let records = appended(&fx);
    assert_eq!(records.len(), 1);
    let Op::Commit { outcome, .. } = &records[0].op else {
        panic!("a commit");
    };
    assert_eq!(outcome.changes.len(), 1);
    rig.store(7_100, appended_event(1));
    let agenda = rig.app.agenda().expect("loaded");
    assert!(
        agenda.task(TaskId::from_raw(1)).expect("task").done,
        "the change applied to the item as it is"
    );
}

#[test]
fn a_voice_delete_takes_the_task_and_the_question_about_it_is_dropped_with_a_record() {
    use crate::agenda::arena::{List, TextRef};
    use crate::agenda::model::{ItemRef, Pending, Question, QuestionId};
    let mut agenda = dentist_agenda();
    agenda
        .add_question(|question| Question {
            id: question,
            memo: id(9),
            text: TextRef::EMPTY,
            pending: Pending::Reminder {
                item: ItemRef::Task(TaskId::from_raw(1)),
                phrase: TextRef::EMPTY,
            },
            candidates: List::EMPTY,
            answer: None,
            asked: UnixSecs::new(1_000),
            moment: None,
        })
        .expect("room");
    let (mut rig, _) = woke_with(&[2]);
    online(&mut rig);
    rig.store(4_100, loaded(agenda));
    rig.store(4_200, memo_read(2, Some("delete the dentist call")));
    let mut draft = done_change_draft();
    draft.changes[0].kind = ChangeKind::Delete;
    let fx = rig.send(6_000, round1_answer(2, draft));
    let cmds = org_cmds(&fx);
    let [OrgCmd::Send { body, .. }] = &cmds[..] else {
        panic!("the follow-up: {fx:?}");
    };
    assert!(
        String::from_utf8_lossy(body).contains("Open tasks and events:"),
        "a delete looks in tasks and events together"
    );
    let fx = rig.send(7_000, follow_up_event(2, 1));
    let records = appended(&fx);
    let Op::Commit { outcome, .. } = &records[0].op else {
        panic!("a commit");
    };
    assert_eq!(outcome.changes.len(), 1);
    let fx = rig.store(7_100, appended_event(1));
    assert!(
        rig.app
            .agenda()
            .expect("loaded")
            .task(TaskId::from_raw(1))
            .is_none(),
        "the task is gone"
    );
    let dropped: Vec<_> = appended(&fx)
        .into_iter()
        .filter_map(|r| match r.op {
            Op::QuestionDrop { id, .. } => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(
        dropped,
        [QuestionId::from_raw(1).get()],
        "the question about the deleted task is dropped"
    );
}

#[test]
fn a_commit_that_meets_a_record_in_flight_waits_and_is_built_again() {
    let (mut rig, _) = requested();
    let mut fx = Vec::new();
    let other = Op::TaskSet {
        task: TaskRow {
            id: 1,
            body: BodyRow {
                title: "From the page".into(),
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
            source: SourceRow::Page,
            created: 1,
            changed: 1,
            remote_id: String::new(),
            link: None,
        },
    };
    rig.app
        .agenda_commit(UnixSecs::new(UTC_NOW), Src::Voice, other, &mut fx)
        .expect("sent");
    let waiting = rig.send(6_000, round1_answer(2, draft()));
    assert!(
        appended(&waiting).is_empty(),
        "one record in flight at a time"
    );
    let fx = rig.store(6_100, appended_event(1));
    let records = appended(&fx);
    assert_eq!(records.len(), 1, "then the memo's own");
    assert_eq!(records[0].seq, 2);
    let Op::Commit { outcome, .. } = &records[0].op else {
        panic!("a commit");
    };
    assert_eq!(
        outcome.tasks[0].id, 2,
        "built against the agenda that holds the page's task"
    );
    rig.store(6_200, appended_event(2));
    assert_eq!(rig.app.org().state(id(2)), OrgState::Organised);
}

#[test]
fn switching_organise_on_starts_a_session_for_the_memos_that_were_waiting() {
    let mut rig = Rig::new(boot());
    rig.app.set_organise(false);
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(410, StoreEvent::OrgStates(vec![org_entry(2)]));
    rig.store(
        500,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    rig.app.set_organise(true);
    let mut fx = Vec::new();
    rig.app.org_setting(at(600), true, false, &mut fx);
    assert_eq!(
        net_cmds(&fx).len(),
        1,
        "one session starts for the memos that waited"
    );
}

// --- no memo lost between the steps --------------------------------

fn org_since_writes(fx: &[Effect]) -> Vec<UnixSecs> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Stats(StatsStore::OrgSince(at))) => Some(*at),
            _ => None,
        })
        .collect()
}

/// A boot whose card has memo 2 transcribed at `tx_at` with no state file and no result, and says
/// `since` for `orgsince`; the agenda arrives after the list. Returns the effects of the agenda.
fn woke_with_an_unmentioned_transcript(since: Option<UnixSecs>, tx_at: i64) -> (Rig, Vec<Effect>) {
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(Vec::new()));
    rig.store(
        405,
        StoreEvent::OrgCard(OrgCard {
            since,
            unmentioned: vec![(id(2), UnixSecs::new(tx_at))],
        }),
    );
    let lost = OrgEntry {
        file: StateFile::Absent,
        ..org_entry(2)
    };
    rig.store(410, StoreEvent::OrgStates(vec![lost]));
    rig.store(
        500,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    rig.deliver_meta(510);
    rig.frame_done(520);
    let fx = rig.store(600, loaded(Agenda::new()));
    (rig, fx)
}

#[test]
fn a_transcript_no_step_mentions_is_queued_written_and_starts_the_session() {
    let since = UnixSecs::new(UTC_NOW - 7_200);
    let (rig, fx) = woke_with_an_unmentioned_transcript(Some(since), UTC_NOW - 3_600);
    assert_eq!(rig.app.org().state(id(2)), OrgState::Queued);
    assert_eq!(
        org_marks(&fx),
        [(id(2), OrgStored::Queued)],
        "the card learns it, so a reboot does not lose it again"
    );
    assert_eq!(
        net_cmds(&fx).len(),
        1,
        "the wake that found work starts a session"
    );
    assert!(org_since_writes(&fx).is_empty(), "the card had its time");
}

#[test]
fn a_transcript_from_before_organise_went_on_stays_as_it_is() {
    let since = UnixSecs::new(UTC_NOW - 3_600);
    let (rig, fx) = woke_with_an_unmentioned_transcript(Some(since), UTC_NOW - 7_200);
    assert_eq!(rig.app.org().state(id(2)), OrgState::NotOrganised);
    assert!(org_marks(&fx).is_empty() && net_cmds(&fx).is_empty());
}

#[test]
fn nothing_is_repaired_before_the_card_has_answered_or_while_organising_is_off() {
    let (rig, fx) = woke_with_an_unmentioned_transcript(None, UTC_NOW - 3_600);
    assert_eq!(
        org_since_writes(&fx),
        [UnixSecs::new(UTC_NOW)],
        "a card without orgsince gets one: no memo committed, so now"
    );
    assert_eq!(
        rig.app.org().state(id(2)),
        OrgState::NotOrganised,
        "the transcript is older than that guess"
    );

    let mut rig = Rig::new(boot());
    rig.app.set_organise(false);
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(
        405,
        StoreEvent::OrgCard(OrgCard {
            since: Some(UnixSecs::new(1)),
            unmentioned: vec![(id(2), UnixSecs::new(UTC_NOW))],
        }),
    );
    let lost = OrgEntry {
        file: StateFile::Absent,
        ..org_entry(2)
    };
    rig.store(410, StoreEvent::OrgStates(vec![lost]));
    rig.store(500, StoreEvent::ListLoaded { ids: vec![id(2)] });
    rig.deliver_meta(510);
    rig.frame_done(520);
    let fx = rig.store(600, loaded(Agenda::new()));
    assert!(
        org_marks(&fx).is_empty(),
        "no repair before the card answered"
    );
    assert_eq!(rig.app.org().state(id(2)), OrgState::NotOrganised);
}

#[test]
fn an_empty_card_makes_no_orgsince_by_being_looked_at() {
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(405, StoreEvent::OrgCard(OrgCard::default()));
    rig.store(410, StoreEvent::OrgStates(Vec::new()));
    rig.store(500, StoreEvent::ListLoaded { ids: Vec::new() });
    rig.frame_done(520);
    let fx = rig.store(600, loaded(Agenda::new()));
    assert!(org_since_writes(&fx).is_empty());
}

#[test]
fn orgsince_is_made_when_organise_goes_on_and_at_the_first_kept_memo() {
    let mut rig = Rig::new(boot());
    rig.app.set_organise(false);
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(
        405,
        StoreEvent::OrgCard(OrgCard {
            since: Some(UnixSecs::new(5)),
            unmentioned: Vec::new(),
        }),
    );
    rig.app.set_organise(true);
    let mut fx = Vec::new();
    rig.app.org_setting(at(600), true, false, &mut fx);
    assert_eq!(org_since_writes(&fx), [UnixSecs::new(UTC_NOW)]);
    let mut again = Vec::new();
    rig.app.org_setting(at(700), true, true, &mut again);
    assert!(org_since_writes(&again).is_empty(), "only a change counts");

    // a card that never had one: the first kept memo makes it, before the memo's own line
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(405, StoreEvent::OrgCard(OrgCard::default()));
    let mut fx = Vec::new();
    rig.app.tx_recording_kept(at(900), id(1), &mut fx);
    let stamp = fx
        .iter()
        .position(|e| matches!(e, Effect::Store(StoreCmd::Stats(StatsStore::OrgSince(_)))));
    let line = fx
        .iter()
        .position(|e| matches!(e, Effect::Store(StoreCmd::Tx(TxStore::Mark(..)))));
    assert!(
        stamp.is_some() && stamp < line,
        "the time is stored before the memo's state line: {fx:?}"
    );
    let mut second = Vec::new();
    rig.app.tx_recording_kept(at(1_000), id(2), &mut second);
    assert!(org_since_writes(&second).is_empty(), "once");
}

#[test]
fn a_pending_service_problem_stops_organising_with_the_transcription() {
    let (mut rig, _) = woke_with(&[2]);
    online(&mut rig);
    rig.app.tx_cfg.problem = Some(Problem::KeyRejected);
    let fx = rig.store(4_100, loaded(Agenda::new()));
    assert!(reads(&fx).is_empty(), "both queues pause");
}

// --- the outlet's phase after organising ---------------------------------------------

#[test]
fn the_outlet_phase_follows_organising_and_the_organiser_thread_goes_first() {
    use crate::app::{OutletEvent, OutletStore};
    use crate::outlet::answer::Answer;
    use crate::outlet::phase::{Ask, Body, Reply, Request, Sent};

    let mut rig = Rig::new(boot());
    rig.app.set_outlet(super::outlet_phase::settings());
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(Vec::new()));
    rig.store(410, StoreEvent::OrgStates(vec![org_entry(2)]));
    rig.store(450, super::outlet_phase::loaded(1));
    rig.store(500, StoreEvent::ListLoaded { ids: vec![id(2)] });
    online(&mut rig);
    rig.store(4_100, loaded(Agenda::new()));
    rig.store(4_200, memo_read(2, Some(SAID)));
    rig.send(6_000, round1_answer(2, draft()));
    let fx = rig.store(6_100, appended_event(1));
    assert!(rig.app.tx().in_outlet(), "lines wait, so the phase runs");
    assert_eq!(org_cmds(&fx), [OrgCmd::End], "the organiser goes first");
    assert!(
        !super::outlet_phase::orders(&fx)
            .iter()
            .any(|o| matches!(o, OutletStore::Build { .. }))
            && net_cmds(&fx).is_empty(),
        "nothing is built before the thread answered, the radio stays: {fx:?}"
    );
    let fx = rig.send(6_200, Event::Org(OrgEvent::Ended));
    assert_eq!(tx_cmds(&fx), [TxCmd::Begin, super::product_hints()]);
    let builds = super::outlet_phase::orders(&fx);
    let [OutletStore::Build { ask, .. }] = builds.as_slice() else {
        panic!("one build: {fx:?}");
    };
    assert_eq!(*ask, Ask::Delivery { pull: true });
    let request = Request {
        body: Body::new(vec![b'{']),
        events: 4,
        pull: true,
    };
    let fx = rig.store(
        6_300,
        StoreEvent::Outlet(OutletEvent::Built {
            request: Some(request.clone()),
            waiting: 4,
            blocked: false,
        }),
    );
    assert_eq!(tx_cmds(&fx), [TxCmd::Deliver(request)]);
    assert_eq!(rig.app.outlet_waiting(), 4);
    let reply = Reply {
        sent: Sent::Delivery,
        answer: Answer::Delivered(None),
        status: Some(200),
    };
    let fx = rig.send(6_400, Event::Tx(TxEvent::Outlet(reply)));
    let orders = super::outlet_phase::orders(&fx);
    assert!(
        matches!(orders[0], OutletStore::Settle { .. }),
        "{orders:?}"
    );
    assert!(matches!(orders[1], OutletStore::Build { .. }), "{orders:?}");
    rig.store(
        6_450,
        StoreEvent::Outlet(OutletEvent::Settled {
            waiting: 0,
            blocked: false,
        }),
    );
    assert_eq!(
        rig.app.outlet_waiting(),
        0,
        "the status follows the delivery"
    );
    let fx = rig.store(
        6_500,
        StoreEvent::Outlet(OutletEvent::Built {
            request: None,
            waiting: 0,
            blocked: false,
        }),
    );
    assert_eq!(tx_cmds(&fx), [TxCmd::End]);
    assert!(
        org_cmds(&fx).is_empty(),
        "the organiser's end is not sent twice"
    );
    let fx = rig.send(6_600, Event::Tx(TxEvent::Ended));
    assert_eq!(
        net_cmds(&fx),
        [NetCmd::Stop],
        "the radio goes with the session"
    );
    assert_eq!(rig.app.tx().last_end(), Some(EndReason::Empty));
}

// --- the memo's tries, set aside, the wait per memo ---------------------------

#[test]
fn a_timed_out_memo_is_done_for_the_session_and_its_count_is_written_once() {
    let (mut rig, _) = requested();
    let fx = rig.send(40_000, round1_outcome(2, timed_out()));
    assert_eq!(
        org_marks(&fx),
        [(id(2), OrgStored::queued(1))],
        "one line, with the count"
    );
    assert_eq!(rig.app.org().fails(id(2)), 1);
    assert_eq!(rig.app.org().state(id(2)), OrgState::Queued);
    rig.advance_to(40_000 + 3 * P_TX_RETRY_WAIT.get());
    assert_eq!(
        reads(&rig.effects).len(),
        1,
        "not asked again in the session"
    );
    assert!(
        org_marks(&rig.effects).len() == 1,
        "written once, not at the end again"
    );
}

#[test]
fn the_third_session_in_a_row_sets_the_memo_aside_with_its_class() {
    let (mut rig, _) = requested_after(P_SET_ASIDE as u8 - 1);
    let fx = rig.send(40_000, round1_outcome(2, timed_out()));
    let reason = OrgReason::Transient(Class::Net(NetKind::Timeout));
    assert_eq!(rig.app.org().state(id(2)), OrgState::SetAside(reason));
    assert_eq!(org_marks(&fx), [(id(2), OrgStored::SetAside(reason))]);
    rig.advance_to(200_000);
    assert_eq!(reads(&rig.effects).len(), 1, "never tried by itself");
    assert_eq!(
        rig.app.org().state(id(2)),
        OrgState::SetAside(reason),
        "an abort leaves it"
    );
}

#[test]
fn a_memo_that_failed_is_counted_when_its_session_ends_at_once() {
    let (mut rig, _) = requested_after(1);
    let fx = rig.send(6_000, round1_outcome(2, transient(None)));
    assert_eq!(
        org_marks(&fx),
        [(id(2), OrgStored::queued(2))],
        "the session ends with the failure, one more failed session, written once"
    );
}

#[test]
fn a_refused_commit_counts_and_is_not_waited_for() {
    let (mut rig, _) = requested();
    rig.send(6_000, round1_answer(2, draft()));
    rig.store(6_100, StoreEvent::AgendaFailed(AgendaFailure::Append));
    assert_eq!(
        rig.app.org().fails(id(2)),
        1,
        "the failed session is counted"
    );
    assert!(!rig.app.tx().is_organising(), "the failed session is over");
    rig.advance_to(6_100 + P_TX_RETRY_WAIT.get() + 100);
    assert_eq!(reads(&rig.effects).len(), 1, "tried again at the next wake");
}

#[test]
fn a_thread_that_ends_under_the_session_counts_and_the_memo_goes_again_at_the_next_wake() {
    let (mut rig, _) = requested();
    let fx = rig.send(5_000, Event::Org(OrgEvent::Ended));
    assert!(reads(&fx).is_empty());
    assert_eq!(
        rig.app.org().fails(id(2)),
        1,
        "the failed session is counted"
    );
    assert_eq!(rig.app.org().state(id(2)), OrgState::Queued);
    rig.advance_to(5_000 + P_TX_RETRY_WAIT.get() + 100);
    assert_eq!(reads(&rig.effects).len(), 1, "not after a wait");
}

#[test]
fn a_failed_memo_arms_no_deadline_because_its_session_ends() {
    let (mut rig, _) = requested();
    rig.send(6_000, round1_outcome(2, transient(None)));
    assert_eq!(rig.app.org_next_deadline(), None);
    rig.advance_to(6_000 + P_TX_RETRY_WAIT.get() + 100);
    assert_eq!(reads(&rig.effects).len(), 1, "the memo did not start again");
}
