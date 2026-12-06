// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The language model of the simulation [`FakeModel`] answers the `org` thread's commands the way
//! [`crate::FakeService`] answers the `tx` thread's, from a script per memo and round.
//!
//! A script is a queue of [`Reply`] per `(job, round)` (the memo's recording number and the round of
//! the request; an answer recording is a job of round 1), one for every request made for it (a retry
//! is another request). The good answers are the model's own types; every failure goes through the
//! executor's real `organise::answer::classify` as the HTTP answer it would be (status and a body
//! written by hand), so the classes the `App` sees are the ones the firmware's would be. Once a
//! script is used up, round 1 gets [`default_round1`] and the other rounds a broken answer, so a
//! test that forgot to script a follow-up fails visibly. A [`Said::Hang`] never answers: the
//! thread's timeout (`P_ORG_TIMEOUT`) ends the request as a transient failure.
//!
//! Every request is kept in [`FakeModel::requests`] with its body, so a scenario can check what the
//! device sent (the transcript, the hints, the numbered candidates) and what it did not send.
//!
//! `FakeModel` also has `model/draft.rs`; it is the language model of the `World`, scripted per memo and
//! round.

pub mod draft;

use std::collections::{BTreeMap, VecDeque};

use nota_core::app::{OrgEvent, OrgReply};
use nota_core::organise::answer::{classify, unanswered_usage, OrgOutcome};
use nota_core::organise::rounds::{OrgCmd, Wire};
use nota_core::organise::schema::{AnswerRound, FollowUp, Round1};
use nota_core::params::P_ORG_TIMEOUT;
use nota_core::transcribe::answer::{Headers, NetKind, Transient};
use nota_core::usage::{body_chars, estimate_tokens, Usage};
use nota_core::{Millis, RecordingId};

/// What the model says to one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// A whole answer of round 1.
    Round1(Round1),
    /// A whole answer of the follow-up round.
    FollowUp(FollowUp),
    /// A whole answer to a question.
    Answer(AnswerRound),
    /// An error status with an empty body (401, 413, 500, 503, ...).
    Status(u16),
    /// 429 `rate_limit_exceeded`, with the wait the service asked for in seconds.
    RateLimited { retry_after: Option<u32> },
    /// 429 `insufficient_quota`.
    NoCredit,
    /// A 400 that says the schema was rejected.
    SchemaRejected,
    /// A 200 whose response is `incomplete` with the reason `max_output_tokens` (the output budget
    /// ran out), cut in the middle: `OrgOutcome::Incomplete`.
    Incomplete,
    /// A 200 that is complete and whose text is not an answer of the round's shape.
    Broken,
    /// A 200 in which the model declined.
    Refusal,
    /// No answer: the request times out after `P_ORG_TIMEOUT`.
    Hang,
}

impl Said {
    /// This answer after `delay` instead of the model's `think_time`.
    pub fn after(self, delay: Millis) -> Reply {
        Reply {
            said: self,
            after: Some(delay),
        }
    }
}

/// One scripted answer and, where it differs from the model's `think_time`, its delay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub said: Said,
    pub after: Option<Millis>,
}

impl From<Said> for Reply {
    fn from(said: Said) -> Reply {
        Reply { said, after: None }
    }
}

impl From<Round1> for Reply {
    fn from(answer: Round1) -> Reply {
        Said::Round1(answer).into()
    }
}

impl From<FollowUp> for Reply {
    fn from(answer: FollowUp) -> Reply {
        Said::FollowUp(answer).into()
    }
}

impl From<AnswerRound> for Reply {
    fn from(answer: AnswerRound) -> Reply {
        Said::Answer(answer).into()
    }
}

/// One request the model saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub at: Millis,
    pub job: RecordingId,
    pub round: u8,
    pub wire: Wire,
    /// The JSON body as the device built it (`\n` is the two characters backslash and `n` here).
    pub body: String,
}

