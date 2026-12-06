// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Occurrences of a repeating event of the other side: each is an event of its own
//! linked by its id and `o`; a change, a delete and a tombstone's confirmation touch that occurrence only.

use super::*;
use crate::agenda::journal::{apply, Op, Record, Src};
use crate::agenda::model::{Agenda, EventId};
use crate::connect::apply::{act, confirmed, Act, Did};
use crate::connect::conv::Pushed;

fn occurrence(o: &str, v: &str, title: &str) -> RemoteItem {
    let mut item = remote_event("series-1", v, title);
    item.link.occ = Some(o.to_owned());
    item
}

fn gone(o: Option<&str>) -> RemoteItem {
    let mut item = RemoteItem::gone(RemoteRef::new("series-1", "v9"));
    item.link.occ = o.map(str::to_owned);
    item
}

fn run(agenda: &mut Agenda, src: Src, op: Op) {
    apply(agenda, &Record::new(1, NOW, src, op)).expect("the record applies");
}

fn write(agenda: &Agenda, item: &RemoteItem) -> crate::connect::apply::Write {
    match act(agenda, item, &events(Kind::CalDav), &[]) {
        Act::Write(w) | Act::Delete(w) => w,
        _ => panic!("a record"),
    }
}

/// Two occurrences of one series, made from the other side's read.
fn two() -> Agenda {
    let mut agenda = Agenda::new();
    for (o, title) in [("2026-12-01", "Standup"), ("2026-12-08", "Standup")] {
        let w = write(&agenda, &occurrence(o, "v1", title));
        assert_eq!(w.did, Some(Did::Created));
        run(&mut agenda, Src::Connector, w.op);
    }
    agenda
}

fn event_of_occ(agenda: &Agenda, o: &str) -> EventId {
    agenda
        .events()
        .find(|e| e.link.is_some_and(|l| agenda.text(l.occ) == o))
        .map(|e| e.id)
        .expect("an event for the occurrence")
}

#[test]
fn each_occurrence_is_an_event_of_its_own_linked_by_its_id() {
    let agenda = two();
    assert_eq!(agenda.events().count(), 2);
    let link = agenda
        .event(event_of_occ(&agenda, "2026-12-08"))
        .unwrap()
        .link
        .unwrap();
    assert_eq!(agenda.text(link.id), "series-1");
}

#[test]
fn a_change_of_one_occurrence_leaves_the_other_alone() {
    let mut agenda = two();
    let first = event_of_occ(&agenda, "2026-12-01");
    let second = event_of_occ(&agenda, "2026-12-08");
    let w = write(&agenda, &occurrence("2026-12-01", "v2", "Standup (moved)"));
    assert_eq!(w.did, Some(Did::Changed));
    assert!(matches!(&w.op, Op::EventSet { event } if event.id == first.get()));
    run(&mut agenda, Src::Connector, w.op);
    assert_eq!(agenda.text(agenda.event(second).unwrap().title), "Standup");
    assert!(matches!(
        act(
            &agenda,
            &occurrence("2026-12-08", "v1", "Standup"),
            &events(Kind::CalDav),
            &[]
        ),
        Act::Nothing
    ));
}

#[test]
fn a_cancelled_occurrence_deletes_only_that_event() {
    let mut agenda = two();
    let first = event_of_occ(&agenda, "2026-12-01");
    let w = write(&agenda, &gone(Some("2026-12-01")));
    assert!(matches!(w.op, Op::EventDelete { id } if id == first.get()));
    run(&mut agenda, Src::Connector, w.op);
    assert_eq!(agenda.events().count(), 1);
    assert!(agenda.gone().is_empty(), "the other side knows");
}

#[test]
fn a_delete_of_the_series_itself_names_no_occurrence() {
    let agenda = two();
    assert!(
        matches!(
            act(&agenda, &gone(None), &events(Kind::CalDav), &[]),
            Act::Nothing
        ),
        "the occurrences are linked by their own `o`: a series-level delete finds none"
    );
}

#[test]
fn the_device_deleting_one_occurrence_is_confirmed_for_that_one() {
    let mut agenda = two();
    let first = event_of_occ(&agenda, "2026-12-01");
    let second = event_of_occ(&agenda, "2026-12-08");
    run(&mut agenda, Src::Page, Op::EventDelete { id: first.get() });
    run(&mut agenda, Src::Page, Op::EventDelete { id: second.get() });
    assert_eq!(agenda.gone().len(), 2);

    // the other side answers a read with the delete of one occurrence
    let w = write(&agenda, &gone(Some("2026-12-01")));
    assert_eq!(w.did, Some(Did::Confirmed));
    let Op::LinkGone { ids, occ, .. } = &w.op else {
        panic!("a confirmation");
    };
    assert!(ids.is_empty());
    assert_eq!(
        (occ[0].id.as_str(), occ[0].o.as_str()),
        ("series-1", "2026-12-01")
    );
    run(&mut agenda, Src::Connector, w.op);
    let [left] = agenda.gone() else {
        panic!("the other occurrence's tombstone stays");
    };
    assert_eq!(agenda.text(left.occ), "2026-12-08");
}

#[test]
fn a_pushed_delete_of_an_occurrence_confirms_that_occurrence_only() {
    let mut agenda = two();
    for o in ["2026-12-01", "2026-12-08"] {
        let id = event_of_occ(&agenda, o);
        run(&mut agenda, Src::Page, Op::EventDelete { id: id.get() });
    }
    let pushed = |key: &str, occ: Option<&str>| Pushed {
        key: key.to_owned(),
        remote: None,
        occ: occ.map(str::to_owned),
    };
    let op = confirmed(Slot::Cal, &[pushed("series-1", Some("2026-12-08"))]).expect("a record");
    let Op::LinkGone { ids, occ, .. } = &op else {
        panic!("a confirmation");
    };
    assert!(ids.is_empty());
    assert_eq!(occ.len(), 1);
    run(&mut agenda, Src::Connector, op);
    let [left] = agenda.gone() else {
        panic!("one stays");
    };
    assert_eq!(agenda.text(left.occ), "2026-12-01");

    // an item that is no occurrence is confirmed by its id, as before
    let plain = confirmed(Slot::Cal, &[pushed("e-9", None), pushed("e-8", Some(""))]).unwrap();
    assert!(matches!(&plain, Op::LinkGone { ids, occ, .. } if ids.len() == 2 && occ.is_empty()));
}
