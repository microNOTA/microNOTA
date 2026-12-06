// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The store's part of the outlet's events: what a list load finishes after a power
//! cut, which recordings it reports, and what each order does.

use nota_core::agenda::journal::{Op, ProjectRow, Record};
use nota_core::outlet::answer::Problem;
use nota_core::outlet::line::{Entry, Fact, Src};
use nota_core::outlet::state::Note;
use nota_core::outlet::wire::EventKind;
use nota_core::wav::encode_header;

use super::*;
use crate::memvfs::MemVfs;
use crate::outbox::{OUTBOX_PATH, STATE_PATH};

const T: i64 = 1_793_541_731;

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("a number")
}

fn card_with(ids: &[u32]) -> MemVfs {
    let card = MemVfs::new();
    for &n in ids {
        let mut bytes = encode_header(32_000).to_vec();
        bytes.resize(44 + 32_000, 0);
        card.put(&format!("{}/R{n:07}.WAV", nota_core::card_root!()), &bytes);
    }
    card
}

fn library(card: &MemVfs) -> Library<MemVfs> {
    let mut lib = Library::new(card.clone());
    lib.scan().expect("a scan");
    lib
}

fn memo_line(kind: EventKind, memo: u32, fact: Fact) -> Entry {
    Entry::event(
        kind,
        Src::Memo(memo, fact),
        UnixSecs::new(T),
        Some(memo),
        format!(r#"{{"memo":{memo}}}"#),
    )
}

fn task_line(j: u64) -> Entry {
    Entry::event(
        EventKind::TaskChanged,
        Src::Journal(j),
        UnixSecs::new(T),
        None,
        format!(r#"{{"j":{j}}}"#),
    )
}

fn open_at(card: &MemVfs) -> Opened {
    let mut lib = library(card);
    open(&mut lib, UnixSecs::new(T + 100), Epoch(7), &mut || {}).expect("opens")
}

fn append(card: &MemVfs, lines: Vec<Entry>, jseq: Option<u64>, rec: Option<u32>) {
    let mut lib = library(card);
    let mut opened = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {}).expect("opens");
    let cmd = OutletStore::Append { lines, jseq, rec };
    let answer = run(&mut opened.outbox, &mut lib, &cmd, Epoch(7));
    assert!(
        matches!(answer, Some(OutletEvent::Written { .. })),
        "{answer:?}"
    );
}

fn start(card: &MemVfs, jseq: u64) {
    let mut lib = library(card);
    let mut opened = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {}).expect("opens");
    run(
        &mut opened.outbox,
        &mut lib,
        &OutletStore::Start { jseq },
        Epoch(7),
    );
}

fn waiting(opened: &Opened) -> Vec<(Kind, Option<u32>)> {
    opened
        .outbox
        .index()
        .iter()
        .map(|i| (i.kind(), i.memo()))
        .collect()
}

#[test]
fn a_card_that_never_had_an_outlet_has_nothing_to_say_and_nothing_is_written() {
    let card = card_with(&[1, 2]);
    let opened = open_at(&card);
    assert!(!opened.outbox.exists());
    assert_eq!(opened.fold_to, None);
    assert!(card.contents(STATE_PATH).is_none() && card.contents(OUTBOX_PATH).is_none());
}

#[test]
fn start_sets_the_marks_to_now_and_the_next_load_folds_to_them() {
    let card = card_with(&[1, 2, 3]);
    start(&card, 9);
    let opened = open_at(&card);
    assert_eq!(opened.fold_to, Some(9));
    let OutletEvent::Loaded {
        jseq,
        rec,
        waiting,
        fresh,
        ..
    } = opened.event
    else {
        panic!("loaded");
    };
    assert_eq!((jseq, rec, waiting), (9, 3, 0));
    assert!(fresh.is_empty());
}

#[test]
fn the_recordings_above_rec_without_a_line_are_reported() {
    let card = card_with(&[1, 2]);
    start(&card, 1);
    card.put(
        &format!("{}/R0000003.WAV", nota_core::card_root!()),
        &card
            .contents(&format!("{}/R0000001.WAV", nota_core::card_root!()))
            .unwrap(),
    );
    card.put(
        &format!("{}/R0000004.WAV", nota_core::card_root!()),
        &card
            .contents(&format!("{}/R0000001.WAV", nota_core::card_root!()))
            .unwrap(),
    );
    append(
        &card,
        vec![memo_line(EventKind::MemoRecorded, 4, Fact::Recorded)],
        None,
        None,
    );
    let OutletEvent::Loaded { fresh, .. } = open_at(&card).event else {
        panic!("loaded");
    };
    let ids: Vec<u32> = fresh.iter().map(|f| f.id.number()).collect();
    assert_eq!(ids, [3], "4 has its line, 1 and 2 are below rec");
    assert_eq!(fresh[0].length_s, 1);
}

fn transcript(card: &MemVfs, memo: u32) {
    card.put(
        &format!("{}/R{memo:07}.TXT", nota_core::card_root!()),
        b"words",
    );
}

#[test]
fn a_transcript_line_without_its_transcript_is_dropped_and_one_with_it_stays() {
    let card = card_with(&[1, 2]);
    start(&card, 1);
    append(
        &card,
        vec![memo_line(EventKind::MemoTranscribed, 1, Fact::Transcribed)],
        None,
        None,
    );
    assert!(
        waiting(&open_at(&card)).is_empty(),
        "the change did not happen"
    );

    let card = card_with(&[1, 2]);
    start(&card, 1);
    transcript(&card, 1);
    append(
        &card,
        vec![memo_line(EventKind::MemoTranscribed, 1, Fact::Transcribed)],
        None,
        None,
    );
    assert_eq!(waiting(&open_at(&card)), [(Kind::MemoTranscribed, Some(1))]);
}

