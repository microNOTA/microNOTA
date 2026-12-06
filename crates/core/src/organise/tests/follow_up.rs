// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The organiser's follow-up, rounds used up and answer round.

use super::rounds::{commits, ended, id, marks, plain, transient, Fx};
use crate::agenda::model::{ItemRef, QuestionId, TaskId};
use crate::organise::answer::OrgOutcome;
use crate::organise::answer::OrgReason;
use crate::organise::queue::OrgState;
use crate::organise::request::{Candidate, CandidateSet, Pending};
use crate::organise::resolve::{AnswerVerdict, Offer, Offers, Verdict};
use crate::organise::rounds::{AnswerTo, Commit, OrgCmd, OrgOutput, Organiser, Wire};
use crate::organise::schema::{
    AnswerRound, ChangeDraft, ChangeKind, ChangeMatch, DateOrigin, FollowUp, Resolution, Round1,
};
use crate::params::P_ORG_ROUNDS;
use crate::recording::RecordingId;
use crate::transcribe::answer::Problem;

fn task(n: u32) -> ItemRef {
    ItemRef::Task(TaskId::new(n).expect("valid id"))
}

fn offer(n: u32, title: &str) -> Offer {
    Offer {
        item: task(n),
        shown: Candidate {
            title: title.into(),
            project: None,
            date: None,
            clock: None,
            event: false,
        },
    }
}

fn offers() -> Offers {
    Offers {
        open_tasks: vec![offer(11, "Call the dentist"), offer(12, "Dentist invoice")],
        done_tasks: vec![],
        events: vec![offer(31, "Team lunch")],
        items: vec![],
    }
}

fn done(phrase: &str) -> ChangeDraft {
    ChangeDraft {
        kind: ChangeKind::Done,
        phrase: phrase.into(),
        all: false,
        new_date: None,
        new_time: None,
        day_part: None,
        weekend: false,
        date_origin: DateOrigin::Unknown,
    }
}

fn move_event(phrase: &str) -> ChangeDraft {
    ChangeDraft {
        kind: ChangeKind::RescheduleEvent,
        phrase: phrase.into(),
        all: false,
        new_date: Some("2026-10-25".into()),
        new_time: None,
        day_part: None,
        weekend: false,
        date_origin: DateOrigin::Explicit,
    }
}

fn round1(changes: Vec<ChangeDraft>) -> Round1 {
    Round1 {
        changes,
        ..plain("Changes")
    }
}

fn entry(change: i64, matched: Option<i64>, clear: bool, possible: &[i64]) -> ChangeMatch {
    ChangeMatch {
        change,
        matches: matched.into_iter().collect(),
        clear,
        possible: possible.to_vec(),
        question: Some("Which one?".into()),
    }
}

fn reply(entries: Vec<ChangeMatch>) -> OrgOutcome<FollowUp> {
    OrgOutcome::Answer(FollowUp { changes: entries })
}

/// A reply that contradicts itself: clear, with no match, and a candidate beside it.
fn muddled() -> OrgOutcome<FollowUp> {
    reply(vec![entry(0, None, true, &[2])])
}

/// Memo `n` started and answered with `changes`; its candidates are asked for and given.
fn at_follow_up(fx: &Fx, org: &mut Organiser, n: u32, changes: Vec<ChangeDraft>) -> Vec<OrgOutput> {
    fx.start(org, n);
    let out = fx.answer(org, n, round1(changes));
    assert!(
        matches!(out.as_slice(), [OrgOutput::NeedOffers { memo, .. }] if *memo == id(n)),
        "{out:?}"
    );
    org.offers(id(n), offers())
}

fn sent(out: &[OrgOutput]) -> Vec<(u32, u8, Wire, String)> {
    out.iter()
        .filter_map(|o| match o {
            OrgOutput::Send(OrgCmd::Send {
                job,
                round,
                wire,
                body,
            }) => Some((
                job.number(),
                *round,
                *wire,
                String::from_utf8(body.clone()).expect("utf-8"),
            )),
            _ => None,
        })
        .collect()
}

