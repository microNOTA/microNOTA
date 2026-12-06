// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A delete by voice, from the model's round-1 answer to the undo. The case is three memos of a
//! field day: `R0000065.ORG` said
//! `Change dropped, could not be placed: "den heutigen Klettertermin"`. The memo file was not at
//! hand, so the case is built from that line and the task text.

use super::rounds::{commits, id, plain, Fx};
use crate::agenda::change::{candidates, Recorded};
use crate::agenda::edit::{plan_undo, Env};
use crate::agenda::journal::{apply, validate, ChangeKindRow, FieldsRow, Op, Record};
use crate::agenda::model::{
    Agenda, ChangeKind as ModelKind, Event, ItemRef, Reminder, ReminderSpec, Source, When,
};
use crate::date::{CivilDate, Clock};
use crate::organise::commit::{build, BuildEnv};
use crate::organise::request::Candidate;
use crate::organise::resolve::{Offer, Offers, Verdict};
use crate::organise::rounds::{OrgOutput, Organiser};
use crate::organise::schema::{ChangeDraft, ChangeKind, ChangeMatch, DateOrigin, FollowUp, Round1};
use crate::organise::{answer::OrgOutcome, request::CandidateSet};
use crate::params::P_ORG_MODEL;
use crate::time::UnixSecs;
use crate::tz;

const NOW: i64 = 1_792_000_000;

fn delete(phrase: &str) -> ChangeDraft {
    ChangeDraft {
        kind: ChangeKind::Delete,
        phrase: phrase.into(),
        all: false,
        new_date: None,
        new_time: None,
        day_part: None,
        weekend: false,
        date_origin: DateOrigin::Unknown,
    }
}

fn today() -> CivilDate {
    CivilDate::new(2026, 10, 22).unwrap()
}

/// Today's climbing with a reminder an hour before, and a dentist appointment tomorrow.
fn agenda() -> Agenda {
    let mut a = Agenda::new();
    let zone = a.intern_zone("Europe/Berlin").unwrap();
    for (title, date, hour) in [
        ("Klettern", today(), 18),
        ("Zahnarzt", today().add_days(1).unwrap(), 9),
    ] {
        let title = a.add_text(title).unwrap();
        let reminders = a
            .add_reminders(&[Reminder::new(ReminderSpec::Before(60))])
            .unwrap();
        a.add_event(|id| Event {
            start: Some(When {
                date,
                clock: Clock::new(hour, 0),
                zone,
            }),
            reminders,
            ..Event::new(id, title, Source::Page, UnixSecs::new(1_000))
        })
        .unwrap();
    }
    a
}

fn offers_for(a: &Agenda) -> Offers {
    let recorded = Some(Recorded {
        day: today(),
        at: UnixSecs::new(NOW),
    });
    let items = candidates(ModelKind::Delete, a, recorded)
        .into_iter()
        .map(|c| Offer {
            item: c.item,
            shown: Candidate {
                title: a.text(c.title).to_owned(),
                project: None,
                date: c.date,
                clock: c.clock,
                event: matches!(c.item, ItemRef::Event(_)),
            },
        })
        .collect();
    Offers {
        items,
        ..Offers::default()
    }
}