impl Request {
    /// Whether `text` appears in the body as the device wrote it.
    pub fn contains(&self, text: &str) -> bool {
        self.body.contains(text)
    }

    /// The number a candidate list shows next to `title` (`"3. Call the dentist · ..."`), the
    /// number a scripted `match` must name; the first list that shows it.
    pub fn number_of(&self, title: &str) -> Option<i64> {
        let needle = format!(". {title} ·");
        let before = &self.body[..self.body.find(&needle)?];
        let digits = before
            .chars()
            .rev()
            .take_while(char::is_ascii_digit)
            .count();
        let (head, number) = before.split_at(before.len() - digits);
        head.ends_with("\\n").then(|| number.parse().ok())?
    }
}

/// The fake model.
#[derive(Debug, Clone)]
pub struct FakeModel {
    scripts: BTreeMap<(RecordingId, u8), VecDeque<Reply>>,
    seen: Vec<Request>,
    /// Requests whose answer is on its way: the job and when the answer is due.
    in_flight: BTreeMap<RecordingId, Millis>,
    ended: usize,
    /// From the request to the answer (the model thinks; the upload and the TLS are not told).
    pub think_time: Millis,
    /// How long the thread takes to stop (`Ended`, `Cancelled`).
    pub stop_latency: Millis,
    /// Whether a served answer carries the `usage` block (its tokens are then reported, the
    /// estimate of the sent and received text standing in for the model's count); without it the
    /// device estimates them.
    pub reports_usage: bool,
}

impl Default for FakeModel {
    fn default() -> FakeModel {
        FakeModel {
            scripts: BTreeMap::new(),
            seen: Vec::new(),
            in_flight: BTreeMap::new(),
            ended: 0,
            think_time: Millis::new(2_500),
            stop_latency: Millis::new(20),
            reports_usage: true,
        }
    }
}

impl FakeModel {
    pub fn new() -> FakeModel {
        FakeModel::default()
    }

    /// The next requests of `job` in `round` are answered with these, in order.
    pub fn script<R: Into<Reply>>(
        &mut self,
        job: RecordingId,
        round: u8,
        replies: impl IntoIterator<Item = R>,
    ) {
        self.scripts
            .entry((job, round))
            .or_default()
            .extend(replies.into_iter().map(Into::into));
    }

    /// Every request so far, in order.
    pub fn requests(&self) -> &[Request] {
        &self.seen
    }

    /// The requests of one job, in order.
    pub fn requests_of(&self, job: RecordingId) -> Vec<&Request> {
        self.seen.iter().filter(|r| r.job == job).collect()
    }

    /// The jobs whose answer is still on its way at `now`.
    pub fn in_flight(&self, now: Millis) -> Vec<RecordingId> {
        self.in_flight
            .iter()
            .filter(|(_, due)| **due > now)
            .map(|(job, _)| *job)
            .collect()
    }

    /// How many times the thread was told to end (a session that ended without a request ends no
    /// thread: the `App` sends `End` only after a `Send`).
    pub fn ended(&self) -> usize {
        self.ended
    }

    /// Scripted answers nobody asked for (a scenario that expects every one to be used).
    pub fn unused(&self) -> usize {
        self.scripts.values().map(VecDeque::len).sum()
    }

    /// The events a command causes, each with its delay from now.
    pub fn command(&mut self, cmd: &OrgCmd, now: Millis) -> Vec<(Millis, OrgEvent)> {
        match cmd {
            OrgCmd::Send {
                job,
                round,
                wire,
                body,
            } => self.send(*job, *round, *wire, body, now),
            OrgCmd::Cancel(job) => {
                let pending = self.in_flight.remove(job).is_some_and(|due| due > now);
                if pending {
                    vec![(self.stop_latency, OrgEvent::Cancelled(*job))]
                } else {
                    Vec::new()
                }
            }
            OrgCmd::End => {
                self.in_flight.clear();
                self.ended += 1;
                vec![(self.stop_latency, OrgEvent::Ended)]
            }
        }
    }

