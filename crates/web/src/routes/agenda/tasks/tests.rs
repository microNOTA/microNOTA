// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use nota_core::agenda::edit::TaskForm;
use nota_core::agenda::journal::{ReminderRow, ReminderSpecRow, ReminderStateRow, WhenRow};
use nota_core::agenda::model::TaskId;
use nota_core::params::K_WEB_ROWS;
use nota_core::recording::RecordingId;

use crate::backend::TaskSource;
use crate::fake::{blank_task, FakeBackend};
use crate::http::percent_encode;
use crate::pages::strings;
use crate::routes::test_http::{get, post, request, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
/// Hostile text: every place the page shows some must escape it.
const HOSTILE: &str = "<script>alert(1)</script>";
const ESCAPED: &str = "&lt;script&gt;alert(1)&lt;/script&gt;";

fn id(n: u32) -> TaskId {
    TaskId::new(n).expect("task id")
}

/// The fake's clock is Wednesday 21 October 2026, 14:13 in Berlin.
fn fake() -> FakeBackend {
    FakeBackend::new(3)
}

fn dated(title: &str, date: &str) -> TaskForm {
    TaskForm {
        due_date: Some(date.to_string()),
        ..blank_task(title)
    }
}

/// A form body: the fields of a plain new task, with `extra` replacing the ones it names and
/// adding the others (a field may repeat in `extra`).
fn fields(extra: &[(&str, &str)]) -> String {
    let base = [
        ("title", "Buy milk"),
        ("description", ""),
        ("due_date", ""),
        ("due_time", ""),
        ("priority", "0"),
        ("project", "1"),
        ("done", "0"),
        ("repeat", "none"),
        ("every", "1"),
        ("month_day", ""),
        ("until", ""),
    ];
    let mut pairs: Vec<(&str, &str)> = base
        .into_iter()
        .filter(|(name, _)| !extra.iter().any(|(other, _)| other == name))
        .collect();
    pairs.extend_from_slice(extra);
    pairs
        .iter()
        .map(|(name, value)| format!("{name}={}", percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn stamp(fake: &FakeBackend, task: u32) -> i64 {
    fake.task_stamp(id(task)).expect("task").get()
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

fn titles(fake: &FakeBackend) -> Vec<String> {
    fake.task_ids()
        .into_iter()
        .filter_map(|task| fake.task_form(task))
        .map(|form| form.title)
        .collect()
}

/// A post with the cross-site rule satisfied.
fn same(fake: &FakeBackend, target: &str, body: &str) -> Answer {
    post(fake, target, SAME, body)
}

// ---- the list --------------------------------------------------------------------------------

#[test]
fn the_list_has_the_devices_groups_each_under_its_heading() {
    let fake = fake();
    fake.add_task(dated("Pay the rent", "2026-10-20"));
    fake.add_task(TaskForm {
        due_time: Some("16:00".to_string()),
        priority: 4,
        ..dated("Call Anna", "2026-10-21")
    });
    fake.add_task(dated("Dentist", "2026-10-23"));
    fake.add_task(dated("Taxes", "2026-11-30"));
    fake.add_task(blank_task("Someday"));
    let done = fake.add_task(blank_task("Old news"));
    fake.set_task_done(done, true, fake.now());
    let answer = get(&fake, "/tasks");
    assert_eq!(answer.code, 200);
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    let html = answer.text();
    assert!(
        html.contains("<h1>tasks<small>5 OPEN</small></h1>"),
        "{html}"
    );
    let at = |word: &str| {
        html.find(&format!("<p class=\"lbl\">{word}</p><ol class=\"rows\">"))
            .unwrap_or_else(|| panic!("no heading {word}"))
    };
    let headings = [
        at("TODAY"),
        at("UPCOMING"),
        at("NO DATE"),
        at("OVERDUE"),
        at("DONE"),
    ];
    assert!(headings.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(html.matches("<form class=\"row").count(), 6);
    for due in ["16:00", "FRI", "30 NOV"] {
        assert!(html.contains(&format!("{due}</span></form>")), "{due}");
    }
    assert!(html.contains("<span class=\"pill\">URGENT</span>16:00"));
    assert!(html.contains("<form class=\"row done\""));
    assert!(html.contains("class=\"box on\" aria-label=\"Reopen: Old news\""));
    assert!(html.contains("class=\"box\" aria-label=\"Mark done: Dentist\""));
    assert!(html.contains("<a href=\"/tasks?page=1&amp;edit=3\">Dentist</a>"));
}

#[test]
fn a_row_posts_the_toggle_with_the_stamp_and_the_way_back() {
    let fake = fake();
    let task = fake.add_task(blank_task("Dentist"));
    let html = get(&fake, "/tasks?page=1").text();
    let stamp = stamp(&fake, task.get());
    assert!(html.contains(&format!(
        "action=\"/t/1/done\"><input type=\"hidden\" name=\"changed\" value=\"{stamp}\"><input type=\"hidden\" name=\"done\" value=\"1\"><input type=\"hidden\" name=\"back\" value=\"/tasks?page=1\">"
    )));
}

#[test]
fn an_empty_list_says_so() {
    let html = get(&fake(), "/tasks").text();
    assert!(html.contains("<p class=\"empty\">No tasks</p>"));
    assert!(html.contains("<small>0 OPEN</small>"));
    assert!(html.contains("href=\"/tasks/new\""));
}

#[test]
fn the_list_filters_by_project_tag_and_done() {
    let fake = fake();
    fake.add_project(2, "Küche", false);
    fake.add_tag(1, "home");
    fake.add_task(TaskForm {
        project: 2,
        tags: vec![1],
        ..blank_task("Tile")
    });
    fake.add_task(blank_task("Mail"));
    let done = fake.add_task(blank_task("Sent"));
    fake.set_task_done(done, true, fake.now());
    let rows = |target: &str| {
        let html = get(&fake, target).text();
        assert_eq!(get(&fake, target).code, 200, "{target}");
        html.matches("<form class=\"row").count()
    };
    assert_eq!(rows("/tasks"), 3);
    assert_eq!(rows("/tasks?project=kuche"), 1);
    assert_eq!(rows("/tasks?project=K%C3%9CCHE&tag=HOME"), 1);
    assert_eq!(rows("/tasks?tag=home"), 1);
    assert_eq!(rows("/tasks?project=inbox"), 2);
    assert_eq!(rows("/tasks?show=open"), 2);
    assert_eq!(rows("/tasks?show=done"), 1);
    let html = get(&fake, "/tasks?project=kuche&show=open").text();
    assert!(html.contains("<span class=\"lbl\">PROJECT</span> kuche "));
    assert!(html.contains("<a href=\"/tasks?page=1&amp;show=open\">Show all tasks</a>"));
    assert!(html.contains("<strong>Open</strong>"));
    assert!(html.contains("<a href=\"/tasks?page=1&amp;project=kuche\">Listed</a>"));
    let none = get(&fake, "/tasks?project=nowhere").text();
    assert!(none.contains("No task matches."));
}

#[test]
fn a_bad_query_is_refused() {
    let fake = fake();
    for target in [
        "/tasks?show=everything",
        "/tasks?page=0",
        "/tasks?page=x",
        "/tasks?project=a%00b",
        "/tasks?tag=a%0Db",
    ] {
        assert_eq!(get(&fake, target).code, 400, "{target}");
    }
}

#[test]
fn the_list_pages_by_k_web_rows_and_keeps_the_filter() {
    let fake = fake();
    for n in 0..(2 * K_WEB_ROWS + 20) {
        fake.add_task(blank_task(&format!("Task {n:03}")));
    }
    let first = get(&fake, "/tasks?show=open").text();
    assert_eq!(first.matches("<form class=\"row").count(), K_WEB_ROWS);
    assert!(first.contains("Page 1 of 3"));
    assert!(first.contains("<a rel=\"next\" href=\"/tasks?page=2&amp;show=open\">Older</a>"));
    assert!(!first.contains("rel=\"prev\""));
    let last = get(&fake, "/tasks?page=3").text();
    assert_eq!(last.matches("<form class=\"row").count(), 20);
    assert!(last.contains("rel=\"prev\""));
    let past = get(&fake, "/tasks?page=9").text();
    assert!(past.contains("Page 3 of 3"));
    assert!(past.contains("Task 119"));
}

// ---- the form --------------------------------------------------------------------------------

/// The names the routes read are the names the form writes.
#[test]
fn the_new_form_writes_every_field_the_route_reads() {
    let fake = fake();
    fake.add_project(2, "Household", false);
    fake.add_project(3, "Old", true);
    fake.add_tag(1, "home");
    let answer = get(&fake, "/tasks/new");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("<form method=\"post\" action=\"/tasks/new\">"));
    for name in [
        strings::F_TITLE,
        strings::F_DESCRIPTION,
        strings::F_DUE_DATE,
        strings::F_DUE_TIME,
        strings::F_PRIORITY,
        strings::F_PROJECT,
        strings::F_TAG,
        strings::F_DONE,
        strings::F_REMINDER_DATE,
        strings::F_REMINDER_TIME,
        strings::F_REMINDER_BEFORE,
        strings::F_REPEAT,
        strings::F_EVERY,
        strings::F_WEEKDAY,
        strings::F_MONTH_DAY,
        strings::F_UNTIL,
    ] {
        assert!(html.contains(&format!("name=\"{name}\"")), "{name}");
    }
    assert!(!html.contains("name=\"changed\""));
    for level in strings::PRIORITIES {
        assert!(html.contains(&format!(">{level}</option>")), "{level}");
    }
    assert!(html.contains("<option value=\"1\" selected>Inbox</option>"));
    assert!(html.contains("<option value=\"2\">Household</option>"));
    assert!(
        !html.contains(">Old</option>"),
        "an archived project is not offered"
    );
    assert!(html.contains("<option value=\"1\">home</option>"));
    assert_eq!(
        html.matches("name=\"rem_date\"").count(),
        1,
        "one empty slot"
    );
    assert!(html.contains(">Create task</button>"));
}

#[test]
fn a_task_is_created_from_the_form() {
    let fake = fake();
    fake.add_project(2, "Household", false);
    fake.add_tag(1, "home");
    fake.add_tag(2, "errands");
    let body = fields(&[
        ("title", "  Buy milk "),
        ("description", "Two litres"),
        ("due_date", "2026-10-23"),
        ("due_time", "16:00"),
        ("priority", "4"),
        ("project", "2"),
        ("tag", "1"),
        ("tag", "2"),
        ("rem_date", "2026-10-23"),
        ("rem_time", "09:00"),
        ("rem_before", ""),
        ("rem_date", ""),
        ("rem_time", ""),
        ("rem_before", "30"),
        ("rem_date", ""),
        ("rem_time", ""),
        ("rem_before", ""),
    ]);
    let answer = same(&fake, "/tasks/new", &body);
    assert_redirect(&answer, "/tasks?msg=task-saved");
    let form = fake.task_form(id(1)).expect("created");
    assert_eq!(form.title, "Buy milk");
    assert_eq!(form.description, "Two litres");
    assert_eq!(form.due_date.as_deref(), Some("2026-10-23"));
    assert_eq!(form.due_time.as_deref(), Some("16:00"));
    assert_eq!((form.priority, form.project), (4, 2));
    assert_eq!(form.tags, [1, 2]);
    let pending = |spec| ReminderRow {
        spec,
        state: ReminderStateRow::Pending,
        o: false,
    };
    assert_eq!(
        form.reminders,
        [
            pending(ReminderSpecRow::At(WhenRow {
                date: "2026-10-23".to_string(),
                time: Some("09:00".to_string()),
                zone: "Europe/Berlin".to_string(),
            })),
            pending(ReminderSpecRow::Before(30)),
        ]
    );
    let shown = get(&fake, "/tasks?msg=task-saved").text();
    assert!(shown.contains("The task was saved."));
}

/// 2 000 characters of English prose: words, spaces, commas and full stops.
fn prose(chars: usize) -> String {
    let text =
        "Call the dentist, then book the car for the service and ask about the winter tyres. ";
    text.chars().cycle().take(chars).collect()
}

#[test]
fn a_description_of_2000_characters_is_saved_not_refused_with_413() {
    let fake = fake();
    let text = prose(2_000);
    let body = fields(&[("title", "Long"), ("description", &text)]);
    // Percent-encoded it is more than the old 2 KiB limit and within 8 KiB.
    assert!(
        body.len() > 2 * 1024 && body.len() <= 8 * 1024,
        "{}",
        body.len()
    );
    let answer = same(&fake, "/tasks/new", &body);
    assert_redirect(&answer, "/tasks?msg=task-saved");
    assert_eq!(fake.task_form(id(1)).expect("created").description, text);
}

#[test]
fn a_refused_form_is_shown_again_as_typed_and_nothing_is_made() {
    let fake = fake();
    fake.add_tag(1, "home");
    let cases: [(&[(&str, &str)], &str); 11] = [
        (&[("title", "  ")], "the title is empty"),
        (&[("due_date", "2026-02-30")], "that date does not exist"),
        (&[("due_time", "10:00")], "a time of day needs a date"),
        (
            &[("due_date", "2026-10-23"), ("due_time", "25:00")],
            "that time of day does not exist",
        ),
        (&[("priority", "9")], "the priority is 0 to 5"),
        (&[("priority", "high")], "the priority is 0 to 5"),
        (&[("project", "9")], "that project does not exist"),
        (&[("project", "inbox")], "that project does not exist"),
        (&[("tag", "7")], "that tag does not exist"),
        (
            &[
                ("rem_date", "2026-10-23"),
                ("rem_time", ""),
                ("rem_before", ""),
            ],
            "that time of day does not exist",
        ),
        (
            &[
                ("rem_date", "2026-10-23"),
                ("rem_time", "09:00"),
                ("rem_before", "30"),
            ],
            "that time of day does not exist",
        ),
    ];
    for (extra, message) in cases {
        let typed = !extra.iter().any(|(name, _)| *name == "title");
        let mut extra = extra.to_vec();
        if typed {
            extra.push(("title", "Typed <b>title</b>"));
        }
        let answer = same(&fake, "/tasks/new", &fields(&extra));
        assert_eq!(answer.code, 400, "{message}");
        let html = answer.text();
        assert!(
            html.contains(&format!(
                "<p class=\"error\" role=\"alert\">Not saved: {message}"
            )),
            "{message}: {html}"
        );
        if typed {
            assert!(
                html.contains("value=\"Typed &lt;b&gt;title&lt;/b&gt;\""),
                "{message}"
            );
        }
    }
    assert!(fake.task_ids().is_empty());
}

#[test]
fn the_form_of_a_task_shows_its_values_its_source_and_its_stamp() {
    let fake = fake();
    fake.add_tag(1, "home");
    let memo = RecordingId::new(2).expect("memo");
    fake.add_task_from(
        TaskForm {
            description: "Two litres".to_string(),
            priority: 3,
            tags: vec![1],
            due_date: Some("2026-10-23".to_string()),
            due_time: Some("16:00".to_string()),
            reminders: vec![ReminderRow {
                spec: ReminderSpecRow::Before(15),
                state: ReminderStateRow::Pending,
                o: false,
            }],
            ..blank_task("Buy milk")
        },
        TaskSource::Memo(memo),
    );
    let answer = get(&fake, "/t/1");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    let stamp = stamp(&fake, 1);
    assert!(html.contains(&format!(
        "<form method=\"post\" action=\"/t/1\"><input type=\"hidden\" name=\"changed\" value=\"{stamp}\">"
    )));
    assert!(html.contains("value=\"Buy milk\""));
    assert!(html.contains(">Two litres</textarea>"));
    assert!(html.contains("name=\"due_date\" value=\"2026-10-23\""));
    assert!(html.contains("name=\"due_time\" value=\"16:00\""));
    assert!(html.contains("<option value=\"3\" selected>3 high</option>"));
    assert!(html.contains("<option value=\"1\" selected>home</option>"));
    assert!(html.contains("name=\"rem_before\" value=\"15\""));
    assert_eq!(
        html.matches("name=\"rem_date\"").count(),
        2,
        "one more slot"
    );
    assert!(
        html.contains("<a href=\"/r/2\">from memo 002</a>"),
        "{html}"
    );
    assert!(html.contains("href=\"/t/1/delete\""));
    assert!(
        !html.contains("name=\"repeat\""),
        "a task that is not in a series has no repeat"
    );
    assert!(html.contains(">Save</button>"));
}

#[test]
fn saving_with_the_stamp_the_form_showed_writes_the_task() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    let before = stamp(&fake, 1);
    let body = format!(
        "{}&changed={before}",
        fields(&[("title", "Buy oat milk"), ("priority", "2"), ("done", "1")])
    );
    let answer = same(&fake, "/t/1", &body);
    assert_redirect(&answer, "/t/1?msg=task-saved");
    let form = fake.task_form(id(1)).expect("task");
    assert_eq!(
        (form.title.as_str(), form.priority, form.done),
        ("Buy oat milk", 2, true)
    );
    assert!(stamp(&fake, 1) > before, "a stamp rises strictly");
}

#[test]
fn a_stale_stamp_shows_changed_since_with_the_current_values_and_saves_nothing() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    let seen = stamp(&fake, 1);
    fake.touch_task(id(1));
    let body = format!("{}&changed={seen}", fields(&[("title", "Mine")]));
    let answer = same(&fake, "/t/1", &body);
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("<h2>Changed since</h2>"));
    assert!(html.contains("Nothing was saved."));
    assert!(html.contains("value=\"Buy milk\""), "the current values");
    assert!(!html.contains("value=\"Mine\""));
    let now = stamp(&fake, 1);
    assert!(
        html.contains(&format!("name=\"changed\" value=\"{now}\"")),
        "the current stamp"
    );
    assert_eq!(fake.task_form(id(1)).expect("task").title, "Buy milk");
    // The form that came back saves.
    let retry = format!("{}&changed={now}", fields(&[("title", "Mine")]));
    assert_redirect(&same(&fake, "/t/1", &retry), "/t/1?msg=task-saved");
    assert_eq!(fake.task_form(id(1)).expect("task").title, "Mine");
}

#[test]
fn a_refused_save_keeps_the_stamp_the_form_had() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    let seen = stamp(&fake, 1);
    let body = format!(
        "{}&changed={seen}",
        fields(&[("title", ""), ("description", "typed")])
    );
    let answer = same(&fake, "/t/1", &body);
    assert_eq!(answer.code, 400);
    let html = answer.text();
    assert!(html.contains("Not saved: the title is empty."));
    assert!(html.contains(">typed</textarea>"));
    assert!(html.contains(&format!("name=\"changed\" value=\"{seen}\"")));
    assert_eq!(fake.task_form(id(1)).expect("task").title, "Buy milk");
}

#[test]
fn a_save_needs_its_stamp() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    for body in [
        fields(&[]),
        format!("{}&changed=", fields(&[])),
        format!("{}&changed=-1", fields(&[])),
        format!("{}&changed=1x", fields(&[])),
    ] {
        assert_eq!(same(&fake, "/t/1", &body).code, 400, "{body}");
    }
    assert_eq!(fake.task_writes(), 0);
}

