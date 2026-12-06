// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The push builder and the settlement of its answer.

use super::super::conv::{Pushed, Refusal, RemoteRef, RemoteReminder};
use super::super::phase::{Put, Settle};
use super::super::push::{build, create_key, parse_key, settle, startable, Plan};
use super::super::{
    ConnSettings, ConnState, Epoch, Kind, ListChoice, ReadCursor, Reason, Slot, Subject,
};
use super::{caldav, epoch};
use crate::agenda::journal::{
    apply, validate, BodyRow, EndRow, EventRow, LinkRow, Op, OriginRow, Record, ReminderRow,
    ReminderSpecRow, ReminderStateRow, SourceRow, Src, TaskRow,
};
use crate::agenda::model::{Agenda, TaskId};
use crate::params::K_CONN_BATCH;
use crate::time::UnixSecs;

const SYNCED: i64 = 1_759_000_000;
const EDITED: i64 = 1_759_500_000;

fn task(n: u32, title: &str) -> TaskRow {
    TaskRow {
        id: n,
        body: BodyRow {
            title: title.to_owned(),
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
        created: SYNCED,
        changed: SYNCED,
        remote_id: String::new(),
        link: None,
    }
}

fn linked(mut row: TaskRow, id: &str, v: &str, changed: i64) -> TaskRow {
    row.changed = changed;
    row.link = Some(LinkRow {
        c: Slot::Task.number(),
        e: epoch(),
        id: id.to_owned(),
        v: v.to_owned(),
        ds: SYNCED,
        h: String::new(),
        o: String::new(),
    });
    row
}

fn event(n: u32, title: &str, date: &str, time: Option<&str>, end: EndRow) -> EventRow {
    EventRow {
        id: n,
        title: title.to_owned(),
        start_date: Some(date.to_owned()),
        start_time: time.map(str::to_owned),
        zone: Some("Europe/Berlin".to_owned()),
        end,
        place: "Room 4".to_owned(),
        people: vec![],
        notes: "Bring the slides".to_owned(),
        reminders: vec![],
        date_phrase: String::new(),
        date_origin: OriginRow::Unknown,
        source: SourceRow::Page,
        created: SYNCED,
        changed: SYNCED,
        remote_id: String::new(),
        link: None,
    }
}

fn agenda(ops: impl IntoIterator<Item = Op>) -> Agenda {
    let mut agenda = Agenda::new();
    for (seq, op) in (1..).zip(ops) {
        let record = Record::new(seq, SYNCED, Src::Page, op);
        validate(&agenda, &record).unwrap_or_else(|e| panic!("a good record {seq}: {e:?}"));
        apply(&mut agenda, &record).expect("applies");
    }
    agenda
}

fn set(row: TaskRow) -> Op {
    Op::TaskSet { task: row }
}

fn state() -> ConnState {
    let mut state = ConnState::new(Kind::CalDav, epoch(), UnixSecs::new(SYNCED));
    state.lists.push(ListChoice {
        id: "L-default".to_owned(),
        name: "Tasks".to_owned(),
        project: 1,
        default: true,
        cursor: None,
    });
    state
}

fn built(
    agenda: &Agenda,
    state: &ConnState,
    slot: Slot,
    skip: &[String],
) -> Option<super::super::push::Built> {
    let settings = caldav();
    build(&Plan {
        agenda,
        state,
        settings: &settings,
        slot,
        now: Some(UnixSecs::new(EDITED + 10_000)),
        zone: "Europe/Berlin",
        skip,
    })
}

fn puts(b: &super::super::push::Built) -> Vec<Put> {
    b.puts.iter().map(|p| p.expect("a put")).collect()
}

#[test]
fn a_create_key_is_the_epoch_and_the_item_and_reads_back_for_that_epoch_only() {
    let epoch = epoch();
    let key = create_key(epoch, Subject::Task(TaskId::new(12).unwrap()));
    assert_eq!(key, "n3f9a1c22t12");
    assert_eq!(parse_key(epoch, &key), Some(('t', 12)));
    assert_eq!(parse_key(epoch, "n3f9a1c22e7"), Some(('e', 7)));
    assert_eq!(parse_key(epoch, "n3f9a1c22p3"), Some(('p', 3)));
    assert_eq!(
        parse_key(Epoch::new(1).unwrap(), &key),
        None,
        "another epoch"
    );
    for bad in [
        "",
        "n",
        "n3f9a1c22",
        "n3f9a1c22t",
        "n3f9a1c22x5",
        "n3f9a1c22t5a",
        "x3f9a1c22t5",
        "n3f9a1c2t5",
        "n+f9a1c22t5",
    ] {
        assert_eq!(parse_key(epoch, bad), None, "{bad:?}");
    }
    assert!(
        key.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
        "UID, file name and Google's event id"
    );
}

#[test]
fn a_push_goes_in_the_plans_order_and_in_batches() {
    let mut ops = vec![
        set(task(1, "Linked, changed")),
        set(task(2, "Deleted here")),
    ];
    ops[0] = set(linked(task(1, "Linked, changed"), "r1", "v1", EDITED));
    ops[1] = set(linked(task(2, "Deleted here"), "r2", "v2", SYNCED));
    ops.push(Op::TaskDelete { id: 2 });
    for n in 3..=(K_CONN_BATCH as u32 + 7) {
        ops.push(set(task(n, &format!("New {n}"))));
    }
    let agenda = agenda(ops);
    let state = state();
    let first = built(&agenda, &state, Slot::Task, &[]).expect("a push");
    let sent = puts(&first);
    assert_eq!(sent.len(), K_CONN_BATCH);
    assert!(
        matches!(&sent[0], Put::Delete { id, version, .. } if id == "r2" && version.as_deref() == Some("v2")),
        "deletes first"
    );
    assert!(
        matches!(&sent[1], Put::Create { key, .. } if key == "n3f9a1c22t3"),
        "then creates"
    );
    assert_eq!(first.notes.len(), K_CONN_BATCH);
}

#[test]
fn updates_come_after_the_creates_with_the_links_version() {
    let agenda = agenda([
        set(linked(task(1, "Changed"), "r1", "v7", EDITED)),
        set(task(2, "New")),
    ]);
    let b = built(&agenda, &state(), Slot::Task, &[]).expect("a push");
    let sent = puts(&b);
    assert!(matches!(&sent[0], Put::Create { .. }));
    assert!(matches!(&sent[1], Put::Update { id, version, occ, .. }
        if id == "r1" && version.as_deref() == Some("v7") && occ.is_none()));
    assert_eq!(
        b.notes[1].ds.get(),
        EDITED,
        "the stamp the item had when it was built"
    );
}

#[test]
fn an_item_the_other_side_refused_in_this_turn_is_not_sent_again() {
    let agenda = agenda([set(task(1, "A")), set(task(2, "B"))]);
    let skip = vec![create_key(epoch(), Subject::Task(TaskId::new(1).unwrap()))];
    let b = built(&agenda, &state(), Slot::Task, &skip).expect("a push");
    assert_eq!(puts(&b).len(), 1);
    let skip2 = vec![
        skip[0].clone(),
        create_key(epoch(), Subject::Task(TaskId::new(2).unwrap())),
    ];
    assert!(
        built(&agenda, &state(), Slot::Task, &skip2).is_none(),
        "nothing left"
    );
}

#[test]
fn a_connection_that_is_not_the_states_sends_nothing() {
    let agenda = agenda([set(task(1, "A"))]);
    let mut other = state();
    other.epoch = Epoch::new(5).unwrap();
    assert!(built(&agenda, &other, Slot::Task, &[]).is_none());
}

#[test]
fn a_task_goes_out_with_its_fields_in_the_device_scale_and_only_its_own_reminders() {
    let mut row = task(1, "Pay the rent");
    row.body.description = "Bank transfer".to_owned();
    row.body.priority = 4;
    row.body.due_date = Some("2025-10-10".to_owned());
    row.body.due_time = Some("09:30".to_owned());
    row.body.zone = Some("Europe/Berlin".to_owned());
    row.done = true;
    row.done_at = Some(EDITED);
    row.body.reminders = vec![
        ReminderRow {
            spec: ReminderSpecRow::Before(15),
            state: ReminderStateRow::Pending,
            o: false,
        },
        ReminderRow {
            spec: ReminderSpecRow::Before(60),
            state: ReminderStateRow::Pending,
            o: true,
        },
    ];
    let b = built(&agenda([set(row)]), &state(), Slot::Task, &[]).expect("a push");
    let Put::Create { fields, .. } = &puts(&b)[0] else {
        panic!("a create");
    };
    assert_eq!(fields.list.as_deref(), Some("L-default"));
    assert_eq!(fields.title, "Pay the rent");
    assert_eq!(fields.notes, "Bank transfer");
    assert_eq!(fields.priority, Some(4));
    assert!(fields.done);
    assert_eq!(fields.done_at, Some(UnixSecs::new(EDITED)));
    let due = fields.due.as_ref().expect("a due time");
    assert_eq!(
        (
            due.date.to_string().as_str(),
            due.time.map(|t| t.to_string()),
            due.zone.as_deref()
        ),
        (
            "2025-10-10",
            Some("09:30".to_owned()),
            Some("Europe/Berlin")
        )
    );
    assert_eq!(
        fields.reminders,
        [RemoteReminder::Before(15)],
        "the other side's reminder is not ours to send"
    );
}

#[test]
fn an_event_goes_out_with_the_end_the_other_side_states() {
    let whole = event(
        1,
        "Holiday",
        "2025-10-20",
        None,
        EndRow::Until {
            date: "2025-10-22".to_owned(),
            time: None,
        },
    );
    let timed = event(
        2,
        "Workshop",
        "2025-10-21",
        Some("09:00"),
        EndRow::Length(90),
    );
    let until = event(
        3,
        "Dinner",
        "2025-10-21",
        Some("19:00"),
        EndRow::Until {
            date: "2025-10-22".to_owned(),
            time: Some("01:00".to_owned()),
        },
    );
    let point = event(4, "Call", "2025-10-23", Some("11:00"), EndRow::Point);
    let agenda = agenda([whole, timed, until, point].map(|event| Op::EventSet { event }));
    let b = built(
        &agenda,
        &ConnState::new(Kind::CalDav, epoch(), UnixSecs::new(SYNCED)),
        Slot::Cal,
        &[],
    )
    .expect("a push");
    let fields: Vec<_> = puts(&b)
        .into_iter()
        .map(|p| match p {
            Put::Create { fields, .. } => fields,
            other => panic!("{other:?}"),
        })
        .collect();
    let show = |w: &Option<super::super::conv::When>| {
        w.as_ref().map(|w| {
            format!(
                "{} {:?} {:?}",
                w.date,
                w.time.map(|t| t.to_string()),
                w.zone
            )
        })
    };
    assert_eq!(
        show(&fields[0].end).as_deref(),
        Some("2025-10-23 None None"),
        "a whole-day end is the day after the last"
    );
    assert_eq!(
        show(&fields[1].end).as_deref(),
        Some("2025-10-21 Some(\"10:30\") Some(\"Europe/Berlin\")"),
        "a length in the start's zone"
    );
    assert_eq!(
        show(&fields[2].end).as_deref(),
        Some("2025-10-22 Some(\"01:00\") Some(\"Europe/Berlin\")")
    );
    assert!(fields[3].end.is_none(), "a point has no end");
    assert_eq!(fields[0].place, "Room 4");
    assert_eq!(fields[0].notes, "Bring the slides");
}

#[test]
fn an_answer_links_what_was_confirmed_with_the_stamp_of_the_build_and_notes_the_refused() {
    let agenda = agenda([
        set(task(1, "A")),
        set(task(2, "B")),
        set(linked(task(3, "C"), "r3", "v1", EDITED)),
    ]);
    let b = built(&agenda, &state(), Slot::Task, &[]).expect("a push");
    let key = |n| create_key(epoch(), Subject::Task(TaskId::new(n).unwrap()));
    let mut remote = RemoteRef::new("r10", "v10");
    remote.href = Some("/cal/r10.ics".to_owned());
    let answer = Settle {
        confirmed: vec![
            Pushed {
                key: key(1),
                remote: Some(remote),
                occ: None,
            },
            Pushed {
                key: "r3".to_owned(),
                remote: Some(RemoteRef::new("r3", "v2")),
                occ: None,
            },
            Pushed {
                key: "r9".to_owned(),
                remote: None,
                occ: None,
            },
        ],
        refused: vec![Refusal {
            id: key(2),
            reason: Reason::TooLong,
        }],
    };
    let out = settle(Slot::Task, epoch(), &b.notes, &answer);
    assert_eq!(out.ops.len(), 2, "a link.set and a link.gone");
    let Op::LinkSet { c, rows, .. } = &out.ops[0] else {
        panic!("a link.set first");
    };
    assert_eq!(*c, 2);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (
            rows[0].id.as_str(),
            rows[0].v.as_str(),
            rows[0].h.as_str(),
            rows[0].ds
        ),
        ("r10", "v10", "/cal/r10.ics", SYNCED)
    );
    assert_eq!(
        (rows[1].id.as_str(), rows[1].ds),
        ("r3", EDITED),
        "the stamp of the build, not of now"
    );
    assert!(matches!(&out.ops[1], Op::LinkGone { ids, .. } if ids == &["r9".to_owned()]));
    assert_eq!(out.refused, [("t2".to_owned(), Reason::TooLong)]);
    assert_eq!(out.skip, [key(2)]);
    assert_eq!(out.fine, ["t1".to_owned(), "t3".to_owned()]);
}

