// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Creates, updates and deletes of single items.

use super::*;
use crate::connect::Reason;

const KEY: &str = "n3f9a1c22t12";
const HREF: &str = "/user/tasks/server-name.ics";

/// A task another client touched: a foreign property, an alarm of its own and attendee-less.
fn stored_task() -> String {
    crlf(
        "BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Other//EN
BEGIN:VTODO
UID:n3f9a1c22t12
DTSTAMP:20260101T000000Z
SUMMARY:Milk
SEQUENCE:2
X-APPLE-SORT-ORDER:5
BEGIN:VALARM
ACTION:DISPLAY
TRIGGER:-PT15M
DESCRIPTION:theirs
END:VALARM
END:VTODO
END:VCALENDAR
",
    )
}

fn script(steps: Vec<(Verb, &str, Reply)>) -> Script {
    Script::new(steps)
}

#[test]
fn a_create_is_a_put_that_may_not_replace() {
    let (out, seen) = run(
        vec![create(KEY, task("Milk"))],
        script(vec![(
            Verb::Put,
            "/user/tasks/n3f9a1c22t12.ics",
            Reply::Tag(201, "\"e1\""),
        )]),
    );
    let put = &seen[0];
    assert_eq!(put.if_none_match.as_deref(), Some("*"));
    assert_eq!(put.if_match, None);
    assert_eq!(put.auth, Auth::Basic);
    assert!(put.body.contains("UID:n3f9a1c22t12\r\n"), "{}", put.body);
    assert!(put.body.contains("SUMMARY:Milk"));
    assert!(!put.body.contains("ATTENDEE") && !put.body.contains("ORGANIZER"));
    let linked = pushed(&out, 0);
    assert_eq!(linked.key, KEY);
    let remote = linked.remote.as_ref().unwrap();
    assert_eq!(
        (remote.id.as_str(), remote.version.as_str()),
        (KEY, "\"e1\"")
    );
    assert_eq!(remote.href.as_deref(), Some("/user/tasks/n3f9a1c22t12.ics"));
    assert_eq!(linked.occ, None);
}

#[test]
fn an_event_goes_into_the_calendar_and_a_task_into_its_list() {
    let (out, seen) = run(
        vec![
            create(
                "n3f9a1c22e7",
                event("Dentist", "2026-12-07 10:00", "2026-12-07 11:00"),
            ),
            create("n3f9a1c22t3", task("Pay")),
        ],
        script(vec![
            (
                Verb::Put,
                "/user/cal/n3f9a1c22e7.ics",
                Reply::Tag(201, "\"a\""),
            ),
            (
                Verb::Put,
                "/user/tasks/n3f9a1c22t3.ics",
                Reply::Tag(201, "\"b\""),
            ),
        ]),
    );
    assert!(seen[0].body.contains("BEGIN:VEVENT"));
    assert!(seen[0]
        .body
        .contains("DTSTART;TZID=Europe/Berlin:20261207T100000"));
    assert!(seen[0].body.contains("BEGIN:VTIMEZONE"));
    assert!(seen[1].body.contains("BEGIN:VTODO"));
    assert_eq!(
        (pushed(&out, 0).key.as_str(), pushed(&out, 1).key.as_str()),
        ("n3f9a1c22e7", "n3f9a1c22t3")
    );
}

#[test]
fn a_put_with_no_tag_is_followed_by_a_get_for_it() {
    let (out, seen) = run(
        vec![create(KEY, task("Milk"))],
        script(vec![
            (
                Verb::Put,
                "/user/tasks/n3f9a1c22t12.ics",
                Reply::Status(201),
            ),
            (
                Verb::Get,
                "/user/tasks/n3f9a1c22t12.ics",
                Reply::Object("\"served\"", stored_task()),
            ),
        ]),
    );
    assert_eq!(seen.len(), 2);
    let remote = pushed(&out, 0).remote.as_ref().unwrap();
    assert_eq!(remote.version, "\"served\"");
}