fn the_commit(out: &[OrgOutput]) -> &Commit {
    let all = commits(out);
    assert_eq!(all.len(), 1, "{out:?}");
    all[0]
}

#[test]
fn changes_in_round_one_ask_for_candidates_then_send_one_follow_up_with_all_of_them() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    let out = fx.answer(
        &mut org,
        1,
        round1(vec![done("the dentist task"), move_event("the team lunch")]),
    );
    assert_eq!(
        out,
        [OrgOutput::NeedOffers {
            memo: id(1),
            sets: vec![CandidateSet::OpenTasks, CandidateSet::Events]
        }],
        "no request yet: the candidates are taken now, when the follow-up is built"
    );
    assert!(org.busy());

    let out = org.offers(id(1), offers());
    let sent = sent(&out);
    assert_eq!(sent.len(), 1, "all the changes share one request");
    let (job, round, wire, body) = &sent[0];
    assert_eq!((*job, *round, *wire), (1, 2, Wire::FollowUp));
    for word in [
        "the dentist task",
        "the team lunch",
        "Open tasks:",
        "1. Call the dentist",
        "2. Dentist invoice",
        "Events:",
        "1. Team lunch",
    ] {
        assert!(body.contains(word), "{word} is in the body");
    }
    assert!(!body.contains("Done tasks:"), "no change looks there");
    assert!(body.contains("new date 2026-10-25"));
    assert!(
        body.contains("\"role\":\"user\",\"content\":\"Recorded: ") && body.contains("Calendar:"),
        "the follow-up carries the recording day, so 'today' means something: {body}"
    );
}

#[test]
fn a_clear_match_is_applied_in_the_commit() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    at_follow_up(&fx, &mut org, 1, vec![done("the dentist task")]);
    let out = org.follow_up_answered(id(1), 2, reply(vec![entry(0, Some(1), true, &[])]));
    let commit = the_commit(&out);
    assert_eq!(commit.memo, id(1));
    assert_eq!(commit.result.changes.len(), 1);
    assert_eq!(commit.changes.len(), 1);
    assert_eq!(commit.changes[0].change, 0);
    assert_eq!(commit.changes[0].verdict, Verdict::Apply(vec![task(11)]));
    assert!(
        sent(&out).is_empty(),
        "two requests: round 1 and the follow-up"
    );
    assert!(!ended(&out), "the commit is not confirmed yet");

    let out = org.committed(id(1));
    assert_eq!(marks(&out), [(1, OrgState::Organised)]);
    assert!(ended(&out));
}

#[test]
fn several_possible_candidates_come_back_as_a_question_with_the_candidates_kept() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    at_follow_up(&fx, &mut org, 1, vec![done("the dentist")]);
    let out = org.follow_up_answered(id(1), 2, reply(vec![entry(0, None, false, &[1, 2])]));
    assert_eq!(
        the_commit(&out).changes[0].verdict,
        Verdict::Ask {
            text: "Which one?".into(),
            candidates: vec![task(11), task(12)],
        }
    );
}

#[test]
fn no_candidate_is_not_found() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    at_follow_up(&fx, &mut org, 1, vec![done("the plumber")]);
    let out = org.follow_up_answered(id(1), 2, reply(vec![entry(0, None, false, &[])]));
    assert_eq!(the_commit(&out).changes[0].verdict, Verdict::NotFound);
}

#[test]
fn an_inconsistent_follow_up_is_sent_once_more_and_may_then_be_read() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    let first = at_follow_up(&fx, &mut org, 1, vec![done("the dentist task")]);
    let out = org.follow_up_answered(id(1), 2, muddled());
    let again = sent(&out);
    assert_eq!(again.len(), 1, "one more request: {out:?}");
    assert_eq!((again[0].1, again[0].2), (3, Wire::FollowUp));
    assert_eq!(
        again[0].3,
        sent(&first)[0].3,
        "the same question, asked again"
    );
    assert!(commits(&out).is_empty());
    assert_eq!(org.tries().count(id(1)), 1, "a round, not another attempt");

    let out = org.follow_up_answered(id(1), 3, reply(vec![entry(0, Some(2), true, &[])]));
    assert_eq!(
        the_commit(&out).changes[0].verdict,
        Verdict::Apply(vec![task(12)])
    );
}