#[test]
fn a_task_that_is_gone_sends_the_list() {
    let fake = fake();
    let body = format!("{}&changed=5", fields(&[]));
    assert_redirect(&same(&fake, "/t/9", &body), "/tasks?msg=task-gone");
    assert_redirect(
        &same(&fake, "/t/9/done", "changed=5&done=1"),
        "/tasks?msg=task-gone",
    );
    assert_redirect(
        &same(&fake, "/t/9/delete", "changed=5"),
        "/tasks?msg=task-gone",
    );
    assert_redirect(&get(&fake, "/t/9/delete"), "/tasks?msg=task-gone");
    assert_eq!(get(&fake, "/t/9").code, 404);
    let list = get(&fake, "/tasks?msg=task-gone").text();
    assert!(list.contains("That task is gone."));
}

#[test]
fn a_full_agenda_says_so_and_keeps_the_form() {
    let fake = fake();
    fake.set_tasks_full(true);
    let answer = same(&fake, "/tasks/new", &fields(&[("title", "Typed title")]));
    assert_eq!(answer.code, 503);
    let html = answer.text();
    assert!(
        html.contains(strings::AGENDA_FULL),
        "the full agenda is not the bare failure"
    );
    assert!(!html.contains(strings::NOT_TAKEN));
    assert!(html.contains("value=\"Typed title\""));
    assert!(fake.task_ids().is_empty());
}

