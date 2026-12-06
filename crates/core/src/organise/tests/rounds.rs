// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The organiser's round 1: the request, the parallel slots, commits in recording order, the
//! transient and permanent failures, cancel and abort.

use crate::date::{CivilDate, Clock, LocalDateTime};
use crate::organise::answer::check::{CheckCtx, Checked};
use crate::organise::answer::{OrgOutcome, OrgReason};
use crate::organise::dayparts::Defaults;
use crate::organise::queue::OrgState;
use crate::organise::request::Context;
use crate::organise::rounds::{Commit, OrgCmd, OrgOutput, Organiser};
use crate::organise::schema::{
    ChangeDraft, ChangeKind, DateOrigin, ReminderDraft, Round1, TaskDraft,
};
use crate::params::{K_ORG_TRANSCRIPT_MAX, P_ORG_PARALLEL, P_ORG_TRIES};
use crate::recording::RecordingId;
use crate::time::UnixSecs;
use crate::transcribe::answer::{Problem, Transient};
use crate::tz::{self, TzRule};

pub(super) fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("valid id")
}

fn rule() -> TzRule {
    tz::parse(crate::tzdb::rule_text("Europe/Berlin").unwrap()).unwrap()
}

pub(super) struct Fx {
    rule: TzRule,
    projects: Vec<String>,
    tags: Vec<String>,
}

impl Fx {
    pub(super) fn new() -> Fx {
        Fx {
            rule: rule(),
            projects: vec!["Haus".into()],
            tags: vec![],
        }
    }

    pub(super) fn context(&self) -> Context<'_> {
        Context {
            recorded: Some(UnixSecs::new(1_792_000_000)),
            zone: "Europe/Berlin",
            rule: &self.rule,
            projects: &self.projects,
            tags: &self.tags,
            spelling: &[],
        }
    }

    pub(super) fn check_ctx(&self) -> CheckCtx<'_> {
        CheckCtx {
            recorded: Some(LocalDateTime {
                date: CivilDate::new(2026, 10, 22).unwrap(),
                clock: Clock::new(9, 0).unwrap(),
            }),
            projects: &self.projects,
            project_aliases: &[],
            project_parents: &[],
            tags: &self.tags,
            project_slots: 5,
            tag_slots: 5,
            questions_waiting: 0,
            defaults: Defaults::default(),
        }
    }

    pub(super) fn start(&self, org: &mut Organiser, n: u32) -> Vec<OrgOutput> {
        org.start(id(n), Some("Buy milk tomorrow."), &self.context())
    }

    pub(super) fn answer(&self, org: &mut Organiser, n: u32, draft: Round1) -> Vec<OrgOutput> {
        org.round1_answered(id(n), 1, OrgOutcome::Answer(draft), &self.check_ctx())
    }

    pub(super) fn outcome(
        &self,
        org: &mut Organiser,
        n: u32,
        outcome: OrgOutcome<Round1>,
    ) -> Vec<OrgOutput> {
        org.round1_answered(id(n), 1, outcome, &self.check_ctx())
    }
}

