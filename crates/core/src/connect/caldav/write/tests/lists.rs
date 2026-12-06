// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A task moved to another list, and the lists themselves.

use super::*;
use crate::connect::Reason;

const KEY: &str = "n3f9a1c22t12";
const OLD: &str = "/user/tasks/milk.ics";
const WORK: &str = "/user/work/";

fn stored() -> String {
    crlf(
        "BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Other//EN
BEGIN:VTODO
UID:n3f9a1c22t12
DTSTAMP:20260101T000000Z
SUMMARY:Milk
X-KEEP:1
END:VTODO
END:VCALENDAR
",
    )
}

fn to_work() -> RemoteFields {
    RemoteFields {
        list: Some(WORK.to_owned()),
        ..task("Milk")
    }
}

fn script(steps: Vec<(Verb, &str, Reply)>) -> Script {
    Script::new(steps)
}

#[test]
fn a_moved_task_is_written_new_and_then_deleted_from_the_old_list() {
    let (out, seen) = run(
        vec![update(KEY, OLD, None, to_work())],
        script(vec![
            (Verb::Get, OLD, Reply::Object("\"o1\"", stored())),
            (Verb::Put, "/user/work/milk.ics", Reply::Tag(201, "\"n1\"")),
            (Verb::Delete, OLD, Reply::Status(204)),
        ]),
    );
    assert_eq!(seen[1].if_none_match.as_deref(), Some("*"));
    assert!(
        seen[1].body.contains("UID:n3f9a1c22t12\r\n"),
        "the same UID"
    );
    assert!(
        seen[1].body.contains("X-KEEP:1"),
        "what they added moves too"
    );
    assert_eq!(seen[2].if_match.as_deref(), Some("\"o1\""));
    let remote = pushed(&out, 0).remote.as_ref().unwrap();
    assert_eq!(
        (
            remote.href.as_deref(),
            remote.version.as_str(),
            remote.id.as_str()
        ),
        (Some("/user/work/milk.ics"), "\"n1\"", KEY)
    );
}

#[test]
fn a_task_that_stays_in_its_list_is_not_moved() {
    let (_, seen) = run(
        vec![update(KEY, OLD, None, task("Milk milk"))],
        script(vec![
            (Verb::Get, OLD, Reply::Object("\"o1\"", stored())),
            (Verb::Put, OLD, Reply::Tag(204, "\"o2\"")),
        ]),
    );
    assert_eq!(seen[1].if_match.as_deref(), Some("\"o1\""));
}

#[test]
fn a_move_cut_after_the_new_copy_is_finished_by_the_next_try() {
    let (out, seen) = run(
        vec![update(KEY, OLD, None, to_work())],
        script(vec![
            (Verb::Get, OLD, Reply::Object("\"o1\"", stored())),
            (Verb::Put, "/user/work/milk.ics", Reply::Status(412)),
            (
                Verb::Get,
                "/user/work/milk.ics",
                Reply::Object("\"n1\"", stored()),
            ),
            (Verb::Delete, OLD, Reply::Status(404)),
        ]),
    );
    assert_eq!(seen.len(), 4, "the copy that is there is not written again");
    let remote = pushed(&out, 0).remote.as_ref().unwrap();
    assert_eq!(remote.href.as_deref(), Some("/user/work/milk.ics"));
    assert_eq!(remote.version, "\"n1\"");
}

#[test]
fn an_old_copy_that_changed_keeps_the_move_waiting() {
    let (out, _) = run(
        vec![update(KEY, OLD, None, to_work())],
        script(vec![
            (Verb::Get, OLD, Reply::Object("\"o1\"", stored())),
            (Verb::Put, "/user/work/milk.ics", Reply::Tag(201, "\"n1\"")),
            (Verb::Delete, OLD, Reply::Status(412)),
        ]),
    );
    assert_eq!(refused(&out, 0).reason, Reason::Conflict);
}

const MULTI_OK: &str = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/user/work/</d:href><d:propstat><d:prop><d:displayname/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;
const MULTI_NO: &str = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/user/work/</d:href><d:propstat><d:prop><d:displayname/></d:prop><d:status>HTTP/1.1 403 Forbidden</d:status></d:propstat></d:response></d:multistatus>"#;

fn make(key: &str, name: &str) -> Put {
    Put::MakeList {
        key: key.to_owned(),
        name: name.to_owned(),
    }
}