// ---- done and delete --------------------------------------------------------------------------

#[test]
fn the_toggle_marks_done_and_reopens_and_goes_back_to_the_list_it_came_from() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    let back = "back=%2Ftasks%3Fpage%3D1%26show%3Dopen";
    let seen = stamp(&fake, 1);
    let done = same(&fake, "/t/1/done", &format!("changed={seen}&done=1&{back}"));
    assert_redirect(&done, "/tasks?page=1&show=open&msg=task-done");
    assert!(fake.task_form(id(1)).expect("task").done);
    let seen = stamp(&fake, 1);
    let open = same(&fake, "/t/1/done", &format!("changed={seen}&done=0"));
    assert_redirect(&open, "/tasks?msg=task-reopened");
    assert!(!fake.task_form(id(1)).expect("task").done);
}

#[test]
fn the_toggle_goes_only_where_the_page_would_send_it() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    for back in [
        "https%3A%2F%2Fevil.example%2F",
        "%2F%2Fevil.example",
        "%2Ftasksx",
        "%2Ftasks%0D%0ASet-Cookie%3A%20a%3Db",
        "%2Ftasks%3Fa%20b",
        "",
    ] {
        let seen = stamp(&fake, 1);
        let answer = same(
            &fake,
            "/t/1/done",
            &format!("changed={seen}&done=1&back={back}"),
        );
        let location = answer.header("location").expect("location").to_string();
        assert!(location.starts_with("/tasks?msg="), "{back}: {location}");
        assert!(!answer.head.contains("Set-Cookie"));
        fake.set_task_done(id(1), false, None);
    }
}