pub(super) fn plain(title: &str) -> Round1 {
    Round1 {
        language: "en".into(),
        title: title.into(),
        summary: vec!["A point".into()],
        tags: vec![],
        people: vec![],
        projects: vec![],
        events: vec![],
        tasks: vec![TaskDraft {
            title: "Buy milk".into(),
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

pub(super) fn with_change(title: &str) -> Round1 {
    Round1 {
        changes: vec![ChangeDraft {
            kind: ChangeKind::Done,
            phrase: "the dentist task".into(),
            all: false,
            new_date: None,
            new_time: None,
            day_part: None,
            weekend: false,
            date_origin: DateOrigin::Unknown,
        }],
        ..plain(title)
    }
}

pub(super) fn transient() -> OrgOutcome<Round1> {
    OrgOutcome::Transient(Transient::http(503, None))
}

pub(super) fn sends(out: &[OrgOutput]) -> Vec<RecordingId> {
    out.iter()
        .filter_map(|o| match o {
            OrgOutput::Send(OrgCmd::Send { job, .. }) => Some(*job),
            _ => None,
        })
        .collect()
}

pub(super) fn commits(out: &[OrgOutput]) -> Vec<&Commit> {
    out.iter()
        .filter_map(|o| match o {
            OrgOutput::Commit(commit) => Some(&**commit),
            _ => None,
        })
        .collect()
}

pub(super) fn marks(out: &[OrgOutput]) -> Vec<(u32, OrgState)> {
    out.iter()
        .filter_map(|o| match o {
            OrgOutput::Mark(memo, state) => Some((memo.number(), *state)),
            _ => None,
        })
        .collect()
}

pub(super) fn ended(out: &[OrgOutput]) -> bool {
    out.contains(&OrgOutput::Ended)
}

#[test]
fn start_marks_working_and_sends_round_one() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    let out = fx.start(&mut org, 7);
    assert_eq!(marks(&out), [(7, OrgState::Working)]);
    assert_eq!(sends(&out), [id(7)]);
    let Some(OrgOutput::Send(OrgCmd::Send { round, body, .. })) = out.get(1) else {
        panic!("a send follows the mark: {out:?}");
    };
    assert_eq!(*round, 1);
    let text = String::from_utf8(body.clone()).unwrap();
    assert!(text.contains("Buy milk tomorrow."));
    assert!(text.contains("Recorded:"), "the context block is there");
    assert!(org.busy());
    assert_eq!(org.in_flight(), 1);
}

#[test]
fn an_answer_without_changes_is_one_commit() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 7);
    let out = fx.answer(&mut org, 7, plain("Shopping"));
    let commits = commits(&out);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].memo, id(7));
    assert_eq!(commits[0].result.title, "Shopping");
    assert_eq!(commits[0].result.tasks.len(), 1);
    assert!(!ended(&out), "the commit is not confirmed yet");
    assert!(org.busy());

    let out = org.committed(id(7));
    assert_eq!(marks(&out), [(7, OrgState::Organised)]);
    assert!(ended(&out));
    assert!(!org.busy());
}

#[test]
fn the_default_is_the_parameter() {
    let fx = Fx::new();
    let mut org = Organiser::default();
    assert_eq!(P_ORG_PARALLEL, 1);
    fx.start(&mut org, 1);
    assert!(!org.has_room(), "one request fills the single slot");
}

#[test]
fn one_slot_sends_one_request_and_the_next_when_the_answer_is_in() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    assert!(org.has_room());
    assert_eq!(sends(&fx.start(&mut org, 1)), [id(1)]);
    assert!(!org.has_room());
    let out = fx.start(&mut org, 2);
    assert_eq!(marks(&out), [(2, OrgState::Working)]);
    assert!(sends(&out).is_empty(), "no free slot: memo 2 waits");
    assert_eq!(org.in_flight(), 1);

    let out = fx.answer(&mut org, 1, plain("One"));
    assert_eq!(
        sends(&out),
        [id(2)],
        "the slot is free as soon as 1 answered"
    );
    assert_eq!(commits(&out).len(), 1);
    assert_eq!(org.in_flight(), 1);
}

#[test]
fn two_slots_send_two_requests_at_once_and_hold_the_third() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    assert_eq!(sends(&fx.start(&mut org, 1)), [id(1)]);
    assert!(org.has_room());
    assert_eq!(sends(&fx.start(&mut org, 2)), [id(2)]);
    assert!(!org.has_room());
    assert!(sends(&fx.start(&mut org, 3)).is_empty());
    assert_eq!(org.in_flight(), 2);

    let out = fx.answer(&mut org, 2, plain("Two"));
    assert_eq!(sends(&out), [id(3)]);
    assert_eq!(org.in_flight(), 2);
}

#[test]
fn a_pause_holds_every_request_and_the_end_of_it_sends_them_oldest_first() {
    // nothing is lost or counted while paused
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    assert!(org.set_paused(true).is_empty());
    assert!(org.is_paused());
    assert!(!org.has_room());
    assert!(sends(&fx.start(&mut org, 4)).is_empty());
    assert!(sends(&fx.start(&mut org, 2)).is_empty());
    assert_eq!(org.in_flight(), 0);
    assert!(org.busy());
    assert_eq!(org.tries().count(id(2)) + org.tries().count(id(4)), 0);
    assert!(org.set_paused(true).is_empty(), "again is no change");
    let out = org.set_paused(false);
    assert_eq!(sends(&out), [id(2), id(4)]);
    assert_eq!(org.in_flight(), 2);
    assert!(org.set_paused(false).is_empty());
}