#[test]
fn two_occurrences_of_one_series_are_settled_each_by_its_own_note() {
    use super::super::push::Note;
    use crate::agenda::model::EventId;
    let note = |n: u32, occ: &str, ds: i64| Note {
        key: "weekly".to_owned(),
        subject: Some(Subject::Event(EventId::new(n).unwrap())),
        name: format!("e{n}"),
        ds: UnixSecs::new(ds),
        occ: occ.to_owned(),
        title: String::new(),
    };
    let notes = [
        note(1, "20251013T100000", EDITED),
        note(2, "20251027T100000", EDITED + 5),
    ];
    let pushed = |occ: &str| Pushed {
        key: "weekly".to_owned(),
        remote: Some(RemoteRef::new("weekly", "v2")),
        occ: Some(occ.to_owned()),
    };
    let answer = Settle {
        confirmed: vec![pushed("20251027T100000"), pushed("20251013T100000")],
        refused: vec![],
    };
    let out = settle(Slot::Cal, epoch(), &notes, &answer);
    let Op::LinkSet { rows, .. } = &out.ops[0] else {
        panic!("a link.set");
    };
    let mut got: Vec<(String, i64)> = rows.iter().map(|r| (r.o.clone(), r.ds)).collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("20251013T100000".to_owned(), EDITED),
            ("20251027T100000".to_owned(), EDITED + 5)
        ]
    );
    assert_eq!(out.fine, ["e2".to_owned(), "e1".to_owned()]);
}