#[test]
fn a_create_found_there_is_linked_when_it_already_says_the_same() {
    let (out, seen) = run(
        vec![create(KEY, task("Milk"))],
        script(vec![
            (
                Verb::Put,
                "/user/tasks/n3f9a1c22t12.ics",
                Reply::Status(412),
            ),
            (
                Verb::Get,
                "/user/tasks/n3f9a1c22t12.ics",
                Reply::Object("\"there\"", stored_task()),
            ),
        ]),
    );
    assert_eq!(seen.len(), 2, "no write for an object that is the same");
    let remote = pushed(&out, 0).remote.as_ref().unwrap();
    assert_eq!(remote.version, "\"there\"");
}

#[test]
fn a_create_found_there_with_other_words_is_changed_like_an_update() {
    let (out, seen) = run(
        vec![create(KEY, task("Oat milk"))],
        script(vec![
            (
                Verb::Put,
                "/user/tasks/n3f9a1c22t12.ics",
                Reply::Status(412),
            ),
            (
                Verb::Get,
                "/user/tasks/n3f9a1c22t12.ics",
                Reply::Object("\"there\"", stored_task()),
            ),
            (
                Verb::Put,
                "/user/tasks/n3f9a1c22t12.ics",
                Reply::Tag(204, "\"after\""),
            ),
        ]),
    );
    assert_eq!(seen[2].if_match.as_deref(), Some("\"there\""));
    assert!(seen[2].body.contains("SUMMARY:Oat milk"));
    assert_eq!(
        pushed(&out, 0).remote.as_ref().unwrap().version,
        "\"after\""
    );
}

#[test]
fn an_update_splices_into_what_is_stored_and_keeps_the_rest() {
    let mut fields = task("Oat milk");
    fields.priority = Some(5);
    let (out, seen) = run(
        vec![update(KEY, HREF, None, fields)],
        script(vec![
            (Verb::Get, HREF, Reply::Object("\"e1\"", stored_task())),
            (Verb::Put, HREF, Reply::Tag(204, "\"e2\"")),
        ]),
    );
    let put = &seen[1];
    assert_eq!(
        put.if_match.as_deref(),
        Some("\"e1\""),
        "the tag that was read"
    );
    assert_eq!(put.if_none_match, None);
    for kept in [
        "X-APPLE-SORT-ORDER:5",
        "DESCRIPTION:theirs",
        "TRIGGER:-PT15M",
    ] {
        assert!(put.body.contains(kept), "{kept} survives:\n{}", put.body);
    }
    assert!(put.body.contains("SUMMARY:Oat milk") && put.body.contains("PRIORITY:1"));
    assert!(put.body.contains("SEQUENCE:3"));
    let remote = pushed(&out, 0).remote.as_ref().unwrap();
    assert_eq!(
        (
            remote.id.as_str(),
            remote.version.as_str(),
            remote.href.as_deref()
        ),
        (KEY, "\"e2\"", Some(HREF))
    );
}

#[test]
fn an_update_of_an_object_that_says_the_same_writes_nothing() {
    let (out, seen) = run(
        vec![update(KEY, HREF, None, task("Milk"))],
        script(vec![(
            Verb::Get,
            HREF,
            Reply::Object("\"e1\"", stored_task()),
        )]),
    );
    assert_eq!(seen.len(), 1);
    assert_eq!(pushed(&out, 0).remote.as_ref().unwrap().version, "\"e1\"");
}

#[test]
fn a_412_on_the_put_reads_again_and_links_what_already_matches() {
    let after = stored_task().replace("SUMMARY:Milk", "SUMMARY:Oat milk");
    let (out, seen) = run(
        vec![update(KEY, HREF, None, task("Oat milk"))],
        script(vec![
            (Verb::Get, HREF, Reply::Object("\"e1\"", stored_task())),
            (Verb::Put, HREF, Reply::Status(412)),
            (Verb::Get, HREF, Reply::Object("\"e2\"", after)),
        ]),
    );
    assert_eq!(seen.len(), 3);
    assert_eq!(pushed(&out, 0).remote.as_ref().unwrap().version, "\"e2\"");
}