#[test]
fn a_pause_does_not_touch_a_request_in_flight_and_holds_the_next_one() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    assert_eq!(sends(&fx.start(&mut org, 1)), [id(1)]);
    fx.start(&mut org, 2);
    org.set_paused(true);
    assert_eq!(org.in_flight(), 1);
    let out = fx.answer(&mut org, 1, plain("One"));
    assert!(
        sends(&out).is_empty(),
        "memo 2 waits for the end of the pause"
    );
    assert_eq!(commits(&out).len(), 1, "a commit is local work and goes on");
    assert_eq!(sends(&org.set_paused(false)), [id(2)]);
}

#[test]
fn waiting_requests_go_out_oldest_first() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 5);
    fx.start(&mut org, 9);
    fx.start(&mut org, 6);
    let out = fx.answer(&mut org, 5, plain("Five"));
    assert_eq!(sends(&out), [id(6)]);
}

#[test]
fn zero_is_one_slot() {
    let fx = Fx::new();
    let mut org = Organiser::new(0);
    fx.start(&mut org, 1);
    assert!(sends(&fx.start(&mut org, 2)).is_empty());
}

#[test]
fn a_memo_that_finishes_first_waits_for_the_older_commit() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);

    let out = fx.answer(&mut org, 2, plain("Younger"));
    assert!(commits(&out).is_empty(), "memo 1 has not answered yet");
    assert!(org.busy());

    let out = fx.answer(&mut org, 1, plain("Older"));
    let commits_out = commits(&out);
    assert_eq!(commits_out.len(), 1, "one commit at a time");
    assert_eq!(commits_out[0].memo, id(1));

    let out = org.committed(id(1));
    assert_eq!(marks(&out), [(1, OrgState::Organised)]);
    let commits_out = commits(&out);
    assert_eq!(commits_out.len(), 1);
    assert_eq!(commits_out[0].memo, id(2));
    assert_eq!(commits_out[0].result.title, "Younger");
    assert!(!ended(&out));

    let out = org.committed(id(2));
    assert!(ended(&out));
}

#[test]
fn the_older_memo_may_start_after_the_younger_and_still_commits_first() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 4);
    fx.start(&mut org, 3);
    let out = fx.answer(&mut org, 4, plain("Four"));
    assert!(commits(&out).is_empty());
    let out = fx.answer(&mut org, 3, plain("Three"));
    assert_eq!(commits(&out)[0].memo, id(3));
}

#[test]
fn a_failed_older_memo_no_longer_holds_the_younger_back() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    fx.answer(&mut org, 2, plain("Younger"));
    let out = fx.outcome(&mut org, 1, OrgOutcome::MemoPermanent(OrgReason::Refused));
    assert_eq!(marks(&out), [(1, OrgState::Failed(OrgReason::Refused))]);
    assert_eq!(commits(&out)[0].memo, id(2));
    assert!(!ended(&out));
}

#[test]
fn a_transient_failure_counts_a_try_and_stores_nothing() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    let out = fx.outcome(&mut org, 1, transient());
    assert_eq!(marks(&out), [(1, OrgState::Queued)]);
    assert!(commits(&out).is_empty());
    assert!(ended(&out));
    assert!(!org.busy());
    assert_eq!(org.tries().count(id(1)), 1);
    assert!(!org.tries().used_up(id(1)));

    for _ in 1..P_ORG_TRIES {
        fx.start(&mut org, 1);
        fx.outcome(&mut org, 1, transient());
    }
    assert!(org.tries().used_up(id(1)));
}