#[test]
fn a_toggle_needs_a_stamp_and_a_state_and_meets_a_change_since() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    for body in [
        "done=1",
        "changed=1",
        "changed=1&done=2",
        "changed=1&done=",
        "done=1&changed=x",
    ] {
        assert_eq!(same(&fake, "/t/1/done", body).code, 400, "{body}");
    }
    let seen = stamp(&fake, 1);
    fake.touch_task(id(1));
    let answer = same(&fake, "/t/1/done", &format!("changed={seen}&done=1"));
    assert_eq!(answer.code, 200);
    assert!(answer.text().contains("<h2>Changed since</h2>"));
    assert!(!fake.task_form(id(1)).expect("task").done);
}

#[test]
fn a_delete_asks_first_and_carries_the_stamp() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    let confirm = get(&fake, "/t/1/delete");
    assert_eq!(confirm.code, 200);
    let html = confirm.text();
    let seen = stamp(&fake, 1);
    assert!(html.contains("<p class=\"when\">Buy milk</p>"));
    assert!(html.contains("Delete this task? This cannot be undone."));
    assert!(html.contains(&format!(
        "action=\"/t/1/delete\"><input type=\"hidden\" name=\"changed\" value=\"{seen}\">"
    )));
    assert!(html.contains("<a class=\"button\" href=\"/t/1\">Cancel</a>"));
    assert_eq!(fake.task_ids().len(), 1, "the confirmation deletes nothing");
    let answer = same(&fake, "/t/1/delete", &format!("changed={seen}"));
    assert_redirect(&answer, "/tasks?msg=task-deleted");
    assert!(fake.task_ids().is_empty());
}