    fn send(
        &mut self,
        job: RecordingId,
        round: u8,
        wire: Wire,
        body: &[u8],
        now: Millis,
    ) -> Vec<(Millis, OrgEvent)> {
        self.seen.push(Request {
            at: now,
            job,
            round,
            wire,
            body: String::from_utf8_lossy(body).into_owned(),
        });
        let reply = self
            .scripts
            .get_mut(&(job, round))
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| FakeModel::unscripted(job, wire));
        let delay = match reply.said {
            Said::Hang => P_ORG_TIMEOUT,
            _ => reply.after.unwrap_or(self.think_time),
        };
        self.in_flight.insert(job, now.saturating_add(delay));
        let event = OrgEvent::Answer {
            job,
            round,
            reply: Box::new(reply_to(wire, &reply.said)),
            usage: self.usage_of(&reply.said, body),
        };
        vec![(delay, event)]
    }

    /// What the thread would count for this reply: a served request (a 2xx) the tokens of the sent
    /// and the received text, reported or estimated; a request that never answered the estimate of
    /// the sent text; any other status nothing.
    fn usage_of(&self, said: &Said, sent: &[u8]) -> Usage {
        let received = match said {
            Said::Hang => return unanswered_usage(sent, true),
            Said::Round1(answer) => serde_json::to_string(answer).unwrap_or_default(),
            Said::FollowUp(answer) => serde_json::to_string(answer).unwrap_or_default(),
            Said::Answer(answer) => serde_json::to_string(answer).unwrap_or_default(),
            other => {
                let (status, _, body) = http_of(other);
                if !(200..300).contains(&status) {
                    return Usage::ZERO;
                }
                body
            }
        };
        let input = estimate_tokens(body_chars(sent));
        let output = estimate_tokens(body_chars(received.as_bytes()));
        if self.reports_usage {
            Usage::tokens(input, output)
        } else {
            Usage::tokens_est(input, output)
        }
    }

    /// What a request nobody scripted gets: a plain memo for round 1, a broken answer otherwise.
    fn unscripted(job: RecordingId, wire: Wire) -> Reply {
        match wire {
            Wire::Round1 => Said::Round1(default_round1(job)).into(),
            Wire::FollowUp | Wire::Answer => Said::Broken.into(),
        }
    }
}

/// The answer of a memo nobody scripted: a title, one summary line, nothing else.
pub fn default_round1(job: RecordingId) -> Round1 {
    let number = job.number();
    Round1 {
        summary: vec![format!("Summary of memo {number}")],
        ..draft::round1(&format!("Memo {number} organised"))
    }
}

/// The answer in the type of the round it was asked in; a good answer of another round's type is a
/// broken one.
fn reply_to(wire: Wire, said: &Said) -> OrgReply {
    match wire {
        Wire::Round1 => OrgReply::Round1(match said {
            Said::Round1(answer) => OrgOutcome::Answer(answer.clone()),
            other => classified::<Round1>(other),
        }),
        Wire::FollowUp => OrgReply::FollowUp(match said {
            Said::FollowUp(answer) => OrgOutcome::Answer(answer.clone()),
            other => classified::<FollowUp>(other),
        }),
        Wire::Answer => OrgReply::Answer(match said {
            Said::Answer(answer) => OrgOutcome::Answer(answer.clone()),
            other => classified::<AnswerRound>(other),
        }),
    }
}

macro_rules! classify_as {
    ($t:ty, $said:expr) => {{
        match $said {
            Said::Hang => OrgOutcome::<$t>::Transient(Transient::net(NetKind::Timeout)),
            other => {
                let (status, headers, body) = http_of(other);
                classify::<$t>(status, &headers, body.as_bytes())
            }
        }
    }};
}