#[test]
fn an_answer_about_a_key_nobody_sent_changes_nothing() {
    let answer = Settle {
        confirmed: vec![Pushed {
            key: "stray".to_owned(),
            remote: Some(RemoteRef::new("r1", "v1")),
            occ: None,
        }],
        refused: vec![Refusal {
            id: "stray".to_owned(),
            reason: Reason::Conflict,
        }],
    };
    let out = settle(Slot::Task, epoch(), &[], &answer);
    assert!(out.ops.is_empty() && out.refused.is_empty() && out.lists.is_empty());
}

#[test]
fn a_project_without_a_list_gets_one_and_the_answer_names_it() {
    let mut ops = vec![Op::ProjectSet {
        project: crate::agenda::journal::ProjectRow {
            id: 2,
            title: "Errands".to_owned(),
            description: String::new(),
            aliases: vec![],
            archived: false,
            order: 2,
            changed: EDITED,
            parent: None,
            link: None,
        },
    }];
    ops.push(set({
        let mut row = task(1, "Buy stamps");
        row.body.project_id = 2;
        row
    }));
    let agenda = agenda(ops);
    let b = built(&agenda, &state(), Slot::Task, &[]).expect("a push");
    let sent = puts(&b);
    assert!(
        matches!(&sent[0], Put::MakeList { key, name } if key == "n3f9a1c22p2" && name == "Errands")
    );
    assert_eq!(sent.len(), 1, "the task waits for the list");
    let answer = Settle {
        confirmed: vec![Pushed {
            key: "n3f9a1c22p2".to_owned(),
            remote: Some(RemoteRef::new("l9", "")),
            occ: None,
        }],
        refused: vec![],
    };
    let out = settle(Slot::Task, epoch(), &b.notes, &answer);
    assert_eq!(out.lists.len(), 1);
    assert_eq!(
        (
            out.lists[0].0.as_str(),
            out.lists[0].1.get(),
            out.lists[0].2.as_str()
        ),
        ("l9", 2, "Errands")
    );
    assert!(
        matches!(&out.ops[0], Op::LinkSet { rows, .. } if matches!(rows[0].subject, crate::agenda::journal::SubjectRow::Project(2)))
    );
}