#[test]
fn an_answer_that_fails_the_check_is_a_transient_bad_answer() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    let mut draft = plain("Reminder");
    draft.tasks[0].reminders = vec![ReminderDraft {
        at_date: None,
        at_time: None,
        day_part: None,
        weekend: false,
        before_minutes: Some(30),
        phrase: None,
        question: None,
    }];
    let out = fx.answer(&mut org, 1, draft);
    assert_eq!(marks(&out), [(1, OrgState::Queued)]);
    assert_eq!(org.tries().count(id(1)), 1);
    assert!(commits(&out).is_empty());
}

#[test]
fn a_memo_permanent_answer_fails_the_memo_without_a_try() {
    let fx = Fx::new();
    for (outcome, reason) in [
        (
            OrgOutcome::MemoPermanent(OrgReason::Refused),
            OrgReason::Refused,
        ),
        (
            OrgOutcome::MemoPermanent(OrgReason::TooLong),
            OrgReason::TooLong,
        ),
        (OrgOutcome::SchemaRejected, OrgReason::BadAnswer),
    ] {
        let mut org = Organiser::new(1);
        fx.start(&mut org, 1);
        let out = fx.outcome(&mut org, 1, outcome);
        assert_eq!(marks(&out), [(1, OrgState::Failed(reason))]);
        assert!(ended(&out));
        assert_eq!(org.tries().count(id(1)), 0);
    }
}

#[test]
fn a_missing_or_empty_transcript_fails_the_memo_at_once() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    let out = org.start(id(1), None, &fx.context());
    assert_eq!(
        marks(&out),
        [
            (1, OrgState::Working),
            (1, OrgState::Failed(OrgReason::NoTranscript))
        ]
    );
    assert!(sends(&out).is_empty());
    assert!(ended(&out));
    assert!(!org.busy());

    let out = org.start(id(2), Some("  \n "), &fx.context());
    assert_eq!(
        marks(&out)[1],
        (2, OrgState::Failed(OrgReason::NoTranscript))
    );
}

#[test]
fn a_transcript_over_the_limit_fails_the_memo() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    let long = "a".repeat(K_ORG_TRANSCRIPT_MAX.get() as usize + 1);
    let out = org.start(id(1), Some(&long), &fx.context());
    assert_eq!(marks(&out)[1], (1, OrgState::Failed(OrgReason::TooLong)));
    assert!(!org.busy());
}

#[test]
fn an_unsendable_memo_does_not_end_the_others() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    let out = org.start(id(2), None, &fx.context());
    assert!(!ended(&out), "memo 1 is still in flight");
    assert!(org.busy());
}

#[test]
fn an_answer_with_changes_waits_for_its_turn_before_the_follow_up() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    let out = fx.answer(&mut org, 1, with_change("Changes"));
    assert!(
        matches!(out.as_slice(), [OrgOutput::NeedOffers { memo, .. }] if *memo == id(1)),
        "the oldest memo asks for its candidates: {out:?}"
    );
    assert!(org.busy());
    assert_eq!(org.in_flight(), 1);
    let out = fx.answer(&mut org, 2, plain("Younger"));
    assert!(
        commits(&out).is_empty(),
        "the older memo's changes come first"
    );
}

#[test]
fn cancel_drops_a_request_in_flight_and_discards_its_answer() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);

    let out = org.cancel(id(1));
    assert_eq!(out[0], OrgOutput::Send(OrgCmd::Cancel(id(1))));
    assert_eq!(sends(&out), [id(2)], "the freed slot goes to memo 2");
    assert!(
        marks(&out).is_empty(),
        "the recording is gone: no state to mark"
    );
    assert!(!ended(&out));

    let late = fx.answer(&mut org, 1, plain("Too late"));
    assert!(late.is_empty(), "the answer of a cancelled job is dropped");
    assert_eq!(org.in_flight(), 1);
}

#[test]
fn cancel_discards_a_finished_answer_and_releases_the_next_commit() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    assert!(fx.answer(&mut org, 2, plain("Younger")).is_empty());
    let out = org.cancel(id(1));
    assert_eq!(out[0], OrgOutput::Send(OrgCmd::Cancel(id(1))));
    assert_eq!(
        commits(&out)[0].memo,
        id(2),
        "memo 1 no longer holds memo 2 back"
    );

    let out = org.cancel(id(2));
    assert_eq!(
        out,
        [OrgOutput::Ended],
        "a commit in hand is the app's to undo: no request to drop"
    );
    assert!(!org.busy());
}