#[test]
fn r64_to_r66_a_spoken_delete_of_todays_event_is_applied_and_can_be_undone() {
    let a = agenda();
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 65);
    let draft = Round1 {
        changes: vec![delete("den heutigen Klettertermin")],
        ..plain("Klettern")
    };
    let out = fx.answer(&mut org, 65, draft);
    assert!(
        matches!(
            out.as_slice(),
            [OrgOutput::NeedOffers { memo, sets }] if *memo == id(65) && sets.as_slice() == [CandidateSet::Items]
        ),
        "{out:?}"
    );

    let offers = offers_for(&a);
    assert_eq!(offers.items.len(), 2, "both events are candidates");
    let out = org.offers(id(65), offers);
    let body = out
        .iter()
        .find_map(|o| match o {
            OrgOutput::Send(crate::organise::rounds::OrgCmd::Send { body, .. }) => {
                Some(String::from_utf8(body.clone()).unwrap())
            }
            _ => None,
        })
        .expect("the follow-up goes out");
    assert!(
        body.contains("delete · \\\"den heutigen Klettertermin\\\""),
        "{body}"
    );
    assert!(body.contains("Open tasks and events:"), "{body}");
    assert!(
        body.contains("1. Klettern · event · 2026-10-22 18:00"),
        "{body}"
    );

    let reply = OrgOutcome::Answer(FollowUp {
        changes: vec![ChangeMatch {
            change: 0,
            matches: vec![1],
            clear: true,
            possible: vec![],
            question: None,
        }],
    });
    let out = org.follow_up_answered(id(65), 2, reply);
    let commit = commits(&out)[0].clone();
    assert_eq!(commit.changes.len(), 1);
    let climbing = a.events().next().unwrap().id;
    assert_eq!(
        commit.changes[0].verdict,
        Verdict::Apply(vec![ItemRef::Event(climbing)])
    );

    let rule = tz::parse(crate::tzdb::rule_text("Europe/Berlin").unwrap()).unwrap();
    let env = BuildEnv {
        now: Some(UnixSecs::new(NOW)),
        zone: "Europe/Berlin",
        rule: &rule,
        model: P_ORG_MODEL,
        audio: None,
    };
    let mut a = a;
    let op = build(&a, &commit, &env);
    let Op::Commit { outcome, .. } = &op else {
        panic!("a commit");
    };
    assert_eq!(outcome.changes.len(), 1, "{:?}", outcome.notes);
    assert!(matches!(outcome.changes[0].kind, ChangeKindRow::Delete));
    assert!(matches!(outcome.changes[0].before, FieldsRow::Whole(_)));
    assert_eq!(outcome.changes[0].phrase, "den heutigen Klettertermin");
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: NOW,
        op,
    };
    validate(&a, &record).expect("validates");
    apply(&mut a, &record).expect("applies");
    assert!(
        a.event(climbing).is_none(),
        "the event is gone from the agenda"
    );
    assert_eq!(a.events().count(), 1, "the dentist stays");

    let change = a.changes().next().expect("the record").id;
    let env = Env {
        now: Some(UnixSecs::new(NOW + 60)),
        zone: "Europe/Berlin",
    };
    let planned = plan_undo(&a, change, false, &env).expect("the delete is undoable");
    let record = Record {
        src: None,
        cmd: None,
        seq: 2,
        at: planned.at.get(),
        op: planned.op,
    };
    validate(&a, &record).expect("validates");
    apply(&mut a, &record).expect("applies");
    let back = a.event(climbing).expect("the event is back under its id");
    assert_eq!(a.text(back.title), "Klettern");
    assert_eq!(a.reminders(back.reminders).len(), 1, "with its reminder");
}

#[test]
fn a_delete_nobody_matches_is_a_note_and_deletes_nothing() {
    let a = agenda();
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 66);
    let draft = Round1 {
        changes: vec![delete("den Friseurtermin")],
        ..plain("Friseur")
    };
    fx.answer(&mut org, 66, draft);
    org.offers(id(66), offers_for(&a));
    let reply = OrgOutcome::Answer(FollowUp {
        changes: vec![ChangeMatch {
            change: 0,
            matches: vec![],
            clear: false,
            possible: vec![],
            question: None,
        }],
    });
    let out = org.follow_up_answered(id(66), 2, reply);
    let commit = commits(&out)[0].clone();
    let rule = tz::parse(crate::tzdb::rule_text("Europe/Berlin").unwrap()).unwrap();
    let env = BuildEnv {
        now: Some(UnixSecs::new(NOW)),
        zone: "Europe/Berlin",
        rule: &rule,
        model: P_ORG_MODEL,
        audio: None,
    };
    let Op::Commit { outcome, memo } = build(&a, &commit, &env) else {
        panic!("a commit");
    };
    assert!(outcome.changes.is_empty());
    assert!(
        memo.notes.iter().any(|n| n.contains("den Friseurtermin")),
        "{:?}",
        memo.notes
    );
}