#[test]
fn what_was_refused_earlier_does_not_start_a_session_by_itself() {
    let agenda = agenda([set(task(1, "A")), set(task(2, "B"))]);
    let mut st = state();
    assert_eq!(startable(&agenda, &st, &caldav(), Slot::Task, None), 2);
    st.refuse("t1", Reason::TooLong);
    assert_eq!(startable(&agenda, &st, &caldav(), Slot::Task, None), 1);
}

#[test]
fn a_read_that_meets_the_create_key_links_the_item_instead_of_importing_it() {
    use super::super::apply::{act, Act, Did, Env};
    use super::super::conv::{RemoteFields, RemoteItem};
    let agenda = agenda([set(task(1, "Buy milk")), set(task(2, "Other"))]);
    let env = Env {
        slot: Slot::Task,
        kind: Kind::CalDav,
        epoch: epoch(),
        zone: "Europe/Berlin",
        now: UnixSecs::new(EDITED),
        project: Some(1),
        first: false,
    };
    let mut item = RemoteItem::new(
        RemoteRef::new("r5", "v1"),
        RemoteFields {
            title: "Buy milk".to_owned(),
            ..RemoteFields::default()
        },
    );
    item.key = Some(create_key(epoch(), Subject::Task(TaskId::new(1).unwrap())));
    let Act::Write(write) = act(&agenda, &item, &env, &[]) else {
        panic!("a record");
    };
    assert_eq!(write.did, Some(Did::Linked), "linked, not created");
    assert!(matches!(&write.op, Op::LinkSet { rows, .. }
        if rows.len() == 1 && rows[0].id == "r5" && matches!(rows[0].subject, crate::agenda::journal::SubjectRow::Task(1))));
    // a key of another epoch, or of an item that is not there, imports the item
    for key in [
        "n00000001t1".to_owned(),
        create_key(epoch(), Subject::Task(TaskId::new(99).unwrap())),
    ] {
        item.key = Some(key);
        let Act::Write(write) = act(&agenda, &item, &env, &[]) else {
            panic!("a record");
        };
        assert_eq!(write.did, Some(Did::Created));
    }
}