#[test]
fn cancel_of_the_only_job_ends() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    let out = org.cancel(id(1));
    assert!(ended(&out));
    assert!(!org.busy());
    assert!(org.cancel(id(1)).is_empty(), "an unknown job is nothing");
}

#[test]
fn cancel_of_a_waiting_job_sends_no_cancel() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    let out = org.cancel(id(2));
    assert!(out.is_empty());
    assert_eq!(org.in_flight(), 1);
}

#[test]
fn commit_failed_keeps_the_memo_queued_and_counts_a_try() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    fx.answer(&mut org, 1, plain("One"));
    let out = org.commit_failed(id(1));
    assert_eq!(marks(&out), [(1, OrgState::Queued)]);
    assert!(ended(&out));
    assert_eq!(org.tries().count(id(1)), 1);
}

#[test]
fn a_confirmation_without_a_commit_is_ignored() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    assert!(org.committed(id(1)).is_empty(), "still in flight");
    assert!(org.commit_failed(id(1)).is_empty());
    assert!(org.committed(id(9)).is_empty());
    assert!(org.busy());
}

#[test]
fn a_stale_or_foreign_answer_is_ignored() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    let out = org.round1_answered(id(1), 2, OrgOutcome::Answer(plain("x")), &fx.check_ctx());
    assert!(out.is_empty());
    let out = fx.answer(&mut org, 8, plain("x"));
    assert!(out.is_empty());
    assert_eq!(org.in_flight(), 1);
}

#[test]
fn a_service_problem_requeues_without_a_try_and_stops_the_sending() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    let out = fx.outcome(
        &mut org,
        1,
        OrgOutcome::ServiceProblem(Problem::KeyRejected),
    );
    assert_eq!(
        marks(&out),
        [(1, OrgState::Queued), (2, OrgState::Queued)],
        "the unsent memo goes back too"
    );
    assert!(out.contains(&OrgOutput::Problem(Problem::KeyRejected)));
    assert!(sends(&out).is_empty());
    assert_eq!(org.tries().count(id(1)), 0);
    assert!(ended(&out));
    assert_eq!(out.last(), Some(&OrgOutput::Ended));
    assert!(!org.has_room());
    assert!(
        fx.start(&mut org, 3).is_empty(),
        "nothing starts until the session ends"
    );

    org.abort();
    assert!(org.has_room());
    assert_eq!(sends(&fx.start(&mut org, 3)), [id(3)]);
}

#[test]
fn a_service_problem_does_not_lose_an_answer_already_in() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    fx.answer(&mut org, 2, plain("Younger"));
    let out = fx.outcome(&mut org, 1, OrgOutcome::ServiceProblem(Problem::NoCredit));
    assert_eq!(commits(&out)[0].memo, id(2));
    assert!(!ended(&out));
}

#[test]
fn abort_requeues_what_is_open_and_keeps_a_commit_in_hand() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    fx.start(&mut org, 3);
    fx.answer(&mut org, 1, plain("One"));
    fx.outcome(&mut org, 2, transient());
    assert_eq!(org.tries().count(id(2)), 1);

    let out = org.abort();
    assert_eq!(
        out,
        [
            OrgOutput::Send(OrgCmd::Cancel(id(3))),
            OrgOutput::Mark(id(3), OrgState::Queued),
        ]
    );
    assert!(org.busy(), "memo 1 is still being committed");
    assert_eq!(
        org.tries().count(id(2)),
        0,
        "the tries end with the session"
    );

    let out = org.committed(id(1));
    assert!(ended(&out));
}

#[test]
fn abort_of_an_idle_organiser_is_silent() {
    let mut org = Organiser::new(1);
    assert!(org.abort().is_empty());
}

#[test]
fn debug_prints_no_transcript_and_no_answer() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    let mut all = fx.start(&mut org, 1);
    all.extend(fx.answer(&mut org, 1, plain("Secret title")));
    let printed = format!("{all:?} {org:?}");
    assert!(!printed.contains("Buy milk"), "{printed}");
    assert!(!printed.contains("Secret"), "{printed}");
    assert!(printed.contains("Send(job 1, round 1, Round1, <"));
}