#[test]
fn a_412_on_the_put_that_found_other_words_is_a_conflict() {
    let after = stored_task().replace("SUMMARY:Milk", "SUMMARY:Soy milk");
    let (out, _) = run(
        vec![update(KEY, HREF, None, task("Oat milk"))],
        script(vec![
            (Verb::Get, HREF, Reply::Object("\"e1\"", stored_task())),
            (Verb::Put, HREF, Reply::Status(412)),
            (Verb::Get, HREF, Reply::Object("\"e2\"", after)),
        ]),
    );
    let refusal = refused(&out, 0);
    assert_eq!(
        (refusal.id.as_str(), refusal.reason),
        (KEY, Reason::Conflict)
    );
}

#[test]
fn an_update_of_an_object_that_is_gone_is_a_conflict() {
    let (out, _) = run(
        vec![update(KEY, HREF, None, task("Milk"))],
        script(vec![(Verb::Get, HREF, Reply::Status(404))]),
    );
    assert_eq!(refused(&out, 0).reason, Reason::Conflict);
}

#[test]
fn a_delete_carries_the_version_and_a_missing_object_is_done() {
    let (out, seen) = run(
        vec![
            delete("a", "/user/tasks/a.ics", Some("\"v1\""), None),
            delete("b", "/user/tasks/b.ics", None, None),
            delete("c", "/user/tasks/c.ics", Some("\"v3\""), None),
        ],
        script(vec![
            (Verb::Delete, "/user/tasks/a.ics", Reply::Status(204)),
            (Verb::Delete, "/user/tasks/b.ics", Reply::Status(404)),
            (Verb::Delete, "/user/tasks/c.ics", Reply::Status(410)),
        ]),
    );
    assert_eq!(seen[0].if_match.as_deref(), Some("\"v1\""));
    assert_eq!(seen[1].if_match, None);
    for at in 0..3 {
        let done = pushed(&out, at);
        assert!(done.remote.is_none() && done.occ.is_none());
    }
    assert_eq!(pushed(&out, 1).key, "b");
}

#[test]
fn a_delete_of_a_changed_object_is_a_conflict_and_the_others_go_on() {
    let (out, _) = run(
        vec![
            delete("a", "/user/tasks/a.ics", Some("\"v1\""), None),
            delete("b", "/user/tasks/b.ics", Some("\"v2\""), None),
        ],
        script(vec![
            (Verb::Delete, "/user/tasks/a.ics", Reply::Status(412)),
            (Verb::Delete, "/user/tasks/b.ics", Reply::Status(204)),
        ]),
    );
    let refusal = refused(&out, 0);
    assert_eq!(
        (refusal.id.as_str(), refusal.reason),
        ("a", Reason::Conflict)
    );
    assert_eq!(pushed(&out, 1).key, "b");
}

#[test]
fn an_item_with_no_address_or_no_place_is_refused_and_nothing_is_sent() {
    let mut no_href = update(KEY, HREF, None, task("Milk"));
    if let Put::Update { href, .. } = &mut no_href {
        *href = None;
    }
    let mut homeless = task("Milk");
    homeless.list = None;
    let (out, seen) = run(
        vec![no_href, create("n3f9a1c22t9", homeless)],
        script(vec![]),
    );
    assert!(seen.is_empty());
    assert_eq!(refused(&out, 0).reason, Reason::Malformed);
    assert_eq!(refused(&out, 1).reason, Reason::Rejected);
}

#[test]
fn an_object_over_the_item_limit_is_refused_as_too_long() {
    let big = crlf(&format!(
        "BEGIN:VCALENDAR\nBEGIN:VTODO\nUID:x\nDESCRIPTION:{}\nEND:VTODO\nEND:VCALENDAR\n",
        "x".repeat(crate::params::K_CONN_ITEM_MAX)
    ));
    let (out, seen) = run(
        vec![update(KEY, HREF, None, task("Milk"))],
        script(vec![(Verb::Get, HREF, Reply::Object("\"e1\"", big))]),
    );
    assert_eq!(seen.len(), 1);
    assert_eq!(refused(&out, 0).reason, Reason::TooLong);
}