#[test]
fn with_the_rounds_used_up_what_is_unresolved_becomes_a_question_never_a_guess() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    at_follow_up(
        &fx,
        &mut org,
        1,
        vec![done("the dentist task"), done("the invoice")],
    );
    let two = |first: ChangeMatch| reply(vec![first, entry(1, Some(2), true, &[])]);
    let out = org.follow_up_answered(id(1), 2, two(entry(0, None, true, &[2])));
    assert_eq!(sent(&out).len(), 1);
    assert_eq!(P_ORG_ROUNDS, 3);
    let out = org.follow_up_answered(id(1), 3, two(entry(0, None, true, &[2])));
    assert!(sent(&out).is_empty(), "no fourth round: {out:?}");
    let commit = the_commit(&out);
    assert_eq!(
        commit.changes[0].verdict,
        Verdict::Ask {
            text: String::new(),
            candidates: vec![task(12)],
        },
        "an empty text: the device words the question; no match was guessed"
    );
    assert_eq!(
        commit.changes[1].verdict,
        Verdict::Apply(vec![task(12)]),
        "what was read stays"
    );
}

#[test]
fn a_younger_memos_follow_up_waits_for_every_older_commit() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    let out = fx.answer(&mut org, 2, round1(vec![done("the dentist task")]));
    assert!(
        out.is_empty(),
        "memo 1 is older and still in flight: {out:?}"
    );

    let out = fx.answer(&mut org, 1, plain("Older"));
    assert_eq!(commits(&out).len(), 1);
    assert!(
        !out.iter()
            .any(|o| matches!(o, OrgOutput::NeedOffers { .. })),
        "memo 1's commit is not applied yet: its tasks are not in the lists"
    );

    let out = org.committed(id(1));
    assert!(
        matches!(out.as_slice(), [OrgOutput::Mark(..), OrgOutput::NeedOffers { memo, .. }] if *memo == id(2)),
        "{out:?}"
    );
}

#[test]
fn a_follow_up_runs_beside_a_younger_memos_first_round() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    fx.answer(&mut org, 1, round1(vec![done("the dentist task")]));
    let out = org.offers(id(1), offers());
    assert_eq!(sent(&out).len(), 1);
    assert_eq!(
        org.in_flight(),
        2,
        "memo 2's round 1 and memo 1's follow-up"
    );
}

#[test]
fn a_follow_up_waits_for_a_free_slot() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    fx.answer(&mut org, 1, round1(vec![done("the dentist task")]));
    fx.start(&mut org, 2);
    assert_eq!(org.in_flight(), 1, "memo 2's round 1 took the slot");
    let out = org.offers(id(1), offers());
    assert!(sent(&out).is_empty(), "no slot");
    let out = fx.answer(&mut org, 2, plain("Younger"));
    assert_eq!(
        sent(&out).iter().map(|s| (s.0, s.1)).collect::<Vec<_>>(),
        [(1, 2)],
        "the freed slot goes to the follow-up"
    );
}

#[test]
fn a_transient_follow_up_stores_nothing_and_counts_a_try() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    at_follow_up(&fx, &mut org, 1, vec![done("the dentist task")]);
    let out = org.follow_up_answered(id(1), 2, transient_follow_up());
    assert_eq!(marks(&out), [(1, OrgState::Queued)]);
    assert!(commits(&out).is_empty());
    assert!(ended(&out));
    assert_eq!(org.tries().count(id(1)), 1);
}

fn transient_follow_up() -> OrgOutcome<FollowUp> {
    match transient() {
        OrgOutcome::Transient(t) => OrgOutcome::Transient(t),
        _ => unreachable!("transient() is a transient"),
    }
}

#[test]
fn a_memo_permanent_follow_up_fails_the_memo_without_a_try() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    at_follow_up(&fx, &mut org, 1, vec![done("the dentist task")]);
    let out = org.follow_up_answered(id(1), 2, OrgOutcome::MemoPermanent(OrgReason::Refused));
    assert_eq!(marks(&out), [(1, OrgState::Failed(OrgReason::Refused))]);
    assert_eq!(org.tries().count(id(1)), 0);
}