#[test]
fn a_delete_after_a_change_keeps_the_task_and_shows_it() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    let seen = stamp(&fake, 1);
    fake.touch_task(id(1));
    let answer = same(&fake, "/t/1/delete", &format!("changed={seen}"));
    assert_eq!(answer.code, 200);
    assert!(answer.text().contains("<h2>Changed since</h2>"));
    assert_eq!(fake.task_ids().len(), 1);
    assert_eq!(same(&fake, "/t/1/delete", "").code, 400);
}

// ---- the rules every post is behind ------------------------------------------------------------

#[test]
fn every_post_is_behind_the_cross_site_rule() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    let seen = stamp(&fake, 1);
    let posts = [
        ("/tasks/new".to_string(), fields(&[])),
        (
            "/t/1".to_string(),
            format!("{}&changed={seen}", fields(&[])),
        ),
        ("/t/1/done".to_string(), format!("changed={seen}&done=1")),
        ("/t/1/delete".to_string(), format!("changed={seen}")),
    ];
    for (target, body) in &posts {
        let answer = post(&fake, target, CROSS, body);
        assert_eq!(answer.code, 403, "{target}");
        let same_site = post(&fake, target, "Sec-Fetch-Site: same-site\r\n", body);
        assert_eq!(same_site.code, 403, "{target}");
        let other_origin = post(&fake, target, "Origin: http://evil.example\r\n", body);
        assert_eq!(other_origin.code, 403, "{target}");
    }
    assert_eq!(fake.task_writes(), 0, "nothing reached the device");
    assert_eq!(titles(&fake), ["Buy milk"]);
}

#[test]
fn each_path_names_the_methods_it_takes() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    let allow = |method: &str, target: &str| {
        let text =
            format!("{method} {target} HTTP/1.1\r\nHost: nota.local\r\nContent-Length: 0\r\n\r\n");
        let answer = request(&fake, &text);
        assert_eq!(answer.code, 405, "{method} {target}");
        answer.header("allow").map(str::to_string)
    };
    assert_eq!(allow("POST", "/tasks").as_deref(), Some("GET, HEAD"));
    assert_eq!(
        allow("DELETE", "/tasks/new").as_deref(),
        Some("GET, HEAD, POST")
    );
    assert_eq!(allow("PUT", "/t/1").as_deref(), Some("GET, HEAD, POST"));
    assert_eq!(allow("GET", "/t/1/done").as_deref(), Some("POST"));
    assert_eq!(
        allow("PUT", "/t/1/delete").as_deref(),
        Some("GET, HEAD, POST")
    );
}

#[test]
fn an_address_that_is_not_a_task_is_not_found() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    for target in [
        "/t/0",
        "/t/01",
        "/t/x",
        "/t/1/other",
        "/t/1/done/x",
        "/t/",
        "/t/1234567890",
    ] {
        assert_eq!(get(&fake, target).code, 404, "{target}");
    }
    assert_eq!(get(&fake, "/t/1").code, 200);
}