#[test]
fn an_object_the_other_side_changed_since_the_link_is_not_written_over() {
    let (out, seen) = run(
        vec![update_from(
            KEY,
            HREF,
            None,
            Some("\"old\""),
            task("Oat milk"),
        )],
        script(vec![(
            Verb::Get,
            HREF,
            Reply::Object("\"newer\"", stored_task()),
        )]),
    );
    assert_eq!(seen.len(), 1, "only the read: nothing is written");
    assert_eq!(refused(&out, 0).reason, Reason::Conflict);
}

#[test]
fn an_object_at_the_linked_version_is_written_and_one_that_already_says_it_is_linked() {
    let (out, seen) = run(
        vec![update_from(
            KEY,
            HREF,
            None,
            Some("\"e1\""),
            task("Oat milk"),
        )],
        script(vec![
            (Verb::Get, HREF, Reply::Object("\"e1\"", stored_task())),
            (Verb::Put, HREF, Reply::Tag(204, "\"e2\"")),
        ]),
    );
    assert_eq!(seen[1].if_match.as_deref(), Some("\"e1\""));
    assert_eq!(pushed(&out, 0).remote.as_ref().unwrap().version, "\"e2\"");

    // the other side changed it, but to what the device holds: nothing to decide
    let (out, seen) = run(
        vec![update_from(KEY, HREF, None, Some("\"old\""), task("Milk"))],
        script(vec![(
            Verb::Get,
            HREF,
            Reply::Object("\"newer\"", stored_task()),
        )]),
    );
    assert_eq!(seen.len(), 1);
    assert_eq!(
        pushed(&out, 0).remote.as_ref().unwrap().version,
        "\"newer\""
    );
}

#[test]
fn a_version_this_push_wrote_is_not_a_change_of_the_other_side() {
    // two occurrences of one series: the first write changes the object's tag under the second's link
    let series = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VEVENT\r\nUID:w\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;TZID=Europe/Berlin:20261207T100000\r\nDTEND;TZID=Europe/Berlin:20261207T110000\r\nRRULE:FREQ=WEEKLY;COUNT=6\r\nSUMMARY:Standup\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let moved = |day: &str| event("Standup", &format!("{day} 11:00"), &format!("{day} 12:00"));
    let put = |occ: &str, day: &str| {
        update_from(
            "w",
            "/user/cal/w.ics",
            Some(occ),
            Some("\"v0\""),
            moved(day),
        )
    };
    let after_first = series.replace(
        "END:VEVENT\r\nEND:VCALENDAR",
        "END:VEVENT\r\nBEGIN:VEVENT\r\nUID:w\r\nDTSTAMP:20260101T000000Z\r\nRECURRENCE-ID;TZID=Europe/Berlin:20261214T100000\r\nDTSTART;TZID=Europe/Berlin:20261214T110000\r\nDTEND;TZID=Europe/Berlin:20261214T120000\r\nSUMMARY:Standup\r\nEND:VEVENT\r\nEND:VCALENDAR",
    );
    let (out, _) = run(
        vec![
            put("20261214T100000", "2026-12-14"),
            put("20261221T100000", "2026-12-21"),
        ],
        script(vec![
            (
                Verb::Get,
                "/user/cal/w.ics",
                Reply::Object("\"v0\"", series.to_owned()),
            ),
            (Verb::Put, "/user/cal/w.ics", Reply::Tag(204, "\"v1\"")),
            (
                Verb::Get,
                "/user/cal/w.ics",
                Reply::Object("\"v1\"", after_first),
            ),
            (Verb::Put, "/user/cal/w.ics", Reply::Tag(204, "\"v2\"")),
        ]),
    );
    assert_eq!(out.len(), 2);
    assert_eq!(pushed(&out, 1).remote.as_ref().unwrap().version, "\"v2\"");
}