#[test]
fn a_service_problem_sends_the_waiting_follow_ups_back_to_queued() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    fx.answer(&mut org, 2, round1(vec![done("the dentist task")]));
    fx.answer(&mut org, 1, round1(vec![done("the invoice")]));
    let out = org.offers(id(1), offers());
    assert_eq!(sent(&out).len(), 1);
    let out = org.follow_up_answered(id(1), 2, OrgOutcome::ServiceProblem(Problem::KeyRejected));
    assert_eq!(
        marks(&out),
        [(1, OrgState::Queued), (2, OrgState::Queued)],
        "memo 1 is queued without a try, memo 2 had not been sent"
    );
    assert!(out.contains(&OrgOutput::Problem(Problem::KeyRejected)));
    assert_eq!(org.tries().count(id(1)), 0);
    assert!(ended(&out));
}

#[test]
fn stale_or_foreign_follow_up_answers_are_ignored() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    at_follow_up(&fx, &mut org, 1, vec![done("the dentist task")]);
    let good = reply(vec![entry(0, Some(1), true, &[])]);
    assert!(org.follow_up_answered(id(1), 1, good.clone()).is_empty());
    assert!(org.follow_up_answered(id(9), 2, good.clone()).is_empty());
    assert!(
        fx.answer(&mut org, 1, plain("Round 1 again")).is_empty(),
        "a round-1 answer to a follow-up job"
    );
    assert!(org
        .answer_answered(id(1), 2, OrgOutcome::MemoPermanent(OrgReason::Refused))
        .is_empty());
    assert_eq!(commits(&org.follow_up_answered(id(1), 2, good)).len(), 1);
}

#[test]
fn offers_nobody_asked_for_are_ignored() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    assert!(org.offers(id(1), offers()).is_empty());
    fx.start(&mut org, 1);
    assert!(
        org.offers(id(1), offers()).is_empty(),
        "round 1 is in flight"
    );
    fx.answer(&mut org, 1, round1(vec![done("the dentist task")]));
    assert_eq!(sent(&org.offers(id(1), offers())).len(), 1);
    assert!(org.offers(id(1), offers()).is_empty(), "a second reply");
}

#[test]
fn a_delete_while_the_candidates_are_awaited_cancels_the_job() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    fx.answer(&mut org, 1, round1(vec![done("the dentist task")]));
    let out = org.cancel(id(1));
    assert_eq!(out, [OrgOutput::Ended]);
    assert!(org.offers(id(1), offers()).is_empty());
}

#[test]
fn a_delete_during_the_follow_up_drops_the_request() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    at_follow_up(&fx, &mut org, 1, vec![done("the dentist task")]);
    let out = org.cancel(id(1));
    assert!(out.contains(&OrgOutput::Send(OrgCmd::Cancel(id(1)))));
    assert!(org
        .follow_up_answered(id(1), 2, reply(vec![entry(0, Some(1), true, &[])]))
        .is_empty());
}

#[test]
fn the_session_ending_requeues_a_job_in_every_follow_up_stage() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    fx.answer(&mut org, 2, round1(vec![done("the invoice")]));
    fx.answer(&mut org, 1, round1(vec![done("the dentist task")]));
    let out = org.abort();
    let mut queued = marks(&out);
    queued.sort_by_key(|m| m.0);
    assert_eq!(queued, [(1, OrgState::Queued), (2, OrgState::Queued)]);
    assert!(ended(&out));
    assert!(!org.busy());
}

#[test]
fn a_commit_failure_after_the_follow_up_keeps_the_memo_queued() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    at_follow_up(&fx, &mut org, 1, vec![done("the dentist task")]);
    org.follow_up_answered(id(1), 2, reply(vec![entry(0, Some(1), true, &[])]));
    let out = org.commit_failed(id(1));
    assert_eq!(marks(&out), [(1, OrgState::Queued)]);
    assert_eq!(org.tries().count(id(1)), 1);
}