#[test]
fn text_of_a_task_is_escaped_on_every_page() {
    let fake = fake();
    fake.add_project(2, HOSTILE, false);
    fake.add_tag(1, HOSTILE);
    fake.add_task(TaskForm {
        description: HOSTILE.to_string(),
        project: 2,
        tags: vec![1],
        ..blank_task(HOSTILE)
    });
    let filter = format!(
        "/tasks?project={}&tag={}",
        percent_encode(HOSTILE),
        percent_encode(HOSTILE)
    );
    let seen = stamp(&fake, 1);
    let mut pages = vec![
        ("list", get(&fake, "/tasks").text()),
        ("filtered list", get(&fake, &filter).text()),
        ("form", get(&fake, "/t/1").text()),
        ("new form", get(&fake, "/tasks/new").text()),
        ("delete", get(&fake, "/t/1/delete").text()),
    ];
    let refused = same(
        &fake,
        "/tasks/new",
        &fields(&[("title", HOSTILE), ("priority", "9")]),
    );
    pages.push(("refused", refused.text()));
    fake.touch_task(id(1));
    let stale = same(&fake, "/t/1", &format!("{}&changed={seen}", fields(&[])));
    pages.push(("changed since", stale.text()));
    for (name, html) in pages {
        assert!(
            !html.contains("alert(1)</script>"),
            "{name} holds the hostile text raw"
        );
        assert!(!html.contains("<script>alert"), "{name}");
        assert!(html.contains(ESCAPED), "{name} does not show the text");
    }
}

#[test]
fn the_memo_detail_links_reach_the_task() {
    let fake = fake();
    fake.add_task(blank_task("Buy milk"));
    assert_eq!(get(&fake, "/t/1").code, 200);
    assert_eq!(get(&fake, "/t/2").code, 404);
}

// ---- a series ---------------------------------------------------------------------------------

fn dates(fake: &FakeBackend) -> Vec<String> {
    fake.task_ids()
        .into_iter()
        .filter_map(|task| fake.task_form(task))
        .filter_map(|form| form.due_date)
        .collect()
}

#[test]
fn a_series_is_made_from_the_rule_and_its_end() {
    let fake = fake();
    let weekly = fields(&[
        ("due_date", "2026-10-26"),
        ("repeat", "weeks"),
        ("every", "1"),
        ("weekday", "0"),
        ("weekday", "3"),
        ("until", "2026-11-12"),
    ]);
    assert_redirect(&same(&fake, "/tasks/new", &weekly), "/tasks?msg=task-saved");
    assert_eq!(
        dates(&fake),
        [
            "2026-10-26",
            "2026-10-29",
            "2026-11-02",
            "2026-11-05",
            "2026-11-09",
            "2026-11-12"
        ]
    );
    let days = fields(&[
        ("title", "Water"),
        ("due_date", "2026-10-22"),
        ("repeat", "days"),
        ("every", "2"),
        ("until", "2026-10-28"),
    ]);
    assert_redirect(&same(&fake, "/tasks/new", &days), "/tasks?msg=task-saved");
    assert_eq!(fake.task_ids().len(), 10);
    let monthly = fields(&[
        ("title", "Rent"),
        ("due_date", "2027-01-31"),
        ("repeat", "month"),
        ("month_day", "31"),
        ("until", "2027-04-30"),
    ]);
    assert_redirect(
        &same(&fake, "/tasks/new", &monthly),
        "/tasks?msg=task-saved",
    );
    let rent: Vec<String> = fake
        .task_ids()
        .into_iter()
        .filter_map(|task| fake.task_form(task))
        .filter(|form| form.title == "Rent")
        .filter_map(|form| form.due_date)
        .collect();
    assert_eq!(
        rent,
        ["2027-01-31", "2027-02-28", "2027-03-31", "2027-04-30"]
    );
}

#[test]
fn a_series_beyond_the_caps_is_refused_with_the_numbers() {
    let fake = fake();
    let many = fields(&[
        ("due_date", "2026-10-22"),
        ("repeat", "days"),
        ("until", "2027-06-01"),
    ]);
    let answer = same(&fake, "/tasks/new", &many);
    assert_eq!(answer.code, 400);
    let html = answer.text();
    assert!(
        html.contains("more than 100 tasks (the most is 100)"),
        "{html}"
    );
    assert!(html.contains("value=\"Buy milk\""));
    let far = fields(&[
        ("due_date", "2026-10-22"),
        ("repeat", "month"),
        ("month_day", "1"),
        ("until", "2029-01-01"),
    ]);
    let html = same(&fake, "/tasks/new", &far).text();
    assert!(
        html.contains("more than 2 years after its first task"),
        "{html}"
    );
    assert!(fake.task_ids().is_empty());
    assert_eq!(
        fake.task_writes(),
        0,
        "the page refused before asking the device"
    );
}