fn rename(id: &str, name: &str) -> Put {
    Put::RenameList {
        id: id.to_owned(),
        name: name.to_owned(),
    }
}

#[test]
fn a_list_is_an_extended_mkcol_with_its_name_and_a_task_collection() {
    let (out, seen) = run(
        vec![make("n3f9a1c22p3", "Fish & <chips>")],
        script(vec![(
            Verb::Mkcol,
            "/user/n3f9a1c22p3/",
            Reply::Status(201),
        )]),
    );
    let body = &seen[0].body;
    assert!(body.contains("<c:comp name=\"VTODO\"/>"), "{body}");
    assert!(body.contains("<d:displayname>Fish &amp; &lt;chips&gt;</d:displayname>"));
    assert!(body.contains("<c:calendar/>") && body.contains("<d:collection/>"));
    let remote = pushed(&out, 0).remote.as_ref().unwrap();
    assert_eq!(remote.id, "/user/n3f9a1c22p3/");
    assert_eq!(pushed(&out, 0).key, "n3f9a1c22p3");
}

#[test]
fn a_list_that_exists_already_is_only_named() {
    let (out, seen) = run(
        vec![make("n3f9a1c22p3", "Work")],
        script(vec![
            (Verb::Mkcol, "/user/n3f9a1c22p3/", Reply::Status(405)),
            (
                Verb::Proppatch,
                "/user/n3f9a1c22p3/",
                Reply::Multi(207, MULTI_OK),
            ),
        ]),
    );
    assert!(seen[1].body.contains("<d:displayname>Work</d:displayname>"));
    assert_eq!(
        pushed(&out, 0).remote.as_ref().unwrap().id,
        "/user/n3f9a1c22p3/"
    );
}

#[test]
fn a_server_that_cannot_make_the_list_refuses_that_list_only() {
    for status in [403, 409, 415, 501] {
        let (out, _) = run(
            vec![make("n3f9a1c22p3", "Work"), make("n3f9a1c22p4", "Home")],
            script(vec![
                (Verb::Mkcol, "/user/n3f9a1c22p3/", Reply::Status(status)),
                (Verb::Mkcol, "/user/n3f9a1c22p4/", Reply::Status(201)),
            ]),
        );
        assert_eq!(refused(&out, 0).reason, Reason::Rejected, "{status}");
        assert_eq!(pushed(&out, 1).key, "n3f9a1c22p4");
    }
}

#[test]
fn a_rename_is_a_proppatch_of_the_name_and_a_refused_property_is_refused() {
    let (out, seen) = run(
        vec![rename(WORK, "Work 2")],
        script(vec![(Verb::Proppatch, WORK, Reply::Multi(207, MULTI_OK))]),
    );
    assert!(seen[0]
        .body
        .contains("<d:displayname>Work 2</d:displayname>"));
    assert_eq!(pushed(&out, 0).remote.as_ref().unwrap().id, WORK);
    let (out, _) = run(
        vec![rename(WORK, "Work 2")],
        script(vec![(Verb::Proppatch, WORK, Reply::Multi(207, MULTI_NO))]),
    );
    assert_eq!(refused(&out, 0).reason, Reason::Rejected);
    let (out, _) = run(
        vec![rename(WORK, "Work 2")],
        script(vec![(Verb::Proppatch, WORK, Reply::Status(404))]),
    );
    assert_eq!(refused(&out, 0).reason, Reason::Conflict, "gone meanwhile");
}

#[test]
fn a_list_with_no_home_is_refused_and_nothing_is_sent() {
    let mut write = Write::new(
        host(),
        Layout::default(),
        Puts::from_slice(&[make("n3f9a1c22p3", "Work")]).unwrap(),
        "UTC",
        UnixSecs::new(NOW),
    );
    match write.step() {
        Step::Refused(refusal) => assert_eq!(refusal.reason, Reason::Rejected),
        other => panic!("{other:?}"),
    }
    assert!(matches!(write.step(), Step::Done));
}

#[test]
fn the_home_of_a_collection_is_its_parent() {
    assert_eq!(Layout::home_of("/user/work/").as_deref(), Some("/user/"));
    assert_eq!(
        Layout::home_of("/remote.php/dav/calendars/greg/personal/").as_deref(),
        Some("/remote.php/dav/calendars/greg/")
    );
    assert_eq!(Layout::home_of("/work/").as_deref(), Some("/"));
    assert_eq!(Layout::home_of("/user/work"), None);
    assert_eq!(Layout::home_of("work/"), None);
}