#[test]
fn debug_prints_no_phrase_no_title_and_no_question() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    let mut all = Vec::new();
    all.extend(fx.start(&mut org, 1));
    all.extend(fx.answer(&mut org, 1, round1(vec![done("the plumber Klempner")])));
    all.extend(org.offers(id(1), offers()));
    let printed = format!("{all:?} {org:?}");
    assert!(!printed.contains("Klempner"), "{printed}");
    assert!(!printed.contains("dentist"), "{printed}");
    all = org.follow_up_answered(id(1), 2, reply(vec![entry(0, None, false, &[1, 2])]));
    let printed = format!("{all:?} {org:?}");
    assert!(!printed.contains("Which one?"), "{printed}");
    assert!(printed.contains("Ask(<2 candidates>)"), "{printed}");
}

// --- the answer round ---------------------------------------------------------------------------

fn question() -> QuestionId {
    QuestionId::new(5).expect("valid id")
}

fn pending_change() -> ChangeDraft {
    done("the dentist")
}

fn start_answer(fx: &Fx, org: &mut Organiser, n: u32, transcript: Option<&str>) -> Vec<OrgOutput> {
    let draft = pending_change();
    let list = offers().open_tasks;
    let to = AnswerTo {
        question: question(),
        text: "Which dentist task?",
        pending: Pending::Change(&draft),
        offers: Some((CandidateSet::OpenTasks, &list)),
    };
    org.start_answer(id(n), &to, transcript, &fx.context())
}

fn resolve_with(matched: Option<i64>) -> OrgOutcome<AnswerRound> {
    OrgOutcome::Answer(AnswerRound {
        resolution: Resolution::Resolve,
        matches: matched.into_iter().collect(),
        new_date: None,
        new_time: None,
        question: None,
    })
}

fn answer_commit(out: &[OrgOutput]) -> &crate::organise::rounds::AnswerCommit {
    let found: Vec<_> = out
        .iter()
        .filter_map(|o| match o {
            OrgOutput::AnswerCommit(commit) => Some(&**commit),
            _ => None,
        })
        .collect();
    assert_eq!(found.len(), 1, "{out:?}");
    found[0]
}

#[test]
fn an_answer_takes_one_round_with_its_question_and_candidates() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    let out = start_answer(&fx, &mut org, 9, Some("The second one."));
    assert_eq!(marks(&out), [(9, OrgState::Working)]);
    let sent = sent(&out);
    assert_eq!((sent[0].0, sent[0].1, sent[0].2), (9, 1, Wire::Answer));
    for word in [
        "Which dentist task?",
        "The second one.",
        "Open tasks:",
        "2. Dentist invoice",
        "done · ",
        "the dentist",
    ] {
        assert!(sent[0].3.contains(word), "{word}");
    }
}

#[test]
fn an_answer_that_resolves_is_one_answer_commit() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    start_answer(&fx, &mut org, 9, Some("The second one."));
    let out = org.answer_answered(id(9), 1, resolve_with(Some(2)));
    let commit = answer_commit(&out);
    assert_eq!((commit.answer, commit.question), (id(9), question()));
    assert_eq!(
        commit.verdict,
        AnswerVerdict::Resolve {
            items: vec![task(12)],
            new_date: None,
            new_time: None
        }
    );
    assert!(commits(&out).is_empty());

    let out = org.committed(id(9));
    assert!(
        marks(&out).is_empty(),
        "the question ends an answer, never a mark"
    );
    assert!(ended(&out));
    assert!(!org.busy());
}

#[test]
fn never_mind_drops_the_question() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    start_answer(&fx, &mut org, 9, Some("Never mind."));
    let out = org.answer_answered(
        id(9),
        1,
        OrgOutcome::Answer(AnswerRound {
            resolution: Resolution::Drop,
            matches: vec![],
            new_date: None,
            new_time: None,
            question: None,
        }),
    );
    assert_eq!(answer_commit(&out).verdict, AnswerVerdict::Drop);
}

