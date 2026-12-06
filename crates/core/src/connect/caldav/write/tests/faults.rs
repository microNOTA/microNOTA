// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What goes wrong on the way: refusals by status, retries, another host, an answer cut short.

use super::*;
use crate::connect::{Problem, Reason};

const KEY: &str = "n3f9a1c22t12";
const PUT: &str = "/user/tasks/n3f9a1c22t12.ics";

fn script(steps: Vec<(Verb, &str, Reply)>) -> Script {
    Script::new(steps)
}

fn only(out: &[Out]) -> &Out {
    assert_eq!(out.len(), 1, "{out:?}");
    &out[0]
}

#[test]
fn a_login_or_a_permission_refused_stops_the_push() {
    for (status, problem) in [(401, Problem::Password), (403, Problem::Permission)] {
        let (out, seen) = run(
            vec![
                create(KEY, task("Milk")),
                create("n3f9a1c22t13", task("Eggs")),
            ],
            script(vec![(Verb::Put, PUT, Reply::Status(status))]),
        );
        assert_eq!(seen.len(), 1, "the second item is not tried");
        assert!(
            matches!(only(&out), Out::Failed(Class::Problem(p)) if *p == problem),
            "{status}: {out:?}"
        );
    }
}

#[test]
fn a_server_that_is_busy_is_tried_again_with_the_same_request() {
    let (out, seen) = run(
        vec![create(KEY, task("Milk"))],
        script(vec![
            (Verb::Put, PUT, Reply::Status(503)),
            (Verb::Put, PUT, Reply::Net(NetKind::Lost)),
            (Verb::Put, PUT, Reply::Tag(201, "\"e1\"")),
        ]),
    );
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0].body, seen[2].body);
    assert!(matches!(out[0], Out::Failed(Class::TryAgain { .. })));
    assert!(matches!(out[1], Out::Failed(Class::TryAgain { .. })));
    assert_eq!(pushed(&out, 2).key, KEY);
}

#[test]
fn a_lost_answer_to_a_create_is_found_there_and_linked_by_the_retry() {
    let stored = crlf(
        "BEGIN:VCALENDAR
VERSION:2.0
BEGIN:VTODO
UID:n3f9a1c22t12
DTSTAMP:20260101T000000Z
SUMMARY:Milk
END:VTODO
END:VCALENDAR
",
    );
    let (out, _) = run(
        vec![create(KEY, task("Milk"))],
        script(vec![
            (Verb::Put, PUT, Reply::Net(NetKind::Lost)),
            (Verb::Put, PUT, Reply::Status(412)),
            (Verb::Get, PUT, Reply::Object("\"e1\"", stored)),
        ]),
    );
    assert_eq!(pushed(&out, 1).remote.as_ref().unwrap().version, "\"e1\"");
}

#[test]
fn a_busy_server_gives_up_after_the_tries() {
    let replies = (0..P_CONN_TRIES)
        .map(|_| (Verb::Put, PUT, Reply::Status(503)))
        .collect();
    let (out, seen) = run(vec![create(KEY, task("Milk"))], script(replies));
    assert_eq!(seen.len(), P_CONN_TRIES as usize);
    assert!(out
        .iter()
        .all(|o| matches!(o, Out::Failed(Class::TryAgain { .. }))));
}

#[test]
fn a_status_that_refuses_the_item_does_not_stop_the_others() {
    let cases = [
        (400, Reason::Rejected),
        (409, Reason::Conflict),
        (413, Reason::TooLong),
        (415, Reason::Rejected),
        (507, Reason::Rejected),
    ];
    for (status, reason) in cases {
        let (out, _) = run(
            vec![
                create(KEY, task("Milk")),
                create("n3f9a1c22t13", task("Eggs")),
            ],
            script(vec![
                (Verb::Put, PUT, Reply::Status(status)),
                (
                    Verb::Put,
                    "/user/tasks/n3f9a1c22t13.ics",
                    Reply::Tag(201, "\"e\""),
                ),
            ]),
        );
        assert_eq!(refused(&out, 0).reason, reason, "{status}");
        assert_eq!(pushed(&out, 1).key, "n3f9a1c22t13");
    }
}

#[test]
fn a_collection_that_is_gone_is_a_problem_of_the_connection() {
    let (out, _) = run(
        vec![create(KEY, task("Milk"))],
        script(vec![(Verb::Put, PUT, Reply::Status(404))]),
    );
    assert!(matches!(
        only(&out),
        Out::Failed(Class::Problem(Problem::Gone))
    ));
}

#[test]
fn a_certificate_that_does_not_verify_is_a_problem() {
    let (out, _) = run(
        vec![create(KEY, task("Milk"))],
        script(vec![(Verb::Put, PUT, Reply::Net(NetKind::CertVerify))]),
    );
    assert!(matches!(
        only(&out),
        Out::Failed(Class::Problem(Problem::Certificate))
    ));
}

#[test]
fn a_request_for_another_host_is_never_sent() {
    let mut other = Write::new(
        Host::new("evil.example.test", 443).unwrap(),
        layout(),
        Puts::from_slice(&[create(KEY, task("Milk"))]).unwrap(),
        "UTC",
        UnixSecs::new(NOW),
    );
    let mut script = Script::new(vec![]);
    let hosts = hosts();
    let Step::Send(request) = other.step() else {
        panic!("a request");
    };
    exchange(&mut other, &hosts, &mut script, &request);
    assert!(script.seen.is_empty());
    assert!(matches!(
        other.step(),
        Step::Failed(Class::Problem(Problem::Server))
    ));
    assert!(matches!(other.step(), Step::Done));
}

#[test]
fn a_get_with_no_tag_is_a_server_that_cannot_be_written_to() {
    let (out, _) = run(
        vec![update(KEY, PUT, None, task("Milk"))],
        script(vec![(
            Verb::Get,
            PUT,
            Reply::Multi(200, "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"),
        )]),
    );
    assert!(matches!(
        only(&out),
        Out::Failed(Class::Problem(Problem::Server))
    ));
}

#[test]
fn an_object_that_does_not_read_is_refused_as_malformed() {
    let (out, seen) = run(
        vec![update(KEY, PUT, None, task("Milk"))],
        script(vec![(
            Verb::Get,
            PUT,
            Reply::Object("\"e1\"", "<html>no</html>".to_owned()),
        )]),
    );
    assert_eq!(seen.len(), 1);
    assert_eq!(refused(&out, 0).reason, Reason::Malformed);
}

#[test]
fn every_request_is_authenticated_and_an_empty_push_sends_nothing() {
    let (out, seen) = run(vec![], Script::new(vec![]));
    assert!(out.is_empty() && seen.is_empty());
    let (_, seen) = run(
        vec![
            create(KEY, task("Milk")),
            delete("x", "/user/tasks/x.ics", None, None),
        ],
        script(vec![
            (Verb::Put, PUT, Reply::Tag(201, "\"e\"")),
            (Verb::Delete, "/user/tasks/x.ics", Reply::Status(204)),
        ]),
    );
    assert!(seen.iter().all(|s| s.auth == Auth::Basic));
}