#[test]
fn a_series_form_that_cannot_work_is_refused_before_the_device_is_asked() {
    let fake = fake();
    let cases: [(&[(&str, &str)], &str); 8] = [
        (
            &[("repeat", "days"), ("until", "2026-11-01")],
            strings::SERIES_NEEDS_DATE,
        ),
        (
            &[("due_date", "2026-10-22"), ("repeat", "days")],
            strings::SERIES_NEEDS_END,
        ),
        (
            &[
                ("due_date", "2026-10-22"),
                ("repeat", "days"),
                ("until", "2026-02-30"),
            ],
            strings::SERIES_END_INVALID,
        ),
        (
            &[
                ("due_date", "2026-10-22"),
                ("repeat", "days"),
                ("until", "2026-10-01"),
            ],
            strings::SERIES_END_BEFORE,
        ),
        (
            &[
                ("due_date", "2026-10-22"),
                ("repeat", "days"),
                ("every", "0"),
                ("until", "2026-11-01"),
            ],
            strings::SERIES_NUMBER,
        ),
        (
            &[
                ("due_date", "2026-10-22"),
                ("repeat", "days"),
                ("every", "1000"),
                ("until", "2026-11-01"),
            ],
            strings::SERIES_NUMBER,
        ),
        (
            &[
                ("due_date", "2026-10-22"),
                ("repeat", "month"),
                ("month_day", "32"),
                ("until", "2026-12-01"),
            ],
            strings::SERIES_MONTH_DAY,
        ),
        (
            &[
                ("due_date", "2026-10-22"),
                ("repeat", "weeks"),
                ("weekday", "7"),
                ("until", "2026-12-01"),
            ],
            strings::SERIES_WEEKDAY,
        ),
    ];
    for (extra, message) in cases {
        let answer = same(&fake, "/tasks/new", &fields(extra));
        assert_eq!(answer.code, 400, "{message}");
        assert!(answer.text().contains(message), "{message}");
    }
    assert_eq!(fake.task_writes(), 0);
}

fn weekly_series(fake: &FakeBackend) {
    let body = fields(&[
        ("title", "Water"),
        ("due_date", "2026-10-22"),
        ("repeat", "days"),
        ("every", "7"),
        ("until", "2026-11-12"),
    ]);
    assert_redirect(&same(fake, "/tasks/new", &body), "/tasks?msg=task-saved");
}

#[test]
fn an_instance_shows_the_series_and_offers_to_save_it() {
    let fake = fake();
    weekly_series(&fake);
    fake.set_task_done(id(1), true, fake.now());
    let html = get(&fake, "/t/2").text();
    assert!(
        html.contains("Repeats every 7 days · until Thu 12 Nov · 3 open, 1 done"),
        "{html}"
    );
    assert!(html.contains("<option value=\"days\" selected>Every n days</option>"));
    assert!(html.contains("name=\"every\" value=\"7\""));
    assert!(html.contains("name=\"until\" value=\"2026-11-12\""));
    assert!(html.contains("name=\"scope\" value=\"task\">Save this task</button>"));
    assert!(html.contains("name=\"scope\" value=\"series\">Save the series</button>"));
    let list = get(&fake, "/tasks").text();
    assert!(list.contains("repeats"));
    let confirm = get(&fake, "/t/2/delete").text();
    assert!(confirm.contains("The other tasks of its series stay."));
}

#[test]
fn saving_the_series_changes_the_open_instances_and_ends_it_where_asked() {
    let fake = fake();
    weekly_series(&fake);
    fake.set_task_done(id(1), true, fake.now());
    let seen = stamp(&fake, 2);
    let body = format!(
        "{}&changed={seen}&scope=series",
        fields(&[
            ("title", "Water the plants"),
            ("due_date", "2026-10-29"),
            ("repeat", "days"),
            ("every", "7"),
            ("until", "2026-11-05"),
        ])
    );
    assert_redirect(&same(&fake, "/t/2", &body), "/t/2?msg=task-saved");
    assert_eq!(
        titles(&fake),
        ["Water", "Water the plants", "Water the plants"]
    );
    assert_eq!(dates(&fake), ["2026-10-22", "2026-10-29", "2026-11-05"]);
    assert!(
        fake.task_form(id(1)).expect("done one").done,
        "a done instance stays"
    );
}

#[test]
fn saving_one_instance_leaves_the_others() {
    let fake = fake();
    weekly_series(&fake);
    let seen = stamp(&fake, 2);
    let body = format!(
        "{}&changed={seen}&scope=task",
        fields(&[
            ("title", "Water once"),
            ("due_date", "2026-10-30"),
            ("repeat", "days"),
            ("until", "2026-11-12")
        ])
    );
    assert_redirect(&same(&fake, "/t/2", &body), "/t/2?msg=task-saved");
    assert_eq!(titles(&fake), ["Water", "Water once", "Water", "Water"]);
}

#[test]
fn the_series_scope_needs_a_series_a_rule_and_the_caps() {
    let fake = fake();
    fake.add_task(blank_task("Single"));
    let seen = stamp(&fake, 1);
    let body = format!("{}&changed={seen}&scope=series", fields(&[]));
    assert_eq!(
        same(&fake, "/t/1", &body).code,
        400,
        "not an instance of a series"
    );
    weekly_series(&fake);
    let seen = stamp(&fake, 3);
    let none = format!(
        "{}&changed={seen}&scope=series",
        fields(&[("repeat", "none")])
    );
    let answer = same(&fake, "/t/3", &none);
    assert_eq!(answer.code, 400);
    assert!(answer.text().contains(strings::SERIES_KEEP_RULE));
    let many = format!(
        "{}&changed={seen}&scope=series",
        fields(&[("repeat", "days"), ("every", "1"), ("until", "2027-10-01")])
    );
    let answer = same(&fake, "/t/3", &many);
    assert_eq!(answer.code, 400);
    assert!(answer.text().contains("more than 100 tasks"));
    assert_eq!(fake.task_ids().len(), 5, "nothing changed");
}

