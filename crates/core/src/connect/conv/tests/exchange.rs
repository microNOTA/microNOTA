// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! One conversation driven over a scripted transport: the host rule, the classes and the bounds in place.

use std::collections::VecDeque;

use super::super::{
    exchange, Answer, Class, Conversation, Ctx, Failure, Flow, Head, Host, Hosts, NoHook, Op,
    Probe, Refusal, Request, Step, Transport, Verb,
};
use crate::connect::tests::caldav;
use crate::connect::{Kind, Reason};
use crate::params::{K_CONN_BODY_MAX, P_CONN_TRIES};
use crate::transcribe::answer::NetKind;

/// Sends its requests in order, classifies each answer and says what the phase would do about it.
struct Script {
    todo: VecDeque<(Request, Op)>,
    current: Option<(Request, Op)>,
    probe: Probe,
    result: Option<Class>,
    dead: bool,
}

impl Script {
    fn new(requests: Vec<(Request, Op)>) -> Script {
        Script {
            todo: requests.into(),
            current: None,
            probe: Probe::new(),
            result: None,
            dead: false,
        }
    }
}

impl Answer for Script {
    fn head(&mut self, head: &Head) -> Flow {
        self.probe.head(head)
    }

    fn piece(&mut self, bytes: &[u8]) -> Flow {
        self.probe.piece(bytes)
    }
}

impl Conversation for Script {
    fn step(&mut self) -> Step {
        if self.dead {
            return Step::Done;
        }
        match self.result.take() {
            Some(Class::TryAgain { retry_after }) => self
                .current
                .as_ref()
                .map(|c| c.0.clone())
                .map_or(Step::Done, |_| {
                    self.probe = Probe::new();
                    Step::Failed(Class::TryAgain { retry_after })
                }),
            Some(Class::Problem(p)) => {
                self.dead = true;
                Step::Failed(Class::Problem(p))
            }
            Some(Class::ItemRefused(reason)) => Step::Refused(Refusal {
                id: "x".to_owned(),
                reason,
            }),
            Some(Class::Ok) | None => self.next_request(),
        }
    }

    fn end(&mut self) {
        let op = self.current.as_ref().map_or(Op::Read, |c| c.1);
        self.result = Some(self.probe.class(
            Ctx {
                kind: Kind::CalDav,
                op,
            },
            &NoHook,
        ));
    }

    fn failed(&mut self, failure: Failure) {
        let op = self.current.as_ref().map_or(Op::Read, |c| c.1);
        self.result = Some(failure.class(op));
    }
}

impl Script {
    fn next_request(&mut self) -> Step {
        self.probe = Probe::new();
        match self.todo.pop_front() {
            Some(next) => {
                self.current = Some(next.clone());
                Step::Send(next.0)
            }
            None => Step::Done,
        }
    }

    /// Asked again after a `TryAgain`: the same request goes out once more.
    fn again(&mut self) -> Step {
        match &self.current {
            Some((request, _)) => Step::Send(request.clone()),
            None => Step::Done,
        }
    }
}

type Answered = Result<(Head, Vec<u8>), NetKind>;

/// Answers from a list, in pieces of `piece` bytes, and notes where each request went.
struct Canned {
    answers: VecDeque<Answered>,
    piece: usize,
    sent: Vec<String>,
    delivered: usize,
}

impl Canned {
    fn new(answers: Vec<Answered>) -> Canned {
        Canned {
            answers: answers.into(),
            piece: 3,
            sent: Vec::new(),
            delivered: 0,
        }
    }
}

impl Transport for Canned {
    fn send(&mut self, request: &Request, answer: &mut dyn Answer) -> Result<(), NetKind> {
        self.sent.push(format!(
            "{} {}{}",
            request.verb.name(),
            request.host.name(),
            request.path()
        ));
        let (head, body) = self.answers.pop_front().unwrap_or(Err(NetKind::Lost))?;
        if answer.head(&head) == Flow::Stop {
            return Ok(());
        }
        for piece in body.chunks(self.piece) {
            self.delivered += piece.len();
            if answer.piece(piece) == Flow::Stop {
                break;
            }
        }
        Ok(())
    }
}

fn request(verb: Verb, host: &str, path: &str) -> Request {
    Request::new(verb, Host::new(host, 443).unwrap(), path).unwrap()
}

fn hosts() -> Hosts {
    Hosts::of(&caldav(), None).unwrap()
}

fn listing() -> Request {
    request(Verb::Report, "dav.example.net", "/cal/")
}

fn answer(status: u16, body: &str) -> Answered {
    Ok((Head::status(status), body.as_bytes().to_vec()))
}

/// What the phase does: asks, exchanges a `Send`, repeats it after `TryAgain`.
fn run(script: &mut Script, net: &mut Canned) -> Vec<String> {
    let mut seen = Vec::new();
    let mut again = false;
    let mut tries = 0;
    for _ in 0..20 {
        let step = if again { script.again() } else { script.step() };
        again = false;
        match step {
            Step::Send(r) => {
                seen.push(format!("send {}", r.verb.name()));
                exchange(script, &hosts(), net, &r);
            }
            Step::Failed(Class::TryAgain { retry_after }) => {
                seen.push(format!("again {retry_after:?}"));
                tries += 1;
                if tries >= P_CONN_TRIES {
                    seen.push("gave up".to_owned());
                    return seen;
                }
                again = true;
            }
            Step::Failed(Class::Problem(p)) => seen.push(format!("problem {}", p.name())),
            Step::Refused(r) => seen.push(format!("refused {}", r.reason.name())),
            Step::Done => {
                seen.push("done".to_owned());
                return seen;
            }
            other => panic!("{other:?}"),
        }
    }
    seen
}