/// The executor's reading of the HTTP answer this reply stands for.
fn classified<T: Classify>(said: &Said) -> OrgOutcome<T> {
    T::classify(said)
}

/// The three round types, so [`classified`] can name the real `classify::<T>` without the sim
/// depending on serde.
trait Classify: Sized {
    fn classify(said: &Said) -> OrgOutcome<Self>;
}

impl Classify for Round1 {
    fn classify(said: &Said) -> OrgOutcome<Round1> {
        classify_as!(Round1, said)
    }
}

impl Classify for FollowUp {
    fn classify(said: &Said) -> OrgOutcome<FollowUp> {
        classify_as!(FollowUp, said)
    }
}

impl Classify for AnswerRound {
    fn classify(said: &Said) -> OrgOutcome<AnswerRound> {
        classify_as!(AnswerRound, said)
    }
}

const ENVELOPE_OPEN: &str = r#"{"id":"resp_0","object":"response","#;

fn http_of(said: &Said) -> (u16, Headers, String) {
    let headers = |retry_after| Headers {
        retry_after,
        truncated: false,
    };
    let error = |status, retry_after, kind: &str, code: &str| {
        let body = format!(
            r#"{{"error":{{"message":"x","type":"{kind}","param":null,"code":"{code}"}}}}"#
        );
        (status, headers(retry_after), body)
    };
    let message = |status: &str, part: &str| {
        let details = if status == "incomplete" {
            r#""incomplete_details":{"reason":"max_output_tokens"},"#
        } else {
            ""
        };
        let body = format!(
            r#"{ENVELOPE_OPEN}"status":"{status}",{details}"output":[{{"type":"message","role":"assistant","content":[{part}]}}]}}"#
        );
        (200, headers(None), body)
    };
    match said {
        Said::Status(status) => (*status, headers(None), String::new()),
        Said::RateLimited { retry_after } => {
            error(429, *retry_after, "rate_limit_error", "rate_limit_exceeded")
        }
        Said::NoCredit => error(429, None, "insufficient_quota", "insufficient_quota"),
        Said::SchemaRejected => error(400, None, "invalid_request_error", "invalid_json_schema"),
        Said::Incomplete => message(
            "incomplete",
            r#"{"type":"output_text","text":"{\"language\": \"de\", \"title\": \"Zahn"}"#,
        ),
        Said::Refusal => message(
            "completed",
            r#"{"type":"refusal","refusal":"I can't help with that."}"#,
        ),
        Said::Round1(_) | Said::FollowUp(_) | Said::Answer(_) | Said::Broken | Said::Hang => {
            message(
                "completed",
                r#"{"type":"output_text","text":"{\"unexpected\": true}"}"#,
            )
        }
    }
}