#[test]
fn a_series_save_after_a_change_is_refused_like_any_other() {
    let fake = fake();
    weekly_series(&fake);
    let seen = stamp(&fake, 2);
    fake.touch_task(id(2));
    let body = format!(
        "{}&changed={seen}&scope=series",
        fields(&[
            ("title", "Mine"),
            ("repeat", "days"),
            ("every", "7"),
            ("until", "2026-11-12")
        ])
    );
    let answer = same(&fake, "/t/2", &body);
    assert_eq!(answer.code, 200);
    assert!(answer.text().contains("<h2>Changed since</h2>"));
    assert_eq!(titles(&fake), ["Water", "Water", "Water", "Water"]);
}

// --- the edit card ------------------------------------------------------

/// The part of the page from the card's wrapper on.
fn card_of(html: &str) -> &str {
    let at = html.find("<div class=\"cardwrap\"").expect("the card");
    &html[at..]
}

#[test]
fn a_task_opens_in_a_card_over_the_list() {
    let fake = fake();
    let task = fake.add_task(dated("Dentist", "2026-10-22"));
    let n = task.get();
    let answer = get(&fake, &format!("/tasks?page=1&edit={n}"));
    assert_eq!(answer.code, 200);
    let html = answer.text();
    let list = html.find("<ol class=\"rows\">").expect("the list");
    let card = html.find("<div class=\"cardwrap\"").expect("the card");
    assert!(list < card && card < html.find("</main>").expect("main"));
    // The row itself links to its card, the list's page and filter kept.
    assert!(html.contains(&format!(
        "<a href=\"/tasks?page=1&amp;edit={n}\">Dentist</a>"
    )));
    let card = card_of(&html);
    assert!(card.contains("<dialog class=\"editcard\" open aria-label=\"Edit entry\">"));
    assert!(card.contains(&format!("<form method=\"post\" action=\"/t/{n}\">")));
    assert!(card.contains("name=\"changed\" value=\""));
    assert!(card.contains("name=\"title\" value=\"Dentist\""));
    assert!(card.contains("data-close=\"/tasks?page=1\""));
    assert!(card.contains("<a class=\"backdrop\" href=\"/tasks?page=1\""));
    assert!(card.contains("href=\"/tasks?page=1\" data-close-card>Close</a>"));
    assert!(!card.contains("<script"));
    assert!(!get(&fake, "/tasks").text().contains("<dialog"));
}

#[test]
fn the_card_closes_to_the_same_page_and_filter() {
    let fake = fake();
    let task = fake.add_task(dated("Dentist", "2026-10-22"));
    let n = task.get();
    let html = get(&fake, &format!("/tasks?page=1&show=open&edit={n}")).text();
    assert!(card_of(&html).contains("data-close=\"/tasks?page=1&amp;show=open\""));
    // A card from another page of the site opens over the default list.
    let html = get(&fake, &format!("/tasks?edit={n}")).text();
    assert!(card_of(&html).contains("data-close=\"/tasks?page=1\""));
}

#[test]
fn a_card_for_a_task_that_is_gone_is_a_notice() {
    let fake = fake();
    let answer = get(&fake, "/tasks?edit=99");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("That task is gone."));
    assert!(!html.contains("<dialog"));
}

#[test]
fn an_edit_that_is_not_a_task_number_is_a_bad_request() {
    let fake = fake();
    for bad in ["abc", "0", "01", "-1", "1x", "", "99999999999"] {
        assert_eq!(
            get(&fake, &format!("/tasks?edit={bad}")).code,
            400,
            "{bad:?}"
        );
    }
}

#[test]
fn the_task_card_escapes_what_the_task_holds() {
    let fake = fake();
    let task = fake.add_task(TaskForm {
        description: HOSTILE.to_string(),
        ..blank_task(HOSTILE)
    });
    let html = get(&fake, &format!("/tasks?edit={}", task.get())).text();
    assert!(!html.contains(HOSTILE), "{html}");
    assert!(card_of(&html).contains(ESCAPED));
}

// --- the external reference ---------------------------------------------

#[test]
fn the_task_card_shows_the_reference_read_only_and_only_when_there_is_one() {
    let fake = fake();
    let with = fake.add_task(blank_task("Call Anna"));
    let without = fake.add_task(blank_task("Water"));
    fake.set_task_reference(with, "vk:42");
    let html = get(&fake, &format!("/tasks?edit={}", with.get())).text();
    let card = card_of(&html);
    assert!(card.contains("<p class=\"meta\">Ref vk:42</p>"), "{card}");
    assert!(!card.contains("name=\"ref\""), "never a field");
    assert!(!card.contains("name=\"reference\""), "never a field");
    // the page that opens without a card, and a task without a reference, show none
    let plain = get(&fake, &format!("/tasks?edit={}", without.get())).text();
    assert!(!card_of(&plain).contains("Ref "), "{plain}");
    // the form page of the task shows it too
    let page = get(&fake, &format!("/t/{}", with.get())).text();
    assert!(page.contains("<p class=\"meta\">Ref vk:42</p>"));
}

#[test]
fn the_reference_is_escaped() {
    let fake = fake();
    let task = fake.add_task(blank_task("Call Anna"));
    fake.set_task_reference(task, HOSTILE);
    let html = get(&fake, &format!("/tasks?edit={}", task.get())).text();
    assert!(!html.contains(HOSTILE), "{html}");
    assert!(card_of(&html).contains(&format!("Ref {ESCAPED}")));
}