#[test]
fn tasks_that_share_a_link_leave_the_oldest() {
    use super::super::apply::duplicates;
    let agenda = agenda([
        set(linked(task(1, "Report"), "r2", "v1", SYNCED)),
        set(linked(task(2, "Other"), "r3", "v1", SYNCED)),
        set(linked(task(3, "Report"), "r2", "v1", SYNCED)),
        set(linked(task(4, "Report"), "r2", "v1", SYNCED)),
        set(task(5, "Unlinked")),
    ]);
    let dupes: Vec<u32> = duplicates(&agenda, Slot::Task, epoch())
        .into_iter()
        .map(TaskId::get)
        .collect();
    assert_eq!(dupes, [3, 4]);
    assert!(duplicates(&agenda, Slot::Cal, epoch()).is_empty());
    assert!(duplicates(&agenda, Slot::Task, Epoch::new(7).unwrap()).is_empty());
}

// ---- creates without a key (Google Tasks)

fn google() -> ConnSettings {
    ConnSettings::new(Kind::Google, epoch())
}

fn google_state(cursor: Option<ReadCursor>) -> ConnState {
    let mut state = ConnState::new(Kind::Google, epoch(), UnixSecs::new(SYNCED));
    state.lists = state_lists(cursor);
    state
}

fn state_lists(cursor: Option<ReadCursor>) -> Vec<ListChoice> {
    let mut lists = state().lists;
    lists[0].cursor = cursor;
    lists
}

