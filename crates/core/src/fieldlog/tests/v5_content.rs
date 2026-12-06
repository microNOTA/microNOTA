// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The content switch's lines (feature `fieldlog-content`): the title of a memo on its
//! attempt lines once round 1 gave it, the service's message on the wire lines, and none of the
//! words the switch never logs.

use super::*;
use crate::app::{OrgEvent, OrgReply};
use crate::organise::answer::OrgOutcome;
use crate::organise::rounds::{OrgCmd, Wire};
use crate::organise::schema::Round1;
use crate::usage::Usage;

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("a valid number")
}

fn round1(title: &str) -> Round1 {
    Round1 {
        language: "en".into(),
        title: title.into(),
        summary: vec!["Spoken summary words".into()],
        tags: vec![],
        people: vec![],
        projects: vec![],
        events: vec![],
        tasks: vec![],
        changes: vec![],
    }
}

fn org_round(s: &mut Session, now: u64, memo: u32, round: u8, outcome: Option<Round1>) {
    s.effect(
        at(now),
        &Effect::Org(OrgCmd::Send {
            job: id(memo),
            round,
            wire: Wire::Round1,
            body: vec![0; 10],
        }),
    );
    let outcome = match outcome {
        Some(answer) => OrgOutcome::Answer(answer),
        None => OrgOutcome::SchemaRejected,
    };
    s.event(
        at(now + 100),
        &Event::Org(OrgEvent::Answer {
            job: id(memo),
            round,
            reply: Box::new(OrgReply::Round1(outcome)),
            usage: Usage::default(),
        }),
    );
}

#[test]
fn the_title_round_1_gave_is_on_that_line_and_the_later_ones_of_the_memo() {
    let mut s = session(WakeReason::ButtonA, start());
    let title = "Dentist visit, \"Tuesday\" and a very long way past the limit";
    org_round(&mut s, 1_000, 7, 1, Some(round1(title)));
    org_round(&mut s, 2_000, 7, 2, None);
    org_round(&mut s, 3_000, 8, 1, None);
    let (_, block) = tail_of(&mut s, &Probes::default());
    let org: Vec<&str> = block.lines().filter(|l| l.contains(",k=org,")).collect();
    assert_eq!(org.len(), 3, "{org:?}");
    let cut = "Dentist visit; 'Tuesday' and a very long";
    assert_eq!(cut.chars().count(), 40);
    assert!(
        org[0].ends_with(&format!(",n=1,fs=na,ttl=\"{cut}\"")),
        "{}",
        org[0]
    );
    assert!(
        org[1].ends_with(&format!(",n=2,fs=na,ttl=\"{cut}\"")),
        "{}",
        org[1]
    );
    assert!(
        org[2].ends_with(",n=3,fs=na,ttl=\"\""),
        "a memo without a title: {}",
        org[2]
    );
    assert!(!block.contains("Spoken summary"), "{block}");
}

#[test]
fn the_services_message_is_on_the_wire_lines_and_nothing_else_of_the_body() {
    let mut s = session(WakeReason::ButtonA, start());
    let (_, block) = tail_of(&mut s, &probes_with_records());
    let wire: Vec<&str> = block
        .lines()
        .filter(|l| l.contains(",k=tx,") || l.contains(",k=org,"))
        .collect();
    assert!(
        wire.contains(
            &"E,boot=4,up=15000,k=tx,bytes=100,ms=900,class=transient,err=\"Slow down; please\""
        ),
        "{wire:?}"
    );
    assert!(
        wire.iter().any(|l| l.ends_with("class=ok,ti=800,to=120")),
        "{wire:?}"
    );
}

fn probes_with_records() -> Probes {
    Probes {
        records: vec![
            Record::Tx {
                bytes: 100,
                ms: 900,
                class: "transient",
                err: Some("Slow down; please".to_string()),
                up_ms: 15_000,
            },
            Record::Org {
                round: 1,
                ms: 4_500,
                class: "ok",
                tokens_in: 800,
                tokens_out: 120,
                err: None,
                up_ms: 20_000,
            },
        ],
        ..Probes::default()
    }
}