#[test]
fn a_commit_carries_the_checked_result() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 3);
    let out = fx.answer(&mut org, 3, plain("Shopping"));
    let direct: Checked = crate::organise::answer::check::check(
        plain("Shopping"),
        &fx.check_ctx(),
        crate::organise::limits::Limits::SHORT,
    )
    .expect("checks");
    assert_eq!(commits(&out)[0].result, direct);
}

#[test]
fn a_memo_is_checked_with_the_limits_of_its_own_transcript() {
    // the limits are fixed when the job starts, from the transcript it sent
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    org.start(id(1), Some(&"word ".repeat(3_600)), &fx.context());
    org.start(id(2), Some("Buy milk tomorrow."), &fx.context());
    let many = |n: usize| Round1 {
        tasks: (0..n).map(|_| plain("x").tasks.remove(0)).collect(),
        summary: (0..n).map(|k| format!("point {k}")).collect(),
        ..plain("Many")
    };
    let long = fx.answer(&mut org, 1, many(30));
    let mut short = fx.answer(&mut org, 2, many(30));
    short.extend(org.committed(id(1)));
    let (long, short) = (&commits(&long)[0].result, &commits(&short)[0].result);
    assert_eq!((long.tasks.len(), long.summary.len()), (25, 8));
    assert_eq!((short.tasks.len(), short.summary.len()), (10, 3));
}

// --- What a memo's requests cost --------------------------------------------

use crate::usage::Usage;

#[test]
fn a_commit_carries_the_sum_of_the_memos_requests_the_failed_ones_too() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    // a try that failed on a transient answer still cost its tokens
    org.counted(id(1), &Usage::tokens(1_000, 0));
    fx.outcome(&mut org, 1, transient());
    fx.start(&mut org, 1);
    org.counted(id(1), &Usage::tokens(1_000, 250));
    org.counted(id(1), &Usage::tokens_est(40, 0));
    let out = fx.answer(&mut org, 1, plain("Milk"));
    let [commit] = commits(&out)[..] else {
        panic!("one commit");
    };
    let mut want = Usage::tokens(2_000, 250);
    want.add(&Usage::tokens_est(40, 0));
    assert_eq!(commit.usage, want);
}

#[test]
fn the_sum_of_one_memo_is_not_another_memos_and_is_handed_out_once() {
    let fx = Fx::new();
    let mut org = Organiser::new(2);
    fx.start(&mut org, 1);
    fx.start(&mut org, 2);
    org.counted(id(1), &Usage::tokens(10, 1));
    org.counted(id(2), &Usage::tokens(20, 2));
    org.counted(id(2), &Usage::ZERO);
    let out = fx.answer(&mut org, 2, plain("Two"));
    assert!(commits(&out).is_empty(), "the older memo goes first");
    let out = fx.answer(&mut org, 1, plain("One"));
    assert_eq!(commits(&out)[0].usage, Usage::tokens(10, 1));
    let out = org.committed(id(1));
    assert_eq!(commits(&out)[0].usage, Usage::tokens(20, 2));
    org.committed(id(2));
    // the same memo organised again later starts from zero
    fx.start(&mut org, 1);
    let out = fx.answer(&mut org, 1, plain("One again"));
    assert_eq!(commits(&out)[0].usage, Usage::ZERO);
}

#[test]
fn a_deleted_memo_and_the_end_of_the_session_forget_the_sum() {
    let fx = Fx::new();
    let mut org = Organiser::new(1);
    fx.start(&mut org, 1);
    org.counted(id(1), &Usage::tokens(10, 1));
    org.cancel(id(1));
    fx.start(&mut org, 1);
    let out = fx.answer(&mut org, 1, plain("A"));
    assert_eq!(commits(&out)[0].usage, Usage::ZERO);
    org.committed(id(1));

    fx.start(&mut org, 2);
    org.counted(id(2), &Usage::tokens(10, 1));
    org.abort();
    fx.start(&mut org, 2);
    let out = fx.answer(&mut org, 2, plain("B"));
    assert_eq!(commits(&out)[0].usage, Usage::ZERO);
}