fn google_build(agenda: &Agenda, state: &ConnState) -> Option<super::super::push::Built> {
    build(&Plan {
        agenda,
        state,
        settings: &google(),
        slot: Slot::Task,
        now: Some(UnixSecs::new(EDITED + 10_000)),
        zone: "Europe/Berlin",
        skip: &[],
    })
}

fn read_at(since: i64, page: Option<&str>) -> Option<ReadCursor> {
    Some(ReadCursor {
        token: None,
        page: page.map(str::to_owned),
        since: Some(since),
    })
}

/// The agenda with task 1 and a pending row for it written at `at`.
fn agenda_pending(at: i64) -> Agenda {
    let mut agenda = Agenda::new();
    let pending = Op::ConnPending {
        c: Slot::Task.number(),
        e: epoch(),
        task: 1,
    };
    for (seq, (op, time)) in (1..).zip([(set(task(1, "Call Anna")), SYNCED), (pending, at)]) {
        let record = Record::new(seq, time, Src::Connector, op);
        apply(&mut agenda, &record).expect("applies");
    }
    agenda
}

#[test]
fn a_google_task_create_is_recorded_as_pending_before_it_goes_and_a_keyed_row_records_none() {
    let agenda = agenda([set(task(1, "Call Anna"))]);
    let built = google_build(&agenda, &google_state(None)).expect("a push");
    assert_eq!(puts(&built).len(), 1);
    assert_eq!(
        built.pending,
        [Op::ConnPending {
            c: Slot::Task.number(),
            e: epoch(),
            task: 1
        }]
    );
    let keyed = built_for(&agenda, &state(), Slot::Task);
    assert!(keyed.pending.is_empty(), "CalDAV tasks carry their key");
}

fn built_for(agenda: &Agenda, state: &ConnState, slot: Slot) -> super::super::push::Built {
    built(agenda, state, slot, &[]).expect("a push")
}

#[test]
fn a_create_with_a_pending_row_waits_until_a_read_of_its_list_began_after_the_row_and_ended_whole()
{
    let at = SYNCED + 50;
    let agenda = agenda_pending(at);
    // never read, a read from before the row, one still under way: held
    for cursor in [
        None,
        read_at(at - 10, None),
        read_at(at, None),
        read_at(at + 10, Some("tok base")),
    ] {
        assert!(
            google_build(&agenda, &google_state(cursor)).is_none(),
            "held"
        );
    }
    // a whole read after the row found nothing: the create goes out again, with a new row
    let built = google_build(&agenda, &google_state(read_at(at + 1, None))).expect("again");
    assert_eq!(puts(&built).len(), 1);
    assert_eq!(built.pending.len(), 1);
}

#[test]
fn a_held_create_is_no_reason_to_start_a_session() {
    let at = SYNCED + 50;
    let agenda = agenda_pending(at);
    let count = |state: &ConnState| {
        startable(
            &agenda,
            state,
            &google(),
            Slot::Task,
            Some(UnixSecs::new(EDITED)),
        )
    };
    assert_eq!(count(&google_state(None)), 0);
    assert_eq!(count(&google_state(read_at(at + 1, None))), 1);
}