#[test]
fn an_unclear_answer_raises_one_follow_up_question() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    start_answer(&fx, &mut org, 9, Some("The other one, maybe."));
    let out = org.answer_answered(
        id(9),
        1,
        OrgOutcome::Answer(AnswerRound {
            resolution: Resolution::Unclear,
            matches: vec![],
            new_date: None,
            new_time: None,
            question: Some("The call or the invoice?".into()),
        }),
    );
    assert_eq!(
        answer_commit(&out).verdict,
        AnswerVerdict::Unclear {
            text: "The call or the invoice?".into()
        }
    );
}

#[test]
fn an_answer_that_cannot_be_read_is_a_transient_bad_answer() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    start_answer(&fx, &mut org, 9, Some("The second one."));
    let out = org.answer_answered(id(9), 1, resolve_with(None));
    assert_eq!(marks(&out), [(9, OrgState::Queued)]);
    assert!(out.iter().all(|o| !matches!(o, OrgOutput::AnswerCommit(_))));
    assert_eq!(org.tries().count(id(9)), 1);
    assert!(ended(&out));
}

#[test]
fn an_answer_without_a_transcript_fails_at_once() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    let out = start_answer(&fx, &mut org, 9, None);
    assert_eq!(
        marks(&out),
        [
            (9, OrgState::Working),
            (9, OrgState::Failed(OrgReason::NoTranscript))
        ]
    );
    assert!(sent(&out).is_empty());
    assert!(ended(&out));
}

#[test]
fn a_series_question_is_answered_with_a_date_and_no_candidates() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    let to = AnswerTo {
        question: question(),
        text: "Until when does it repeat?",
        pending: Pending::Text("water the plants every week"),
        offers: None,
    };
    let out = org.start_answer(
        id(9),
        &to,
        Some("Until the end of the year."),
        &fx.context(),
    );
    let body = &sent(&out)[0].3;
    assert!(body.contains("water the plants every week"));
    assert!(!body.contains("Open tasks"));
    let out = org.answer_answered(
        id(9),
        1,
        OrgOutcome::Answer(AnswerRound {
            resolution: Resolution::Resolve,
            matches: vec![],
            new_date: Some("2026-12-31".into()),
            new_time: None,
            question: None,
        }),
    );
    let AnswerVerdict::Resolve {
        items, new_date, ..
    } = &answer_commit(&out).verdict
    else {
        panic!("resolved");
    };
    assert!(items.is_empty());
    assert_eq!(*new_date, crate::date::CivilDate::new(2026, 12, 31));
}

#[test]
fn an_answer_commits_in_recording_order_with_the_memos() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 4);
    start_answer(&fx, &mut org, 9, Some("The second one."));
    let out = org.answer_answered(id(9), 1, resolve_with(Some(1)));
    assert!(out.is_empty(), "memo 4 is older and still in flight");
    let out = fx.answer(&mut org, 4, plain("Older"));
    assert_eq!(commits(&out).len(), 1);
    assert!(out.iter().all(|o| !matches!(o, OrgOutput::AnswerCommit(_))));
    let out = org.committed(id(4));
    assert_eq!(answer_commit(&out).answer, id(9));
}

#[test]
fn a_delete_of_the_answer_recording_cancels_its_job() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    start_answer(&fx, &mut org, 9, Some("The second one."));
    let out = org.cancel(id(9));
    assert!(out.contains(&OrgOutput::Send(OrgCmd::Cancel(id(9)))));
    assert!(org
        .answer_answered(id(9), 1, resolve_with(Some(1)))
        .is_empty());
}

#[test]
fn an_answer_job_does_not_take_a_memos_reply() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    start_answer(&fx, &mut org, 9, Some("The second one."));
    assert!(fx.answer(&mut org, 9, plain("Memo")).is_empty());
    assert!(org
        .follow_up_answered(id(9), 1, transient_follow_up())
        .is_empty());
}

#[test]
fn the_wire_of_a_started_memo_is_round_one() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    let out = fx.start(&mut org, 1);
    assert_eq!(sent(&out)[0].2, Wire::Round1);
    let _: RecordingId = id(1);
}