#[test]
fn only_the_last_line_can_be_a_leftover() {
    let card = card_with(&[1, 2]);
    start(&card, 1);
    append(
        &card,
        vec![
            memo_line(EventKind::MemoTranscribed, 1, Fact::Transcribed),
            task_line(2),
        ],
        None,
        None,
    );
    assert_eq!(
        waiting(&open_at(&card)).len(),
        2,
        "an older line of a number used again is not taken for one"
    );
}

#[test]
fn a_delete_line_whose_recording_still_exists_is_dropped_and_a_journal_one_stays() {
    let card = card_with(&[1, 2]);
    start(&card, 1);
    append(
        &card,
        vec![memo_line(EventKind::MemoDeleted, 2, Fact::Deleted)],
        None,
        None,
    );
    assert!(waiting(&open_at(&card)).is_empty());

    // a memo with a result is deleted by its record, which is the commit point
    let card = card_with(&[1, 2]);
    start(&card, 1);
    let mut line = memo_line(EventKind::MemoDeleted, 2, Fact::Deleted);
    line.src = Src::Journal(5);
    append(&card, vec![line], Some(5), None);
    assert_eq!(waiting(&open_at(&card)), [(Kind::MemoDeleted, Some(2))]);
}

#[test]
fn a_delete_line_whose_recording_is_gone_withdraws_the_memos_other_lines() {
    let card = card_with(&[1, 2]);
    start(&card, 1);
    append(
        &card,
        vec![memo_line(EventKind::MemoRecorded, 2, Fact::Recorded)],
        None,
        None,
    );
    append(
        &card,
        vec![memo_line(EventKind::MemoDeleted, 2, Fact::Deleted)],
        None,
        None,
    );
    let mut card = card;
    card.remove(&format!("{}/R0000002.WAV", nota_core::card_root!()))
        .expect("removed");
    assert_eq!(
        waiting(&open_at(&card)),
        [(Kind::MemoDeleted, Some(2))],
        "the removal happened"
    );
}

#[test]
fn a_withdrawal_follows_the_highest_recording_down() {
    let card = card_with(&[1, 2, 3]);
    start(&card, 1);
    append(
        &card,
        vec![memo_line(EventKind::MemoRecorded, 3, Fact::Recorded)],
        None,
        Some(3),
    );
    let mut lib = library(&card);
    let mut opened = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {}).expect("opens");
    // the library still lists the file the store has just deleted
    run(
        &mut opened.outbox,
        &mut lib,
        &OutletStore::Withdraw(id(3)),
        Epoch(7),
    );
    assert!(opened.outbox.index().is_empty());
    assert_eq!(
        opened.outbox.state().rec,
        2,
        "the next recording is 3 again"
    );
    // a lower memo going does not lower it
    run(
        &mut opened.outbox,
        &mut lib,
        &OutletStore::Withdraw(id(1)),
        Epoch(7),
    );
    assert_eq!(opened.outbox.state().rec, 2);
}

#[test]
fn a_card_error_is_answered_with_failed_and_counts_nothing() {
    let card = card_with(&[1]);
    start(&card, 1);
    let mut lib = library(&card);
    let mut opened = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {}).expect("opens");
    card.cut_power();
    let cmd = OutletStore::Append {
        lines: vec![task_line(2)],
        jseq: Some(2),
        rec: None,
    };
    assert_eq!(
        run(&mut opened.outbox, &mut lib, &cmd, Epoch(7)),
        Some(OutletEvent::Failed)
    );
    assert_eq!(opened.outbox.state().jseq, 1);
}

fn project(seq: u64) -> Record {
    Record {
        seq,
        at: T + seq as i64,
        src: None,
        cmd: None,
        op: Op::ProjectSet {
            project: ProjectRow {
                id: seq as u32 + 1,
                title: format!("P{seq}"),
                description: String::new(),
                aliases: Vec::new(),
                parent: None,
                archived: false,
                order: 1,
                changed: 1,
                link: None,
            },
        },
    }
}

#[test]
fn the_agenda_is_folded_up_to_the_mark_and_the_rest_is_the_tail() {
    let mut card = card_with(&[]);
    for seq in 1..=4 {
        crate::agenda::append(&mut card, &project(seq)).expect("a record");
    }
    let (all, tail, ..) = crate::agenda::load_folded_to(&mut card, None, &mut || {}).unwrap();
    assert_eq!((all.seq, tail.len()), (4, 0));
    let (head, tail, ..) = crate::agenda::load_folded_to(&mut card, Some(2), &mut || {}).unwrap();
    assert_eq!(head.seq, 2);
    assert_eq!(tail.iter().map(|r| r.seq).collect::<Vec<_>>(), [3, 4]);
    let (head, tail, ..) = crate::agenda::load_folded_to(&mut card, Some(9), &mut || {}).unwrap();
    assert_eq!((head.seq, tail.len()), (4, 0), "a mark beyond the journal");
    assert_eq!(crate::agenda::last_seq(&mut card).unwrap(), 4);
}

// --- the outlet phase's orders ---------------------------------------------

