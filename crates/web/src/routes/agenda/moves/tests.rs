// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use nota_core::agenda::edit::{EventForm, TaskForm};
use nota_core::agenda::journal::EndRow;
use nota_core::agenda::model::{EventId, TaskId};

use crate::backend::EditOutcome;
use crate::fake::{blank_task, FakeBackend};
use crate::http::percent_encode;
use crate::routes::test_http::{get, post, request, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
const HOSTILE: &str = "<script>alert(1)</script>";

/// The fake's clock is Wednesday 21 October 2026 (week 2026-W43).
fn fake() -> FakeBackend {
    FakeBackend::new(3)
}

fn event_form(title: &str, date: Option<&str>, time: Option<&str>, end: EndRow) -> EventForm {
    EventForm {
        title: title.to_string(),
        start_date: date.map(str::to_string),
        start_time: time.map(str::to_string),
        end,
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
    }
}

/// An hour-long event on Wednesday at 10:00.
fn dentist(fake: &FakeBackend) -> EventId {
    let form = event_form(
        "Dentist",
        Some("2026-10-21"),
        Some("10:00"),
        EndRow::Length(60),
    );
    fake.add_event(form).expect("event added")
}

fn body(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(name, value)| format!("{name}={}", percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn stamp_of(fake: &FakeBackend, id: EventId) -> i64 {
    fake.event_detail(id).expect("event").changed.get()
}

fn form_of(fake: &FakeBackend, id: EventId) -> EventForm {
    fake.event_detail(id).expect("event").form
}

/// The path, an event's `move`.
fn move_path(id: EventId) -> String {
    format!("/calendar/e/{}/move", id.get())
}

fn location(answer: &Answer) -> &str {
    assert_eq!(answer.code, 303, "{}", answer.head);
    answer.header("location").expect("a location")
}

fn send(fake: &FakeBackend, path: &str, pairs: &[(&str, &str)]) -> Answer {
    post(fake, path, SAME, &body(pairs))
}

/// The hidden inputs of the page's undo bar, as the browser would post them, and its action.
fn bar_of(html: &str) -> (String, Vec<(String, String)>) {
    let start = html.find("<form class=\"undobar\"").expect("the undo bar");
    let rest = &html[start..];
    let end = rest.find("</form>").expect("end of the bar");
    let bar = &rest[..end];
    let action = bar
        .split("action=\"")
        .nth(1)
        .and_then(|tail| tail.split('"').next())
        .expect("action")
        .to_string();
    let fields = bar
        .split("<input type=\"hidden\" name=\"")
        .skip(1)
        .map(|part| {
            let (name, tail) = part.split_once("\" value=\"").expect("value");
            (
                name.to_string(),
                tail.split('"').next().expect("end").to_string(),
            )
        })
        .collect();
    (action, fields)
}

/// Follows the redirect to the page and posts what its undo bar holds.
fn press_undo(fake: &FakeBackend, redirect: &str) -> Answer {
    let page = get(fake, redirect);
    assert_eq!(page.code, 200);
    let (action, fields) = bar_of(&page.text());
    let pairs: Vec<(&str, &str)> = fields
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    send(fake, &action, &pairs)
}

// ---- an event ---------------------------------------------------------------------------------

#[test]
fn a_dropped_event_moves_and_keeps_what_the_form_keeps() {
    let fake = fake();
    let id = dentist(&fake);
    let seen = stamp_of(&fake, id).to_string();
    let answer = send(
        &fake,
        &move_path(id),
        &[
            ("start", "2026-10-22T11:30"),
            ("length", "60"),
            ("seen", &seen),
        ],
    );
    let to = location(&answer);
    assert!(
        to.starts_with("/calendar?week=2026-W43&msg=event-moved&undo=e&uid=1&ustart=2026-10-21T10%3A00&uend=&ulen=60&useen="),
        "{to}"
    );
    let form = form_of(&fake, id);
    assert_eq!(form.start_date.as_deref(), Some("2026-10-22"));
    assert_eq!(form.start_time.as_deref(), Some("11:30"));
    assert_eq!(form.end, EndRow::Length(60));
    assert_eq!(form.title, "Dentist");
    assert!(stamp_of(&fake, id) > seen.parse::<i64>().expect("stamp"));
    let week = get(&fake, to).text();
    assert!(week.contains("The event was moved."), "{week}");
}

#[test]
fn a_drop_to_another_week_goes_to_that_week() {
    let fake = fake();
    let id = dentist(&fake);
    let seen = stamp_of(&fake, id).to_string();
    let answer = send(
        &fake,
        &move_path(id),
        &[("start", "2026-10-26"), ("seen", &seen)],
    );
    assert!(
        location(&answer).starts_with("/calendar?week=2026-W44&msg=event-moved"),
        "{}",
        answer.head
    );
    let form = form_of(&fake, id);
    assert_eq!(
        (form.start_date.as_deref(), form.start_time.as_deref()),
        (Some("2026-10-26"), None)
    );
    assert_eq!(form.end, EndRow::Point);
}

#[test]
fn a_resize_changes_only_the_end() {
    let fake = fake();
    let id = dentist(&fake);
    let seen = stamp_of(&fake, id).to_string();
    let answer = send(
        &fake,
        &move_path(id),
        &[
            ("start", "2026-10-21T10:00"),
            ("end", "2026-10-21T12:15"),
            ("seen", &seen),
        ],
    );
    assert!(location(&answer).contains("msg=event-moved"));
    let form = form_of(&fake, id);
    assert_eq!(form.start_time.as_deref(), Some("10:00"));
    assert_eq!(
        form.end,
        EndRow::Until {
            date: "2026-10-21".to_string(),
            time: Some("12:15".to_string())
        }
    );
}

#[test]
fn a_stale_seen_moves_nothing() {
    let fake = fake();
    let id = dentist(&fake);
    let seen = stamp_of(&fake, id).to_string();
    fake.touch_event(id);
    let before = (form_of(&fake, id), stamp_of(&fake, id));
    let answer = send(
        &fake,
        &move_path(id),
        &[
            ("start", "2026-10-23T09:00"),
            ("length", "60"),
            ("seen", &seen),
        ],
    );
    assert_eq!(
        location(&answer),
        "/calendar?week=2026-W43&msg=move-changed"
    );
    assert_eq!((form_of(&fake, id), stamp_of(&fake, id)), before);
    let week = get(&fake, location(&answer)).text();
    assert!(week.contains("It changed since you looked"));
    assert!(week.contains("notice toast problem"));
}

#[test]
fn an_end_that_cannot_be_is_refused_by_the_application_and_changes_nothing() {
    let fake = fake();
    let id = dentist(&fake);
    let seen = stamp_of(&fake, id).to_string();
    let before = (form_of(&fake, id), stamp_of(&fake, id));
    for pairs in [
        // before the start
        vec![("start", "2026-10-21T10:00"), ("end", "2026-10-21T09:00")],
        // an end and a length are two ends
        vec![
            ("start", "2026-10-21T10:00"),
            ("end", "2026-10-21T11:00"),
            ("length", "30"),
        ],
        // a time without a date, a length that is no number, a date that does not exist
        vec![("start", "2026-10-21T10:00"), ("length", "x")],
        vec![("start", "2026-13-40T10:00"), ("length", "60")],
        vec![("start", "2026-10-21T25:00"), ("length", "60")],
    ] {
        let mut all = pairs.clone();
        all.push(("seen", &seen));
        let answer = send(&fake, &move_path(id), &all);
        assert_eq!(
            location(&answer),
            "/calendar?week=2026-W43&msg=move-invalid",
            "{pairs:?}"
        );
        assert_eq!(
            (form_of(&fake, id), stamp_of(&fake, id)),
            before,
            "{pairs:?}"
        );
    }
}

#[test]
fn the_undo_puts_the_old_values_back_with_the_new_stamp_and_offers_no_undo() {
    let fake = fake();
    let id = dentist(&fake);
    let original = form_of(&fake, id);
    let seen = stamp_of(&fake, id).to_string();
    let moved = send(
        &fake,
        &move_path(id),
        &[
            ("start", "2026-10-23T16:00"),
            ("end", "2026-10-23T17:00"),
            ("seen", &seen),
        ],
    );
    let redirect = location(&moved).to_string();
    assert_ne!(form_of(&fake, id), original);
    let page = get(&fake, &redirect).text();
    let (action, fields) = bar_of(&page);
    assert_eq!(action, move_path(id));
    assert!(fields.contains(&("seen".to_string(), stamp_of(&fake, id).to_string())));
    assert!(page.find("<form class=\"undobar\"").expect("bar") < page.find("<h1>").expect("title"));
    let undone = press_undo(&fake, &redirect);
    assert_eq!(location(&undone), "/calendar?week=2026-W43&msg=move-undone");
    // the length it had, not an end at the same minute
    assert_eq!(form_of(&fake, id), original);
    let week = get(&fake, location(&undone)).text();
    assert!(week.contains("The move was undone."));
    assert!(!week.contains("undobar"));
    // the same bar pressed again is stale: the undo raised the stamp
    let again = press_undo(&fake, &redirect);
    assert_eq!(location(&again), "/calendar?week=2026-W43&msg=move-changed");
}

#[test]
fn an_undo_after_another_change_is_refused_like_any_stale_save() {
    let fake = fake();
    let id = dentist(&fake);
    let seen = stamp_of(&fake, id).to_string();
    let moved = send(
        &fake,
        &move_path(id),
        &[
            ("start", "2026-10-22T10:00"),
            ("length", "60"),
            ("seen", &seen),
        ],
    );
    let redirect = location(&moved).to_string();
    fake.touch_event(id);
    let moved_form = form_of(&fake, id);
    let undone = press_undo(&fake, &redirect);
    assert!(location(&undone).contains("msg=move-changed"));
    assert_eq!(form_of(&fake, id), moved_form);
}

#[test]
fn an_undated_event_is_dated_by_a_drop_and_gets_no_undo() {
    let fake = fake();
    let id = fake
        .add_event(event_form("Someday", None, None, EndRow::Point))
        .expect("event");
    let seen = stamp_of(&fake, id).to_string();
    let answer = send(
        &fake,
        &move_path(id),
        &[("start", "2026-10-22"), ("seen", &seen)],
    );
    assert_eq!(location(&answer), "/calendar?week=2026-W43&msg=event-moved");
    assert_eq!(form_of(&fake, id).start_date.as_deref(), Some("2026-10-22"));
}

#[test]
fn a_device_that_cannot_save_says_so() {
    let fake = fake();
    let id = dentist(&fake);
    let seen = stamp_of(&fake, id).to_string();
    for reply in [EditOutcome::Failed, EditOutcome::Full] {
        fake.set_edit_reply(Some(reply));
        let answer = send(
            &fake,
            &move_path(id),
            &[
                ("start", "2026-10-22T10:00"),
                ("length", "60"),
                ("seen", &seen),
            ],
        );
        assert_eq!(location(&answer), "/calendar?week=2026-W43&msg=move-failed");
    }
    fake.set_edit_reply(Some(EditOutcome::Gone));
    let gone = send(
        &fake,
        &move_path(id),
        &[
            ("start", "2026-10-22T10:00"),
            ("length", "60"),
            ("seen", &seen),
        ],
    );
    assert_eq!(location(&gone), "/calendar?week=2026-W43&msg=event-gone");
}

#[test]
fn an_event_that_is_gone_sends_the_calendar() {
    let fake = fake();
    let answer = send(
        &fake,
        "/calendar/e/9/move",
        &[("start", "2026-10-22"), ("seen", "5")],
    );
    assert_eq!(location(&answer), "/calendar?msg=event-gone");
}

// ---- a task -----------------------------------------------------------------------------------

fn dated(title: &str, date: &str, time: Option<&str>) -> TaskForm {
    TaskForm {
        due_date: Some(date.to_string()),
        due_time: time.map(str::to_string),
        ..blank_task(title)
    }
}

fn task_id(n: u32) -> TaskId {
    TaskId::new(n).expect("task id")
}

fn task_stamp(fake: &FakeBackend, id: TaskId) -> i64 {
    fake.task_stamp(id).expect("task").get()
}

fn task_path(id: TaskId) -> String {
    format!("/tasks/{}/move", id.get())
}

#[test]
fn a_dropped_task_changes_its_day_and_keeps_its_time() {
    let fake = fake();
    let id = fake.add_task(dated("Pay", "2026-10-21", Some("09:30")));
    let seen = task_stamp(&fake, id).to_string();
    let answer = send(
        &fake,
        &task_path(id),
        &[("date", "2026-10-23"), ("seen", &seen)],
    );
    let to = location(&answer);
    assert!(
        to.starts_with(
            "/calendar?week=2026-W43&msg=task-moved&undo=t&uid=1&udate=2026-10-21&useen="
        ),
        "{to}"
    );
    let form = fake.task_form(id).expect("task");
    assert_eq!(form.due_date.as_deref(), Some("2026-10-23"));
    assert_eq!(form.due_time.as_deref(), Some("09:30"));
    assert_eq!(form.title, "Pay");
    // and the undo puts the day back
    let undone = press_undo(&fake, to);
    assert_eq!(location(&undone), "/calendar?week=2026-W43&msg=move-undone");
    assert_eq!(
        fake.task_form(id).expect("task").due_date.as_deref(),
        Some("2026-10-21")
    );
}

#[test]
fn a_stale_task_or_a_bad_day_moves_nothing() {
    let fake = fake();
    let id = fake.add_task(dated("Pay", "2026-10-21", None));
    let seen = task_stamp(&fake, id).to_string();
    let before = (
        fake.task_form(id).expect("task").due_date,
        task_stamp(&fake, id),
    );
    let bad = send(
        &fake,
        &task_path(id),
        &[("date", "2026-02-30"), ("seen", &seen)],
    );
    assert_eq!(location(&bad), "/calendar?week=2026-W43&msg=move-invalid");
    fake.touch_task(id);
    let stale = send(
        &fake,
        &task_path(id),
        &[("date", "2026-10-23"), ("seen", &seen)],
    );
    assert_eq!(location(&stale), "/calendar?week=2026-W43&msg=move-changed");
    assert_eq!(
        fake.task_form(id).expect("task").due_date,
        before.0,
        "no move"
    );
    let gone = send(
        &fake,
        "/tasks/9/move",
        &[("date", "2026-10-23"), ("seen", "1")],
    );
    assert_eq!(location(&gone), "/calendar?msg=task-gone");
}

fn weekly_series(fake: &FakeBackend) {
    let fields = body(&[
        ("title", "Water"),
        ("description", ""),
        ("due_date", "2026-10-22"),
        ("due_time", ""),
        ("priority", "0"),
        ("project", "1"),
        ("done", "0"),
        ("repeat", "days"),
        ("every", "7"),
        ("month_day", ""),
        ("until", "2026-11-12"),
    ]);
    let made = post(fake, "/tasks/new", SAME, &fields);
    assert_eq!(made.code, 303);
}

#[test]
fn an_instance_of_a_series_moves_alone_and_stays_in_its_series() {
    let fake = fake();
    weekly_series(&fake);
    let dates = |fake: &FakeBackend| -> Vec<String> {
        fake.task_ids()
            .into_iter()
            .filter_map(|id| fake.task_form(id)?.due_date)
            .collect()
    };
    assert_eq!(
        dates(&fake),
        ["2026-10-22", "2026-10-29", "2026-11-05", "2026-11-12"]
    );
    let second = task_id(2);
    let seen = task_stamp(&fake, second).to_string();
    let answer = send(
        &fake,
        &task_path(second),
        &[("date", "2026-10-30"), ("seen", &seen)],
    );
    assert!(location(&answer).contains("msg=task-moved"));
    assert_eq!(
        dates(&fake),
        ["2026-10-22", "2026-10-30", "2026-11-05", "2026-11-12"]
    );
    let page = get(&fake, "/t/2").text();
    assert!(
        page.contains("Repeats every 7 days"),
        "still an instance: {page}"
    );
    press_undo(&fake, location(&answer));
    assert_eq!(
        dates(&fake),
        ["2026-10-22", "2026-10-29", "2026-11-05", "2026-11-12"]
    );
}

// ---- both -------------------------------------------------------------------------------------

#[test]
fn a_post_from_another_site_or_without_its_fields_changes_nothing() {
    let fake = fake();
    let id = dentist(&fake);
    let task = fake.add_task(dated("Pay", "2026-10-21", None));
    let seen = stamp_of(&fake, id).to_string();
    let tseen = task_stamp(&fake, task).to_string();
    let event_pairs = body(&[
        ("start", "2026-10-22T10:00"),
        ("length", "60"),
        ("seen", &seen),
    ]);
    let task_pairs = body(&[("date", "2026-10-23"), ("seen", &tseen)]);
    assert_eq!(post(&fake, &move_path(id), CROSS, &event_pairs).code, 403);
    assert_eq!(post(&fake, &task_path(task), CROSS, &task_pairs).code, 403);
    // a browser that sends no Sec-Fetch-Site is judged by its Origin, as every POST
    assert_eq!(
        post(
            &fake,
            &move_path(id),
            "Origin: http://evil.example\r\n",
            &event_pairs
        )
        .code,
        403
    );
    for (path, fields) in [
        (
            move_path(id),
            body(&[("start", "2026-10-22"), ("seen", "x1")]),
        ),
        (move_path(id), body(&[("start", "2026-10-22")])),
        (move_path(id), body(&[("start", ""), ("seen", &seen)])),
        (move_path(id), body(&[("seen", &seen)])),
        (task_path(task), body(&[("date", "2026-10-23")])),
        (task_path(task), body(&[("date", ""), ("seen", &tseen)])),
        (task_path(task), body(&[("seen", &tseen)])),
    ] {
        assert_eq!(
            post(&fake, &path, SAME, &fields).code,
            400,
            "{path} {fields}"
        );
    }
    assert_eq!(form_of(&fake, id).start_time.as_deref(), Some("10:00"));
    assert_eq!(
        fake.task_form(task).expect("task").due_date.as_deref(),
        Some("2026-10-21")
    );
}

#[test]
fn the_endpoints_take_only_post_and_only_real_item_numbers() {
    let fake = fake();
    let id = dentist(&fake);
    for path in [move_path(id), task_path(task_id(1))] {
        let answer = get(&fake, &path);
        assert_eq!(answer.code, 405, "{path}");
        assert_eq!(answer.header("allow"), Some("POST"));
    }
    for path in [
        "/calendar/e/0/move",
        "/calendar/e/x/move",
        "/calendar/e/1/moves",
        "/tasks/0/move",
        "/tasks/new/move",
        "/tasks/1/move/x",
    ] {
        let answer = request(
            &fake,
            &format!("POST {path} HTTP/1.1\r\nHost: nota.local\r\n{SAME}Content-Length: 0\r\n\r\n"),
        );
        assert_eq!(answer.code, 404, "{path}");
    }
}

#[test]
fn the_bar_shows_only_for_a_move_and_only_for_a_whole_undo() {
    let fake = fake();
    let bar = "ustart=2026-10-21T10%3A00&uend=&ulen=60&useen=5";
    let with =
        |msg: &str, rest: &str| get(&fake, &format!("/calendar?week=2026-W43{msg}{rest}")).text();
    let good = format!("&undo=e&uid=1&{bar}");
    assert!(with("&msg=event-moved", &good).contains("class=\"undobar\""));
    assert!(
        with("&msg=task-moved", "&undo=t&uid=1&udate=2026-10-21&useen=5")
            .contains("action=\"/tasks/1/move\"")
    );
    // no move notice, another notice, no notice
    assert!(!with("&msg=event-saved", &good).contains("undobar"));
    assert!(!with("", &good).contains("undobar"));
    // a part missing or of the wrong shape
    assert!(!with("&msg=event-moved", "&undo=e&uid=1").contains("undobar"));
    let hostile = format!("&undo=e&uid=1&ustart={}&useen=5", percent_encode(HOSTILE));
    let page = with("&msg=event-moved", &hostile);
    assert!(!page.contains("undobar"));
    assert!(!page.contains(HOSTILE));
}