/// Whether `event` is an answer of the `org` thread (of `job`, or of any).
pub(crate) fn is_answer_of(event: &OrgEvent, job: Option<RecordingId>) -> bool {
    match event {
        OrgEvent::Answer { job: of, .. } => job.is_none_or(|wanted| wanted == *of),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nota_core::organise::answer::OrgReason;
    use nota_core::organise::schema::Resolution;
    use nota_core::transcribe::answer::Problem;

    fn job(n: u32) -> RecordingId {
        RecordingId::new(n).unwrap()
    }

    fn send(model: &mut FakeModel, n: u32, round: u8, wire: Wire, now: u64) -> OrgReply {
        let cmd = OrgCmd::Send {
            job: job(n),
            round,
            wire,
            body: b"{}".to_vec(),
        };
        let mut events = model.command(&cmd, Millis::new(now));
        assert_eq!(events.len(), 1);
        match events.remove(0).1 {
            OrgEvent::Answer { reply, .. } => *reply,
            other => panic!("not an answer: {other:?}"),
        }
    }

    fn round1_of(reply: OrgReply) -> OrgOutcome<Round1> {
        match reply {
            OrgReply::Round1(outcome) => outcome,
            other => panic!("not round 1: {other:?}"),
        }
    }

    #[test]
    fn a_script_is_used_in_order_per_job_and_round_and_then_the_default_answers() {
        let mut model = FakeModel::new();
        model.script(
            job(2),
            1,
            [Said::Status(500), Said::Round1(draft::round1("Scripted"))],
        );
        let first = round1_of(send(&mut model, 2, 1, Wire::Round1, 0));
        assert!(matches!(first, OrgOutcome::Transient(t) if t.status == 500));
        let second = round1_of(send(&mut model, 2, 1, Wire::Round1, 10));
        assert!(matches!(second, OrgOutcome::Answer(a) if a.title == "Scripted"));
        let third = round1_of(send(&mut model, 2, 1, Wire::Round1, 20));
        assert!(matches!(third, OrgOutcome::Answer(a) if a.title == "Memo 2 organised"));
        let other = round1_of(send(&mut model, 3, 1, Wire::Round1, 30));
        assert!(matches!(other, OrgOutcome::Answer(a) if a.title == "Memo 3 organised"));
        assert_eq!(model.requests().len(), 4);
        assert_eq!(model.unused(), 0);
    }

    #[test]
    fn every_failure_is_read_by_the_executors_classifier() {
        let cases: [(Said, &str); 9] = [
            (Said::Status(503), "transient"),
            (
                Said::RateLimited {
                    retry_after: Some(5),
                },
                "transient",
            ),
            (Said::Incomplete, "incomplete"),
            (Said::Broken, "transient"),
            (Said::Hang, "transient"),
            (Said::Refusal, "memo"),
            (Said::Status(413), "memo"),
            (Said::SchemaRejected, "schema"),
            (Said::NoCredit, "service"),
        ];
        for (said, class) in cases {
            let outcome = classified::<Round1>(&said);
            assert_eq!(outcome.class(), class, "{said:?}");
        }
        assert!(matches!(
            classified::<Round1>(&Said::Refusal),
            OrgOutcome::MemoPermanent(OrgReason::Refused)
        ));
        assert!(matches!(
            classified::<FollowUp>(&Said::Status(401)),
            OrgOutcome::ServiceProblem(Problem::KeyRejected)
        ));
        assert!(matches!(
            classified::<AnswerRound>(&Said::NoCredit),
            OrgOutcome::ServiceProblem(Problem::NoCredit)
        ));
        let waits = classified::<Round1>(&Said::RateLimited {
            retry_after: Some(5),
        });
        assert!(matches!(
            waits,
            OrgOutcome::Transient(t) if t.retry_after == Some(Millis::from_secs(5))
        ));
    }

    #[test]
    fn an_answer_of_the_wrong_round_is_a_broken_one_and_an_unscripted_follow_up_too() {
        let mut model = FakeModel::new();
        model.script(job(2), 2, [Said::Round1(draft::round1("x"))]);
        match send(&mut model, 2, 2, Wire::FollowUp, 0) {
            OrgReply::FollowUp(OrgOutcome::Transient(t)) => assert_eq!(t.status, 200),
            other => panic!("{other:?}"),
        }
        match send(&mut model, 4, 2, Wire::FollowUp, 5) {
            OrgReply::FollowUp(OrgOutcome::Transient(t)) => assert_eq!(t.status, 200),
            other => panic!("{other:?}"),
        }
        let said = Said::Answer(draft::resolve(1));
        model.script(job(5), 1, [said]);
        match send(&mut model, 5, 1, Wire::Answer, 10) {
            OrgReply::Answer(OrgOutcome::Answer(a)) => {
                assert_eq!(a.resolution, Resolution::Resolve)
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn schema_3_answers_pass_through_as_scripted() {
        use nota_core::organise::schema::{ChangeKind, DayPartName};
        let mut model = FakeModel::new();
        let memo = Round1 {
            changes: vec![
                draft::delete("the climbing"),
                draft::all_of(ChangeKind::Done, "both"),
            ],
            tasks: vec![draft::task_in("Call", DayPartName::Evening)],
            events: vec![draft::event_on_weekend("Hike")],
            ..draft::round1("Schema 3")
        };
        model.script(job(2), 1, [Said::Round1(memo)]);
        let OrgOutcome::Answer(answer) = round1_of(send(&mut model, 2, 1, Wire::Round1, 0)) else {
            panic!("not an answer");
        };
        assert_eq!(answer.changes[0].kind, ChangeKind::Delete);
        assert!(answer.changes[1].all);
        assert_eq!(answer.tasks[0].day_part, Some(DayPartName::Evening));
        assert!(answer.events[0].weekend);
        let both = draft::follow_up([draft::clear_all(0, &[1, 2])]);
        model.script(job(3), 2, [Said::FollowUp(both)]);
        match send(&mut model, 3, 2, Wire::FollowUp, 0) {
            OrgReply::FollowUp(OrgOutcome::Answer(a)) => assert_eq!(a.changes[0].matches, [1, 2]),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_delay_is_the_thinking_time_a_scripted_one_or_the_timeout_of_a_hang() {
        let mut model = FakeModel::new();
        model.script(job(2), 1, [Reply::from(Said::Hang)]);
        model.script(job(3), 1, [Said::Broken.after(Millis::new(7))]);
        let delay = |model: &mut FakeModel, n| {
            let cmd = OrgCmd::Send {
                job: job(n),
                round: 1,
                wire: Wire::Round1,
                body: Vec::new(),
            };
            model.command(&cmd, Millis::new(100))[0].0
        };
        assert_eq!(delay(&mut model, 2), P_ORG_TIMEOUT);
        assert_eq!(delay(&mut model, 3), Millis::new(7));
        assert_eq!(delay(&mut model, 4), model.think_time);
        assert_eq!(model.in_flight(Millis::new(100)).len(), 3);
        assert!(model.in_flight(Millis::new(200)).len() == 2);
    }

    #[test]
    fn cancel_answers_only_a_request_still_out_and_end_stops_the_thread() {
        let mut model = FakeModel::new();
        send(&mut model, 2, 1, Wire::Round1, 0);
        let gone = model.command(&OrgCmd::Cancel(job(2)), Millis::new(100));
        assert_eq!(gone.len(), 1);
        assert!(matches!(gone[0].1, OrgEvent::Cancelled(j) if j == job(2)));
        assert!(model
            .command(&OrgCmd::Cancel(job(2)), Millis::new(100))
            .is_empty());
        send(&mut model, 3, 1, Wire::Round1, 200);
        let late = model.command(&OrgCmd::Cancel(job(3)), Millis::new(60_000));
        assert!(late.is_empty(), "it was answered long ago");
        let ended = model.command(&OrgCmd::End, Millis::new(60_000));
        assert!(matches!(ended[0].1, OrgEvent::Ended));
        assert_eq!(model.ended(), 1);
    }

    #[test]
    fn the_number_of_a_candidate_is_read_from_the_body() {
        let body = r#"{"input":[{"content":"Open tasks:\n1. Pay the dentist · Inbox · due 2026-10-23\n12. Call the dentist · Haus · no date\n\nEvents:\n1. Lunch · 2026-10-29 12:00"}]}"#;
        let request = Request {
            at: Millis::new(0),
            job: job(2),
            round: 2,
            wire: Wire::FollowUp,
            body: body.to_owned(),
        };
        assert_eq!(request.number_of("Pay the dentist"), Some(1));
        assert_eq!(request.number_of("Call the dentist"), Some(12));
        assert_eq!(request.number_of("Lunch"), Some(1));
        assert_eq!(request.number_of("Nothing"), None);
        assert!(request.contains("Open tasks:"));
    }
}