#[test]
fn a_good_answer_goes_on_to_the_end() {
    let mut script = Script::new(vec![
        (listing(), Op::Read),
        (
            request(Verb::Get, "dav.example.net", "/cal/a.ics"),
            Op::Read,
        ),
    ]);
    let mut net = Canned::new(vec![
        answer(207, "<multistatus/>"),
        answer(200, "BEGIN:VCALENDAR"),
    ]);
    assert_eq!(
        run(&mut script, &mut net),
        ["send REPORT", "send GET", "done"]
    );
    assert_eq!(
        net.sent,
        [
            "REPORT dav.example.net/cal/",
            "GET dav.example.net/cal/a.ics"
        ]
    );
}

#[test]
fn a_request_for_another_host_is_never_sent() {
    let evil = request(Verb::Get, "evil.example", "/steal");
    let mut script = Script::new(vec![(evil, Op::Read)]);
    let mut net = Canned::new(vec![]);
    assert_eq!(
        run(&mut script, &mut net),
        ["send GET", "problem server", "done"]
    );
    assert!(net.sent.is_empty());
}

#[test]
fn a_throttled_request_is_asked_again_and_the_second_try_counts() {
    let mut script = Script::new(vec![(listing(), Op::Read)]);
    let throttled = Head {
        status: 429,
        retry_after: Some(7),
        ..Head::default()
    };
    let mut net = Canned::new(vec![
        Ok((throttled, b"slow down".to_vec())),
        answer(207, "<multistatus/>"),
    ]);
    assert_eq!(
        run(&mut script, &mut net),
        ["send REPORT", "again Some(7)", "send REPORT", "done"]
    );
    assert_eq!(net.sent.len(), 2);
}

#[test]
fn a_refused_password_stops_the_conversation_and_sends_nothing_more() {
    let mut script = Script::new(vec![(listing(), Op::Read), (listing(), Op::Read)]);
    let mut net = Canned::new(vec![answer(401, "no")]);
    assert_eq!(
        run(&mut script, &mut net),
        ["send REPORT", "problem password", "done"]
    );
    assert_eq!(net.sent.len(), 1);
}

#[test]
fn a_certificate_that_does_not_verify_is_a_problem_and_a_timeout_is_not() {
    let mut script = Script::new(vec![(listing(), Op::Read)]);
    let mut net = Canned::new(vec![Err(NetKind::CertVerify)]);
    assert_eq!(
        run(&mut script, &mut net),
        ["send REPORT", "problem certificate", "done"]
    );

    let mut script = Script::new(vec![(listing(), Op::Read)]);
    let mut net = Canned::new(vec![Err(NetKind::Timeout)]);
    let seen = run(&mut script, &mut net);
    assert_eq!(
        seen,
        [
            "send REPORT",
            "again None",
            "send REPORT",
            "again None",
            "send REPORT",
            "again None",
            "gave up"
        ]
    );
}

#[test]
fn one_item_refused_is_marked_and_the_next_request_goes_out() {
    let put = request(Verb::Put, "dav.example.net", "/cal/a.ics");
    let mut script = Script::new(vec![(put, Op::Update), (listing(), Op::Read)]);
    let mut net = Canned::new(vec![answer(413, ""), answer(207, "")]);
    assert_eq!(
        run(&mut script, &mut net),
        ["send PUT", "refused too_long", "send REPORT", "done"]
    );
    assert_eq!(Reason::TooLong.name(), "too_long");
}

#[test]
fn an_answer_over_the_limit_is_cut_and_fails_the_request() {
    let mut script = Script::new(vec![(listing(), Op::Read)]);
    let mut net = Canned::new(vec![answer(207, &"x".repeat(K_CONN_BODY_MAX * 2))]);
    net.piece = 2_048;
    let seen = run(&mut script, &mut net);
    assert_eq!(&seen[..2], ["send REPORT", "again None"]);
    assert!(
        net.delivered <= P_CONN_TRIES as usize * (K_CONN_BODY_MAX + 2_048),
        "{}",
        net.delivered
    );
}

#[test]
fn a_hostile_answer_never_panics_the_conversation() {
    for status in [0u16, 99, 200, 207, 301, 404, 500, 999, u16::MAX] {
        for body in ["", "\u{0}\u{0}", "<<<<", &"é".repeat(5_000)] {
            let mut script = Script::new(vec![(listing(), Op::Read)]);
            let mut net = Canned::new(vec![answer(status, body); 1]);
            let seen = run(&mut script, &mut net);
            assert!(
                seen.len() <= 20 && seen[0] == "send REPORT",
                "{status} {seen:?}"
            );
        }
    }
}