fn build_order(ask: Ask) -> OutletStore {
    OutletStore::Build {
        ask,
        device: "nota".into(),
        sent: UnixSecs::new(T + 10),
    }
}

fn settle_order(sent: Sent, class: Class, status: Option<u16>) -> OutletStore {
    OutletStore::Settle {
        settle: Settle {
            sent,
            class,
            status,
        },
        at: UnixSecs::new(T + 20),
    }
}

/// The store with `n` task lines in the outbox, ready to be asked.
fn with_lines(n: u64) -> (MemVfs, Library<MemVfs>, Outbox) {
    let card = card_with(&[1]);
    let lines = (1..=n).map(task_line).collect();
    append(&card, lines, Some(n), Some(1));
    let mut lib = library(&card);
    let opened = open(&mut lib, UnixSecs::new(T + 100), Epoch(7), &mut || {}).expect("opens");
    (card, lib, opened.outbox)
}

fn built(answer: Option<OutletEvent>) -> (Option<Request>, u32, bool) {
    let Some(OutletEvent::Built {
        request,
        waiting,
        blocked,
    }) = answer
    else {
        panic!("a built answer: {answer:?}");
    };
    (request, waiting, blocked)
}

#[test]
fn a_build_gives_the_next_request_and_the_answer_takes_its_lines_out() {
    let (_card, mut lib, mut outbox) = with_lines(3);
    let ask = build_order(Ask::Delivery { pull: true });
    let (request, waiting, blocked) = built(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    let request = request.expect("a request");
    assert_eq!(
        (request.events, request.pull, waiting, blocked),
        (3, true, 3, false)
    );
    assert!(String::from_utf8_lossy(request.body.as_bytes()).contains("\"pull\""));
    assert_eq!(outbox.waiting(), 3, "building changes nothing on the card");

    let ok = settle_order(Sent::Delivery, Class::Delivered, Some(200));
    let answer = run(&mut outbox, &mut lib, &ok, Epoch(7));
    assert_eq!(
        answer,
        Some(OutletEvent::Settled {
            waiting: 0,
            blocked: false
        }),
        "the app learns the count"
    );
    let state = outbox.state();
    assert!(
        state.last.delivery.is_some() && state.last.pull.is_some(),
        "the pull rode along"
    );
    let (request, waiting, _) = built(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    assert!((request.is_none(), waiting) == (true, 0), "nothing is left");
}

#[test]
fn a_list_reload_while_a_request_is_out_keeps_what_its_answer_marks() {
    let (card, mut lib, mut outbox) = with_lines(3);
    let ask = build_order(Ask::Delivery { pull: false });
    assert!(built(run(&mut outbox, &mut lib, &ask, Epoch(7)))
        .0
        .is_some());
    // a recording is kept: the list loads again and opens the outbox anew
    let mut reopened = open_at(&card).outbox;
    let ok = settle_order(Sent::Delivery, Class::Delivered, Some(200));
    let mut lost = open_at(&card).outbox;
    let _ = run(&mut lost, &mut lib, &ok, Epoch(7));
    assert_eq!(lost.waiting(), 3, "without it the answer marks nothing");
    reopened.inherit_flight(&mut outbox);
    let answer = run(&mut reopened, &mut lib, &ok, Epoch(7));
    assert_eq!(
        answer,
        Some(OutletEvent::Settled {
            waiting: 0,
            blocked: false
        })
    );
}

#[test]
fn a_request_that_failed_leaves_the_lines_and_a_problem_stops_the_next_build() {
    let (_card, mut lib, mut outbox) = with_lines(2);
    let ask = build_order(Ask::Delivery { pull: false });
    built(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    let again = settle_order(Sent::Delivery, Class::TryAgain, Some(503));
    let answer = run(&mut outbox, &mut lib, &again, Epoch(7));
    assert_eq!(
        answer,
        Some(OutletEvent::Settled {
            waiting: 2,
            blocked: false
        })
    );
    let (request, ..) = built(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    assert_eq!(request.expect("the same lines").events, 2);

    let token = settle_order(Sent::Delivery, Class::Problem(Problem::Token), Some(401));
    let answer = run(&mut outbox, &mut lib, &token, Epoch(7));
    assert_eq!(
        answer,
        Some(OutletEvent::Settled {
            waiting: 2,
            blocked: true
        }),
        "a blocked answer still reports the waiting count"
    );
    let (request, waiting, blocked) = built(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    assert!(
        request.is_none() && waiting == 2 && blocked,
        "no body while a problem is kept"
    );
    let pull = build_order(Ask::Pull);
    let (request, ..) = built(run(&mut outbox, &mut lib, &pull, Epoch(7)));
    assert!(request.is_none(), "nor a pull");
}

#[test]
fn a_pull_alone_is_built_and_noted_when_answered() {
    let (_card, mut lib, mut outbox) = with_lines(0);
    let (request, ..) = built(run(
        &mut outbox,
        &mut lib,
        &build_order(Ask::Pull),
        Epoch(7),
    ));
    let request = request.expect("a pull");
    assert_eq!((request.events, request.pull), (0, true));
    let ok = settle_order(Sent::Pull, Class::Delivered, Some(200));
    run(&mut outbox, &mut lib, &ok, Epoch(7));
    assert!(outbox.state().last.pull.is_some());
    assert!(
        outbox.state().last.delivery.is_none(),
        "a pull is no delivery"
    );
}

#[test]
fn a_pull_that_met_a_problem_stops_the_deliveries_and_one_to_try_again_changes_nothing() {
    let (_card, mut lib, mut outbox) = with_lines(1);
    built(run(
        &mut outbox,
        &mut lib,
        &build_order(Ask::Pull),
        Epoch(7),
    ));
    let again = settle_order(Sent::Pull, Class::TryAgain, None);
    run(&mut outbox, &mut lib, &again, Epoch(7));
    assert!(!outbox.state().is_blocked());
    built(run(
        &mut outbox,
        &mut lib,
        &build_order(Ask::Pull),
        Epoch(7),
    ));
    let gone = settle_order(Sent::Pull, Class::Problem(Problem::NotFound), Some(404));
    run(&mut outbox, &mut lib, &gone, Epoch(7));
    assert!(outbox.state().is_blocked());
}

#[test]
fn lines_that_hold_no_event_are_taken_out_and_the_next_batch_is_built() {
    let (_card, mut lib, mut outbox) = with_lines(1);
    let silent = Entry::event(
        EventKind::MemoRecorded,
        Src::Memo(1, Fact::Recorded),
        UnixSecs::new(T),
        Some(1),
        "null".to_string(),
    );
    let marks = Marks {
        jseq: Some(2),
        rec: None,
    };
    outbox
        .append(lib.vfs_mut(), &[silent], marks, Epoch(7))
        .expect("appended");
    let ask = build_order(Ask::Delivery { pull: false });
    let (request, ..) = built(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    let request = request.expect("the task's line");
    assert_eq!(request.events, 1);
}

#[test]
fn a_card_that_fails_while_building_is_a_build_failure_and_the_outbox_is_unchanged() {
    let (card, mut lib, mut outbox) = with_lines(2);
    card.put(OUTBOX_PATH, b"garbage");
    let ask = build_order(Ask::Delivery { pull: false });
    let answer = run(&mut outbox, &mut lib, &ask, Epoch(7));
    assert_eq!(answer, Some(OutletEvent::BuildFailed));
    assert_eq!(outbox.waiting(), 2);
}

#[test]
fn a_settle_without_a_build_and_a_tidy_are_harmless() {
    let (_card, mut lib, mut outbox) = with_lines(2);
    let ok = settle_order(Sent::Delivery, Class::Delivered, Some(200));
    let answer = run(&mut outbox, &mut lib, &ok, Epoch(7));
    assert!(
        matches!(answer, Some(OutletEvent::Settled { waiting: 2, .. })),
        "{answer:?}"
    );
    assert_eq!(
        run(&mut outbox, &mut lib, &OutletStore::Tidy, Epoch(7)),
        None
    );
}

#[test]
fn a_batch_of_nothing_but_lines_without_an_event_is_discarded_and_nothing_is_built() {
    let (_card, mut lib, mut outbox) = with_lines(0);
    let silent = Entry::event(
        EventKind::MemoRecorded,
        Src::Memo(1, Fact::Recorded),
        UnixSecs::new(T),
        Some(1),
        "null".to_string(),
    );
    let marks = Marks {
        jseq: Some(1),
        rec: None,
    };
    outbox
        .append(lib.vfs_mut(), &[silent], marks, Epoch(7))
        .expect("appended");
    assert_eq!(outbox.waiting(), 1);
    let ask = build_order(Ask::Delivery { pull: false });
    let (request, waiting, _) = built(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    assert!(
        request.is_none() && waiting == 0,
        "the line left the outbox"
    );
}

fn status_of_answer(answer: Option<OutletEvent>) -> (u32, bool, Note) {
    let Some(OutletEvent::Status {
        waiting,
        blocked,
        note,
    }) = answer
    else {
        panic!("a status answer: {answer:?}");
    };
    (waiting, blocked, note)
}

/// A delivery refused with a bad token, then one delivered, leaves the outbox with `n` lines, a
/// problem and a last delivery.
fn blocked_outbox(n: u64) -> (MemVfs, Library<MemVfs>, Outbox) {
    let (card, mut lib, mut outbox) = with_lines(n);
    let ask = build_order(Ask::Delivery { pull: false });
    built(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    let token = settle_order(Sent::Delivery, Class::Problem(Problem::Token), Some(401));
    run(&mut outbox, &mut lib, &token, Epoch(7));
    (card, lib, outbox)
}

#[test]
fn the_status_is_the_count_the_block_and_the_second_line() {
    let (_card, mut lib, mut outbox) = blocked_outbox(2);
    let (waiting, blocked, note) =
        status_of_answer(run(&mut outbox, &mut lib, &OutletStore::Status, Epoch(7)));
    assert_eq!((waiting, blocked), (2, true));
    assert_eq!(note, Note::Problem(Problem::Token));
    // a delivered request moves the second line to the last delivery
    let (_card, mut lib, mut outbox) = with_lines(1);
    let ask = build_order(Ask::Delivery { pull: false });
    built(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    let ok = settle_order(Sent::Delivery, Class::Delivered, Some(200));
    run(&mut outbox, &mut lib, &ok, Epoch(7));
    let (waiting, blocked, note) =
        status_of_answer(run(&mut outbox, &mut lib, &OutletStore::Status, Epoch(7)));
    assert_eq!((waiting, blocked), (0, false));
    assert!(matches!(
        note,
        Note::Last {
            class: Class::Delivered,
            ..
        }
    ));
}

#[test]
fn clear_empties_the_outbox_and_keeps_the_problem_and_the_last_results() {
    let (card, mut lib, mut outbox) = blocked_outbox(3);
    let clear = OutletStore::Clear {
        outbox: true,
        problem: false,
    };
    let (waiting, blocked, note) = status_of_answer(run(&mut outbox, &mut lib, &clear, Epoch(7)));
    assert_eq!(
        (waiting, blocked),
        (0, true),
        "a cleared outbox has nothing waiting and stays blocked by its problem"
    );
    assert_eq!(note, Note::Problem(Problem::Token));
    // the card says so too: a reload finds nothing waiting and the problem still kept
    let reopened = open_at(&card);
    assert_eq!(reopened.outbox.waiting(), 0);
    assert!(reopened.outbox.state().is_blocked());
}

#[test]
fn clearing_the_problem_leaves_the_lines_and_lets_the_next_build_through() {
    let (card, mut lib, mut outbox) = blocked_outbox(2);
    let forget = OutletStore::Clear {
        outbox: false,
        problem: true,
    };
    let (waiting, blocked, note) = status_of_answer(run(&mut outbox, &mut lib, &forget, Epoch(7)));
    assert_eq!((waiting, blocked), (2, false));
    assert!(
        !matches!(note, Note::Problem(_)),
        "the second line moves on: {note:?}"
    );
    assert!(!open_at(&card).outbox.state().is_blocked());
    let ask = build_order(Ask::Delivery { pull: false });
    let (request, ..) = built(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    assert_eq!(request.expect("the same lines").events, 2);
}

#[test]
fn an_outbox_the_card_does_not_have_is_never_made_by_a_clear_or_a_status() {
    let card = card_with(&[1]);
    let mut lib = library(&card);
    let mut opened = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {}).expect("opens");
    for cmd in [
        OutletStore::Clear {
            outbox: true,
            problem: true,
        },
        OutletStore::Status,
    ] {
        let answer = run(&mut opened.outbox, &mut lib, &cmd, Epoch(7));
        assert_eq!(status_of_answer(answer), (0, false, Note::None));
    }
    assert!(!opened.outbox.exists(), "nothing was written for it");
    assert!(
        card.contents(OUTBOX_PATH).is_none() && card.contents(STATE_PATH).is_none(),
        "no file on the card"
    );
}

// --- the commands of a pull ----------------------------------------------------

fn applied(batch: &str, index: u32) -> OutletStore {
    OutletStore::Command(CommandStore::Applied {
        batch: batch.to_owned(),
        index,
    })
}

fn results_line() -> Entry {
    Entry::results(UnixSecs::new(T), r#"{"kind":"command.result"}"#.to_owned())
}

fn done(batch: &str, done: bool) -> OutletStore {
    OutletStore::Command(CommandStore::Done {
        batch: batch.to_owned(),
        lines: vec![results_line()],
        done,
    })
}

#[test]
fn an_applied_command_moves_the_mark_and_the_next_load_tells_it() {
    let card = card_with(&[1]);
    start(&card, 1);
    let mut lib = library(&card);
    let mut opened = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {}).expect("opens");
    for index in [0, 1] {
        let cmd = applied("b-4", index);
        assert!(run(&mut opened.outbox, &mut lib, &cmd, Epoch(7)).is_none());
    }
    let OutletEvent::Loaded { cmd, .. } = open_at(&card).event else {
        panic!("a load");
    };
    let mark = cmd.expect("a mark");
    assert_eq!((mark.batch.as_str(), mark.i), ("b-4", 1));
}

#[test]
fn a_done_batch_writes_its_lines_and_names_the_batch_for_the_next_pull() {
    let card = card_with(&[1]);
    start(&card, 1);
    let mut lib = library(&card);
    let mut opened = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {}).expect("opens");
    run(&mut opened.outbox, &mut lib, &applied("b-4", 0), Epoch(7));
    let answer = run(&mut opened.outbox, &mut lib, &done("b-4", true), Epoch(7));
    assert!(
        matches!(answer, Some(OutletEvent::Settled { waiting: 1, .. })),
        "{answer:?}"
    );
    let reopened = open_at(&card);
    let state = reopened.outbox.state();
    assert_eq!(state.pull_after(), Some("b-4"));
    assert!(state.cmd.is_none(), "the mark is forgotten with the batch");
    assert_eq!(waiting(&reopened), [(Kind::CommandResult, None)]);
}

#[test]
fn a_batch_that_is_not_done_keeps_its_mark_and_names_nothing() {
    let card = card_with(&[1]);
    start(&card, 1);
    let mut lib = library(&card);
    let mut opened = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {}).expect("opens");
    run(&mut opened.outbox, &mut lib, &applied("b-4", 49), Epoch(7));
    run(&mut opened.outbox, &mut lib, &done("b-4", false), Epoch(7));
    let reopened = open_at(&card);
    let state = reopened.outbox.state();
    assert_eq!(state.pull_after(), None);
    assert!(state.was_applied("b-4", 49));
    assert_eq!(waiting(&reopened).len(), 1);
}

#[test]
fn an_outbox_the_card_does_not_have_is_never_made_by_a_command() {
    let card = card_with(&[1]);
    let mut lib = library(&card);
    let mut opened = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {}).expect("opens");
    for cmd in [applied("b-4", 0), done("b-4", true)] {
        assert!(run(&mut opened.outbox, &mut lib, &cmd, Epoch(7)).is_none());
    }
    assert!(card.contents(OUTBOX_PATH).is_none() && card.contents(STATE_PATH).is_none());
}

// --- Send test --------------------------------------------------------

fn settled(answer: Option<OutletEvent>) -> (u32, bool) {
    let Some(OutletEvent::Settled { waiting, blocked }) = answer else {
        panic!("a settled answer: {answer:?}");
    };
    (waiting, blocked)
}

#[test]
fn a_test_that_passes_lifts_a_problem_and_a_failed_one_leaves_or_sets_it() {
    let (_card, mut lib, mut outbox) = blocked_outbox(2);
    // a try again says nothing, a refusal keeps the problem (replaced by its own)
    let again = settle_order(Sent::Test, Class::TryAgain, None);
    assert_eq!(
        settled(run(&mut outbox, &mut lib, &again, Epoch(7))),
        (2, true)
    );
    let refused = settle_order(Sent::Test, Class::Problem(Problem::NotFound), Some(404));
    assert_eq!(
        settled(run(&mut outbox, &mut lib, &refused, Epoch(7))),
        (2, true)
    );
    assert_eq!(outbox.state().note(), Note::Problem(Problem::NotFound));
    // a pass lifts it; the lines stay for the deliveries that follow
    let pass = settle_order(Sent::Test, Class::Delivered, Some(200));
    assert_eq!(
        settled(run(&mut outbox, &mut lib, &pass, Epoch(7))),
        (2, false)
    );
    assert!(!matches!(outbox.state().note(), Note::Problem(_)));
}

#[test]
fn a_test_is_no_delivery_it_keeps_the_request_in_flight_and_the_last_result() {
    let (_card, mut lib, mut outbox) = with_lines(2);
    let ask = build_order(Ask::Delivery { pull: false });
    built(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    assert!(outbox.flight.is_some());
    let pass = settle_order(Sent::Test, Class::Delivered, Some(200));
    assert_eq!(
        settled(run(&mut outbox, &mut lib, &pass, Epoch(7))),
        (2, false)
    );
    assert!(
        outbox.flight.is_some(),
        "the delivery's answer still marks its lines"
    );
    assert!(
        outbox.state().last.delivery.is_none(),
        "a test is not a delivery"
    );
    // and the test is never built from the card
    let (request, waiting, _) = built(run(
        &mut outbox,
        &mut lib,
        &build_order(Ask::Test),
        Epoch(7),
    ));
    assert!(request.is_none(), "the app builds the test's body itself");
    assert_eq!(waiting, 2);
}

#[test]
fn a_test_on_a_card_without_an_outbox_writes_nothing() {
    let card = card_with(&[1]);
    let mut lib = library(&card);
    let mut outbox = open_at(&card).outbox;
    let refused = settle_order(Sent::Test, Class::Problem(Problem::Token), Some(401));
    assert_eq!(
        settled(run(&mut outbox, &mut lib, &refused, Epoch(7))),
        (0, false)
    );
    assert!(!outbox.exists());
    assert!(card.contents(STATE_PATH).is_none());
}

// --- audio -----------------------------------------------------------------

fn audio_of(answer: Option<OutletEvent>) -> (Option<AudioRequest>, u32, bool) {
    let Some(OutletEvent::BuiltAudio {
        audio,
        waiting,
        blocked,
    }) = answer
    else {
        panic!("a built audio answer: {answer:?}");
    };
    (audio, waiting, blocked)
}

/// The recording's `memo.recorded` line and its audio entry, as one `Append` of the App.
fn recorded_with_audio(memo: u32) -> Vec<Entry> {
    vec![
        memo_line(EventKind::MemoRecorded, memo, Fact::Recorded),
        Entry::audio(memo, None, 32_044, UnixSecs::new(T)),
    ]
}

/// A store holding the recordings' lines and audio, their lines delivered (the audio waits).
fn with_audio(memos: &[u32]) -> (MemVfs, Library<MemVfs>, Outbox) {
    let card = card_with(memos);
    let lines = memos.iter().flat_map(|m| recorded_with_audio(*m)).collect();
    append(&card, lines, None, Some(memos.len() as u32));
    let mut lib = library(&card);
    let opened = open(&mut lib, UnixSecs::new(T + 100), Epoch(7), &mut || {}).expect("opens");
    let mut outbox = opened.outbox;
    let ask = build_order(Ask::Delivery { pull: false });
    built(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    let ok = settle_order(Sent::Delivery, Class::Delivered, Some(200));
    run(&mut outbox, &mut lib, &ok, Epoch(7));
    (card, lib, outbox)
}

fn meta_of(request: &AudioRequest) -> serde_json::Value {
    serde_json::from_slice(request.meta.as_bytes()).expect("JSON")
}

#[test]
fn the_audio_entry_is_tied_to_its_recorded_line_and_built_with_that_events_id() {
    let (_card, mut lib, mut outbox) = with_audio(&[1]);
    assert_eq!(outbox.waiting(), 1, "only the audio is left");
    let (request, waiting, blocked) = audio_of(run(
        &mut outbox,
        &mut lib,
        &build_order(Ask::Audio),
        Epoch(7),
    ));
    let request = request.expect("the entry");
    assert_eq!((waiting, blocked, request.id), (1, false, id(1)));
    let meta = meta_of(&request);
    assert_eq!(
        meta,
        serde_json::json!({
            "format": 1,
            "type": "audio",
            "device": "nota",
            "memo": "R0000001",
            "event": "00000007-1",
            "length_s": 1,
        }),
        "the event is the first line's id, epoch and number"
    );
}

#[test]
fn the_answer_that_delivered_the_audio_takes_its_entry_out_and_a_failure_keeps_it() {
    let (_card, mut lib, mut outbox) = with_audio(&[1, 2]);
    let ask = build_order(Ask::Audio);
    let (first, _, _) = audio_of(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    assert_eq!(first.unwrap().id, id(1), "the oldest first");

    let failed = settle_order(Sent::Audio(id(1)), Class::TryAgain, Some(503));
    assert_eq!(
        settled(run(&mut outbox, &mut lib, &failed, Epoch(7))),
        (2, false),
        "nothing changes"
    );
    let (again, _, _) = audio_of(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    assert_eq!(again.unwrap().id, id(1), "built again, whole");

    let ok = settle_order(Sent::Audio(id(1)), Class::Delivered, Some(200));
    assert_eq!(
        settled(run(&mut outbox, &mut lib, &ok, Epoch(7))),
        (1, false)
    );
    let (next, _, _) = audio_of(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    assert_eq!(next.unwrap().id, id(2));
    let ok = settle_order(Sent::Audio(id(2)), Class::Delivered, Some(200));
    assert_eq!(
        settled(run(&mut outbox, &mut lib, &ok, Epoch(7))),
        (0, false)
    );
    let (none, waiting, _) = audio_of(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    assert!(none.is_none() && waiting == 0);
}

#[test]
fn a_problem_answer_to_audio_is_kept_and_stops_the_next_build() {
    let (_card, mut lib, mut outbox) = with_audio(&[1]);
    let ask = build_order(Ask::Audio);
    audio_of(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    let refused = settle_order(
        Sent::Audio(id(1)),
        Class::Problem(Problem::TooLarge),
        Some(413),
    );
    assert_eq!(
        settled(run(&mut outbox, &mut lib, &refused, Epoch(7))),
        (1, true)
    );
    let (none, waiting, blocked) = audio_of(run(&mut outbox, &mut lib, &ask, Epoch(7)));
    assert!(none.is_none() && waiting == 1 && blocked);
}

#[test]
fn audio_waits_for_its_recorded_line_to_be_delivered() {
    let card = card_with(&[1]);
    append(&card, recorded_with_audio(1), None, Some(1));
    let mut lib = library(&card);
    let mut outbox = open(&mut lib, UnixSecs::new(T + 100), Epoch(7), &mut || {})
        .expect("opens")
        .outbox;
    let (none, waiting, _) = audio_of(run(
        &mut outbox,
        &mut lib,
        &build_order(Ask::Audio),
        Epoch(7),
    ));
    assert!(none.is_none(), "memo.recorded is still waiting");
    assert_eq!(waiting, 2);
}

#[test]
fn an_entry_whose_recording_is_gone_is_taken_out_and_the_next_one_is_built() {
    let (mut card, mut lib, mut outbox) = with_audio(&[1, 2]);
    card.remove(&format!("{}/R0000001.WAV", nota_core::card_root!()))
        .expect("removed");
    lib.scan().expect("a scan");
    let (request, waiting, _) = audio_of(run(
        &mut outbox,
        &mut lib,
        &build_order(Ask::Audio),
        Epoch(7),
    ));
    assert_eq!(request.unwrap().id, id(2));
    assert_eq!(waiting, 1);
}

#[test]
fn a_withdrawn_memos_audio_is_never_built() {
    let (_card, mut lib, mut outbox) = with_audio(&[1, 2]);
    run(
        &mut outbox,
        &mut lib,
        &OutletStore::Withdraw(id(1)),
        Epoch(7),
    );
    let (request, _, _) = audio_of(run(
        &mut outbox,
        &mut lib,
        &build_order(Ask::Audio),
        Epoch(7),
    ));
    assert_eq!(request.unwrap().id, id(2));
}

#[test]
fn dropping_the_audio_leaves_the_events_and_a_card_without_an_outbox_alone() {
    let card = card_with(&[1]);
    append(&card, recorded_with_audio(1), None, Some(1));
    let mut lib = library(&card);
    let mut outbox = open(&mut lib, UnixSecs::new(T + 100), Epoch(7), &mut || {})
        .expect("opens")
        .outbox;
    let answer = run(&mut outbox, &mut lib, &OutletStore::DropAudio, Epoch(7));
    assert_eq!(settled(answer), (1, false), "memo.recorded stays");
    assert_eq!(outbox.index().count_kind(Kind::Audio), 0);

    let empty = card_with(&[1]);
    let mut lib = library(&empty);
    let mut outbox = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {})
        .expect("opens")
        .outbox;
    let answer = run(&mut outbox, &mut lib, &OutletStore::DropAudio, Epoch(7));
    assert_eq!(settled(answer), (0, false));
    assert!(empty.contents(STATE_PATH).is_none() && empty.contents(OUTBOX_PATH).is_none());
}

#[test]
fn with_no_epoch_drawn_before_the_audio_has_no_event_id() {
    // `memo.recorded` kind off: the entry names no line
    let card = card_with(&[1]);
    append(
        &card,
        vec![Entry::audio(1, None, 32_044, UnixSecs::new(T))],
        None,
        Some(1),
    );
    let mut lib = library(&card);
    let mut outbox = open(&mut lib, UnixSecs::new(T + 100), Epoch(7), &mut || {})
        .expect("opens")
        .outbox;
    let (request, _, _) = audio_of(run(
        &mut outbox,
        &mut lib,
        &build_order(Ask::Audio),
        Epoch(7),
    ));
    assert_eq!(meta_of(&request.unwrap())["event"], "");
}

#[test]
fn the_epoch_drawn_late_still_gives_the_recorded_events_id() {
    // appended with no epoch (the radio had not run): the id is made when the request is built
    let card = card_with(&[1]);
    let mut lib = library(&card);
    let mut outbox = open(&mut lib, UnixSecs::new(T), Epoch(0), &mut || {})
        .expect("opens")
        .outbox;
    let append = OutletStore::Append {
        lines: recorded_with_audio(1),
        jseq: None,
        rec: Some(1),
    };
    run(&mut outbox, &mut lib, &append, Epoch(0));
    let ask = build_order(Ask::Delivery { pull: false });
    built(run(&mut outbox, &mut lib, &ask, Epoch(9)));
    let ok = settle_order(Sent::Delivery, Class::Delivered, Some(200));
    run(&mut outbox, &mut lib, &ok, Epoch(9));
    let (request, _, _) = audio_of(run(
        &mut outbox,
        &mut lib,
        &build_order(Ask::Audio),
        Epoch(9),
    ));
    assert_eq!(meta_of(&request.unwrap())["event"], "00000009-1");
}

// --- Send existing data: what the card knows of a slice of memos -----------------

#[test]
fn the_card_tells_a_slice_of_memos_their_size_length_and_transcript() {
    let card = card_with(&[1, 2, 4]);
    crate::transcript::write_transcript(&mut card.clone(), id(2), "Buy stamps on the way home")
        .expect("a transcript");
    let mut lib = library(&card);
    let mut opened = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {}).expect("opens");
    let cmd = OutletStore::Known(vec![id(1), id(2), id(3), id(4)]);
    let Some(OutletEvent::Known(known)) = run(&mut opened.outbox, &mut lib, &cmd, Epoch(7)) else {
        panic!("answered with Known");
    };
    let numbers: Vec<u32> = known.iter().map(|k| k.id.number()).collect();
    assert_eq!(
        numbers,
        [1, 2, 4],
        "memo 3 is not on the card: left out, order kept"
    );
    for k in &known {
        assert_eq!((k.length_s, k.bytes), (1, 44 + 32_000));
    }
    assert_eq!(known[1].text_len, Some(26), "the transcript file's size");
    assert_eq!(known[0].text_len, None);
    assert_eq!(known[2].text_len, None);
    assert!(
        card.contents(OUTBOX_PATH).is_none() && card.contents(STATE_PATH).is_none(),
        "asking writes nothing"
    );
}

// --- the undo file -----------------------------------------------------------

fn undo_line(n: u32) -> nota_core::outlet::undo::Line {
    use nota_core::outlet::undo::{Item, Line, Src, What};
    Line {
        n,
        at: UnixSecs::new(T),
        cmd: format!("b-1/{n}"),
        src: Src::Command,
        lost: false,
        item: Item::Task(n),
        what: What::Created,
        title: format!("Task {n}"),
        after: UnixSecs::new(T + 1),
        before: None,
        undone: false,
    }
}

fn add_undo(n: u32) -> OutletStore {
    OutletStore::Undo(UndoStore::Add(Box::new(undo_line(n))))
}

#[test]
fn an_undo_line_is_added_listed_at_the_next_load_read_and_marked() {
    let card = card_with(&[1]);
    start(&card, 1);
    let mut lib = library(&card);
    let mut opened = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {}).expect("opens");
    for n in [1, 2] {
        assert!(run(&mut opened.outbox, &mut lib, &add_undo(n), Epoch(7)).is_none());
    }
    let OutletEvent::Loaded { undo, .. } = open_at(&card).event else {
        panic!("a load");
    };
    assert_eq!(undo.iter().map(|h| h.n).collect::<Vec<_>>(), [1, 2]);
    let read = |n| OutletStore::Undo(UndoStore::Read(n));
    let answer = run(&mut opened.outbox, &mut lib, &read(2), Epoch(7));
    assert_eq!(
        answer,
        Some(OutletEvent::UndoRead {
            n: 2,
            line: Some(Box::new(undo_line(2)))
        })
    );
    let missing = run(&mut opened.outbox, &mut lib, &read(9), Epoch(7));
    assert_eq!(missing, Some(OutletEvent::UndoRead { n: 9, line: None }));
    let mark = OutletStore::Undo(UndoStore::Mark(2));
    assert!(run(&mut opened.outbox, &mut lib, &mark, Epoch(7)).is_none());
    let OutletEvent::Loaded { undo, .. } = open_at(&card).event else {
        panic!("a load");
    };
    assert_eq!(
        undo.iter().map(|h| h.undone).collect::<Vec<_>>(),
        [false, true]
    );
}

#[test]
fn an_undo_line_is_not_written_for_an_outbox_the_card_does_not_have() {
    let card = card_with(&[1]);
    let mut lib = library(&card);
    let mut opened = open(&mut lib, UnixSecs::new(T), Epoch(7), &mut || {}).expect("opens");
    assert!(run(&mut opened.outbox, &mut lib, &add_undo(1), Epoch(7)).is_none());
    assert!(card.contents(crate::outbox::undo::UNDO_PATH).is_none());
}
