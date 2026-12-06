// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The device API's reads: the records equal the events' by the published schemas, escaping of
//! hostile words, the paging, the filters, the 405 rule, the visitor count and the token over real
//! sockets.

use std::io::Write;

use nota_core::outlet::wire::json::{from_slice, json, to_value, Value};

use nota_core::agenda::model::{Agenda, ProjectId, Source};
use nota_core::battery::BatteryReading;
use nota_core::outlet::state::Note;
use nota_core::outlet::wire::{EventRecord, QuestionRecord, TaskRecord};
use nota_core::params::P_API_PAGE;
use nota_core::stats::LastTimes;
use nota_core::transcribe::answer::Problem;

use super::super::test_http::{dechunk, get, request, Answer};
use crate::backend::WebBackend;
use crate::device::tests::{add_task, ts, when, world, NOW};
use crate::fake::{FakeBackend, FAKE_PASS, FAKE_SSID};
use crate::service::tests::{answer, connect, header, run};

mod memos;
pub(in crate::routes) mod schema;

fn fake_with(agenda: Agenda) -> FakeBackend {
    let fake = FakeBackend::new(3);
    fake.set_api_agenda(Some(agenda), Some(ts(NOW)));
    fake
}

fn busy() -> FakeBackend {
    fake_with(world().agenda)
}

fn json_body(a: &Answer) -> Value {
    let bytes = if a.header("transfer-encoding") == Some("chunked") {
        dechunk(&a.body)
    } else {
        a.body.clone()
    };
    assert!(
        bytes.iter().all(|&b| b >= 0x20),
        "a raw control character in the JSON"
    );
    from_slice(&bytes).expect("the body is JSON")
}

fn read(fake: &FakeBackend, target: &str) -> Value {
    let a = get(fake, target);
    assert_eq!(a.code, 200, "{target}: {}", a.text());
    assert_eq!(a.header("content-type"), Some("application/json"));
    assert_eq!(a.header("cache-control"), Some("no-store"));
    json_body(&a)
}

fn titles(list: &Value, key: &str) -> Vec<String> {
    list[key]
        .as_array()
        .expect("an array")
        .iter()
        .map(|item| item["title"].as_str().expect("a title").to_string())
        .collect()
}

// --- the records ------------------------------------------------------------------------------

#[test]
fn tasks_events_and_questions_are_the_events_records_by_the_published_schemas() {
    let w = world();
    let fake = busy();
    let (task_schema, event_schema, question_schema) = (
        schema::load("task.json"),
        schema::load("calendar_event.json"),
        schema::load("question.json"),
    );

    let tasks = read(&fake, "/api/v1/tasks?state=all");
    assert_eq!(tasks["format"], 1);
    assert_eq!(tasks["next"], Value::Null);
    let wanted: Vec<Value> = w
        .agenda
        .tasks()
        .map(|t| to_value(TaskRecord::of(&w.agenda, t)).unwrap())
        .collect();
    assert_eq!(tasks["tasks"].as_array().unwrap(), &wanted);
    assert_eq!(wanted.len(), 4);
    for record in &wanted {
        schema::assert_valid("task", &task_schema, record);
    }

    let events = read(&fake, "/api/v1/events");
    let wanted: Vec<Value> = w
        .agenda
        .events()
        .map(|e| to_value(EventRecord::of(&w.agenda, e)).unwrap())
        .collect();
    assert_eq!(events["events"].as_array().unwrap(), &wanted);
    assert_eq!(wanted.len(), 1);
    schema::assert_valid("event", &event_schema, &wanted[0]);

    let questions = read(&fake, "/api/v1/questions");
    let wanted: Vec<Value> = w
        .agenda
        .questions()
        .map(|q| to_value(QuestionRecord::of(&w.agenda, q)).unwrap())
        .collect();
    assert_eq!(questions["questions"].as_array().unwrap(), &wanted);
    assert_eq!(questions["next"], Value::Null);
    assert_eq!(wanted.len(), 1);
    schema::assert_valid("question", &question_schema, &wanted[0]);
}

#[test]
fn projects_and_tags_carry_names_and_counts_and_no_ids() {
    let fake = busy();
    let projects = read(&fake, "/api/v1/projects");
    assert_eq!(projects["format"], 1);
    let names: Vec<&str> = projects["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Inbox", "Kitchen", "Garden"]);
    assert_eq!(
        projects["projects"][1],
        json!({"name": "Kitchen", "description": "Remodel", "archived": false, "aliases": [],
               "open": 3, "done": 0, "memos": 1})
    );
    let tags = read(&fake, "/api/v1/tags");
    assert_eq!(
        tags["tags"],
        json!([{"name": "Home", "tasks": 0, "memos": 1}, {"name": "Work", "tasks": 1, "memos": 2}])
    );
}

#[test]
fn a_projects_other_names_are_listed() {
    let mut agenda = world().agenda;
    let kitchen = agenda.project_by_key("kitchen").expect("Kitchen");
    agenda
        .set_aliases(kitchen, &["Galley", "Cooking"])
        .expect("aliases");
    let projects = read(&fake_with(agenda), "/api/v1/projects");
    assert_eq!(projects["projects"][1]["name"], "Kitchen");
    assert_eq!(
        projects["projects"][1]["aliases"],
        json!(["Galley", "Cooking"])
    );
    assert_eq!(projects["projects"][2]["aliases"], json!([]));
}

/// A sub-project names its parent, the key is absent otherwise.
#[test]
fn a_sub_project_names_its_parent_and_the_key_is_absent_otherwise() {
    let mut agenda = world().agenda;
    let kitchen = agenda.project_by_key("kitchen").expect("Kitchen");
    let garden = agenda.project_by_key("garden").expect("Garden");
    agenda.set_parent(garden, Some(kitchen)).expect("one level");
    let projects = read(&fake_with(agenda), "/api/v1/projects");
    assert_eq!(projects["projects"][2]["name"], "Garden");
    assert_eq!(projects["projects"][2]["parent"], "Kitchen");
    for top in [0, 1] {
        let one = projects["projects"][top].as_object().unwrap();
        assert!(!one.contains_key("parent"), "{one:?}");
    }
}

// --- tasks: state, filters, paging ------------------------------------------------------------

#[test]
fn tasks_are_open_by_default_and_state_picks_done_or_all() {
    let mut w = world();
    w.agenda
        .task_mut(nota_core::agenda::model::TaskId::new(2).unwrap())
        .unwrap()
        .done = true;
    let fake = fake_with(w.agenda);
    assert_eq!(
        titles(&read(&fake, "/api/v1/tasks"), "tasks"),
        ["Order tiles", "Plan beds", "Buy paint"]
    );
    assert_eq!(
        titles(&read(&fake, "/api/v1/tasks?state=open"), "tasks"),
        ["Order tiles", "Plan beds", "Buy paint"]
    );
    assert_eq!(
        titles(&read(&fake, "/api/v1/tasks?state=done"), "tasks"),
        ["Call plumber"]
    );
    assert_eq!(
        titles(&read(&fake, "/api/v1/tasks?state=all"), "tasks"),
        ["Order tiles", "Call plumber", "Plan beds", "Buy paint"]
    );
}

#[test]
fn the_filters_match_a_project_and_a_tag_by_key_and_combine() {
    let fake = busy();
    let by = |query: &str| titles(&read(&fake, &format!("/api/v1/tasks?{query}")), "tasks");
    assert_eq!(
        by("project=kitchen"),
        ["Order tiles", "Call plumber", "Buy paint"]
    );
    assert_eq!(by("project=%20KITCHEN%20"), by("project=kitchen"));
    assert_eq!(by("project=Garden"), ["Plan beds"]);
    assert_eq!(by("tag=work"), ["Order tiles"]);
    assert_eq!(by("project=kitchen&tag=WORK"), ["Order tiles"]);
    assert!(by("project=garden&tag=work").is_empty());
    assert!(by("project=nothing").is_empty());
    assert_eq!(by("project=&tag="), by(""), "an empty filter is no filter");
}

fn crowded(count: usize) -> FakeBackend {
    let mut a = Agenda::new();
    for n in 1..=count {
        add_task(
            &mut a,
            &format!("Task {n}"),
            ProjectId::INBOX,
            None,
            Source::Page,
        );
    }
    fake_with(a)
}

#[test]
fn a_list_comes_in_pages_of_p_api_page_in_the_order_of_the_numbers() {
    let fake = crowded(P_API_PAGE * 2 + 20);
    let first = read(&fake, "/api/v1/tasks");
    assert_eq!(first["tasks"].as_array().unwrap().len(), P_API_PAGE);
    assert_eq!(first["next"], 2);
    assert_eq!(titles(&first, "tasks")[0], "Task 1");
    let second = read(&fake, "/api/v1/tasks?page=2");
    assert_eq!(
        titles(&second, "tasks")[0],
        format!("Task {}", P_API_PAGE + 1)
    );
    assert_eq!(second["next"], 3);
    let last = read(&fake, "/api/v1/tasks?page=3");
    assert_eq!(last["tasks"].as_array().unwrap().len(), 20);
    assert_eq!(last["next"], Value::Null);
    let past = read(&fake, "/api/v1/tasks?page=4");
    assert_eq!(past["tasks"], json!([]));
    assert_eq!(past["next"], Value::Null);

    let mut seen: Vec<String> = Vec::new();
    for page in 1..=3 {
        seen.extend(titles(
            &read(&fake, &format!("/api/v1/tasks?page={page}")),
            "tasks",
        ));
    }
    let wanted: Vec<String> = (1..=P_API_PAGE * 2 + 20)
        .map(|n| format!("Task {n}"))
        .collect();
    assert_eq!(seen, wanted, "every task once");
}

#[test]
fn exactly_one_page_has_no_next() {
    let fake = crowded(P_API_PAGE);
    let only = read(&fake, "/api/v1/tasks");
    assert_eq!(only["tasks"].as_array().unwrap().len(), P_API_PAGE);
    assert_eq!(only["next"], Value::Null);
}

// --- events -----------------------------------------------------------------------------------

#[test]
fn events_are_picked_by_their_days_and_undated_ones_come_last() {
    let mut w = world();
    let early = w.agenda.add_text("Early").unwrap();
    let start = when(&mut w.agenda, "2026-10-20", None);
    w.agenda
        .add_event(|id| {
            let mut e = nota_core::agenda::model::Event::new(id, early, Source::Page, ts(1_000));
            e.start = Some(start);
            e
        })
        .unwrap();
    let loose = w.agenda.add_text("Loose").unwrap();
    w.agenda
        .add_event(|id| nota_core::agenda::model::Event::new(id, loose, Source::Page, ts(1_000)))
        .unwrap();
    let fake = fake_with(w.agenda);
    let by = |query: &str| titles(&read(&fake, &format!("/api/v1/events?{query}")), "events");
    assert_eq!(by(""), ["Early", "Dinner", "Loose"]);
    assert_eq!(by("from=2026-10-28&to=2026-10-28"), ["Dinner"]);
    assert_eq!(by("from=2026-10-21"), ["Dinner"]);
    assert_eq!(by("to=2026-10-27"), ["Early"]);
    assert_eq!(by("from=2026-10-20&to=2026-10-28"), ["Early", "Dinner"]);
    assert!(by("from=2026-10-29").is_empty());
    assert!(by("from=2026-10-28&to=2026-10-20").is_empty());
}

// --- words ------------------------------------------------------------------------------------

const HOSTILE: &[&str] = &[
    "</script><img src=x onerror=alert(1)>",
    "quote \" and back\\slash",
    "line\nbreak\ttab\u{7}bell",
    "end\u{2028}of\u{2029}line",
    "{\"format\":2,\"next\":9}",
    "emoji 🎤 and ünïcode",
];

#[test]
fn hostile_words_stay_inside_their_strings_and_come_back_whole() {
    let mut a = Agenda::new();
    for title in HOSTILE {
        add_task(&mut a, title, ProjectId::INBOX, None, Source::Page);
    }
    let project = a.add_project("</b>\"project\"\n", "d\\e", ts(10)).unwrap();
    a.add_tag("<tag>&\"", ts(10)).unwrap();
    add_task(&mut a, "In it", project, None, Source::Page);
    let fake = fake_with(a);
    let tasks = read(&fake, "/api/v1/tasks");
    assert_eq!(tasks["format"], 1);
    assert_eq!(tasks["next"], Value::Null);
    assert_eq!(titles(&tasks, "tasks")[..HOSTILE.len()], *HOSTILE);
    assert_eq!(
        read(&fake, "/api/v1/projects")["projects"][1]["name"],
        "</b>\"project\"\n"
    );
    assert_eq!(read(&fake, "/api/v1/tags")["tags"][0]["name"], "<tag>&\"");
    assert_eq!(
        titles(
            &read(&fake, "/api/v1/tasks?project=%3C%2Fb%3E%22project%22"),
            "tasks"
        ),
        ["In it"],
        "the key of a name ignores its punctuation and case"
    );
}

// --- status -----------------------------------------------------------------------------------

#[test]
fn the_status_holds_the_battery_the_card_the_states_and_the_four_times() {
    let fake = FakeBackend::new(7);
    fake.set_battery(BatteryReading::new(3_900, 71).unwrap());
    fake.set_clock_state(Some(ts(NOW)));
    fake.set_last_times(LastTimes {
        clock: Some(ts(NOW - 10)),
        tx: Some(ts(NOW - 20)),
        delivery: Some(ts(NOW - 30)),
        pull: None,
    });
    fake.set_outbox(4, Note::Gap(Some(3)));
    fake.set_tx_problem(Some(Problem::NoCredit));
    let s = read(&fake, "/api/v1/status");
    assert_eq!(s["format"], 1);
    assert_eq!(s["battery"], json!({"percent": 71, "millivolts": 3_900}));
    assert_eq!(s["storage"]["memos"], 7);
    assert!(s["storage"]["free"].as_u64().unwrap() < s["storage"]["total"].as_u64().unwrap());
    assert_eq!(s["time"], "2026-10-27T12:00:00Z");
    assert_eq!(
        s["sync"],
        json!({"clock": "2026-10-27T11:59:50Z", "transcription": "2026-10-27T11:59:40Z",
               "delivery": "2026-10-27T11:59:30Z", "pull": null})
    );
    assert_eq!(s["outlet"]["on"], false);
    assert_eq!(s["outlet"]["state"], "off");
    assert_eq!(s["transcription"]["problem"], "no_credit");
    assert_eq!(s["questions"], 0);
}

#[test]
fn the_status_names_the_outlets_state_its_gap_and_its_problem_and_has_no_secret() {
    use nota_core::outlet::answer::{Class, Problem as Outlet};
    use nota_core::outlet::settings::OutletForm;
    use nota_core::settings::SettingsChange;
    let fake = FakeBackend::new(0);
    fake.set_card(false);
    fake.set_battery(BatteryReading::none());
    fake.change(SettingsChange::Outlet(OutletForm {
        on: true,
        ..OutletForm::DEFAULT
    }));
    fake.set_outbox(2, Note::Gap(None));
    let s = read(&fake, "/api/v1/status");
    assert_eq!(s["battery"], Value::Null);
    assert_eq!(s["storage"], Value::Null);
    assert_eq!(s["outlet"]["state"], "waiting");
    assert_eq!(s["outlet"]["waiting"], 2);
    assert_eq!(s["outlet"]["gap"], json!({"dropped": null}));
    fake.set_outbox(0, Note::Problem(Outlet::Token));
    assert_eq!(read(&fake, "/api/v1/status")["outlet"]["problem"], "token");
    fake.set_outbox(
        0,
        Note::Last {
            at: ts(NOW),
            class: Class::Delivered,
        },
    );
    assert_eq!(
        read(&fake, "/api/v1/status")["outlet"]["last"],
        json!({"at": "2026-10-27T12:00:00Z", "result": "delivered"})
    );
    let all = get(&fake, "/api/v1/status").text();
    for secret in [FAKE_SSID, FAKE_PASS] {
        assert!(!all.contains(secret), "{secret} is not in the status");
    }
}

// --- refusals ---------------------------------------------------------------------------------

#[test]
fn a_query_that_does_not_parse_is_400_and_says_so_in_json() {
    let fake = busy();
    for target in [
        "/api/v1/tasks?page=0",
        "/api/v1/tasks?page=x",
        "/api/v1/tasks?page=",
        "/api/v1/tasks?page=-1",
        "/api/v1/tasks?state=finished",
        "/api/v1/tasks?project=a%00b",
        "/api/v1/events?from=2026-13-01",
        "/api/v1/events?to=26-10-27",
        "/api/v1/events?from=2026-10-27T10:00",
        "/api/v1/events?page=0",
    ] {
        let a = get(&fake, target);
        assert_eq!(a.code, 400, "{target}");
        assert_eq!(a.text(), r#"{"error":"bad_request"}"#);
        assert_eq!(a.header("content-type"), Some("application/json"));
    }
}

#[test]
fn an_agenda_that_is_not_in_memory_is_503_never_an_empty_list() {
    let fake = FakeBackend::new(1);
    for target in [
        "tasks",
        "events",
        "questions",
        "projects",
        "tags",
        "export",
        "memos",
    ] {
        let a = get(&fake, &format!("/api/v1/{target}"));
        assert_eq!(a.code, 503, "{target}");
        assert_eq!(a.text(), r#"{"error":"unavailable"}"#);
    }
    assert_eq!(
        get(&fake, "/api/v1/status").code,
        200,
        "the status needs no agenda"
    );
}

#[test]
fn every_method_but_get_is_405_with_allow_and_the_body_is_never_read() {
    let fake = busy();
    for method in ["POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"] {
        let a = request(
            &fake,
            &format!(
                "{method} /api/v1/status HTTP/1.1\r\nHost: nota.local\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{{\"done\":1}}\n"
            ),
        );
        assert_eq!(a.code, 405, "{method}");
        assert_eq!(a.header("allow"), Some("GET"), "{method}");
        assert_eq!(a.text(), r#"{"error":"method_not_allowed"}"#);
    }
    // A form body of the wrong kind would be 415 if the route looked at it.
    let posted = request(
        &fake,
        "POST /api/v1/status HTTP/1.1\r\nHost: nota.local\r\nContent-Type: image/png\r\nContent-Length: 3\r\n\r\nabc",
    );
    assert_eq!(posted.code, 405);
    assert_eq!(fake.edit_count(), 0, "nothing changed");
}

#[test]
fn a_read_token_that_writes_is_403_before_its_body_is_looked_at() {
    let fake = busy();
    for method in ["POST", "PUT", "PATCH", "DELETE", "OPTIONS"] {
        for target in [
            "/api/v1/tasks",
            "/api/v1/tasks/1",
            "/api/v1/projects",
            "/api/v1/memos/1/delete",
        ] {
            let a = request(
                &fake,
                &format!(
                    "{method} {target} HTTP/1.1\r\nHost: nota.local\r\nContent-Type: image/png\r\nContent-Length: 3\r\n\r\nabc"
                ),
            );
            assert_eq!(a.code, 403, "{method} {target}");
            assert_eq!(a.text(), r#"{"error":"forbidden"}"#);
        }
    }
    assert_eq!(fake.edit_count(), 0, "nothing changed");
}

#[test]
fn the_other_paths_are_404_in_json_whatever_the_method() {
    let fake = busy();
    for target in [
        "/api",
        "/api/",
        "/api/v1",
        "/api/v1/",
        "/api/v2/tasks",
        "/api/v1/tasks/",
        "/api/v1/tasks/x",
        "/api/v1/nothing",
        "/api/v1/memos/",
        "/api/v1/memos/1/",
        "/api/v1/memos/1/audio/x",
    ] {
        for method in ["GET", "POST"] {
            let a = request(
                &fake,
                &format!("{method} {target} HTTP/1.1\r\nHost: nota.local\r\n\r\n"),
            );
            assert_eq!(a.code, 404, "{method} {target}");
            assert_eq!(a.text(), r#"{"error":"not_found"}"#);
        }
    }
}

#[test]
fn the_pages_are_untouched_by_the_api() {
    let fake = busy();
    assert_eq!(get(&fake, "/tasks").code, 200);
    assert_eq!(get(&fake, "/status").code, 200);
    assert_eq!(get(&fake, "/apiary").code, 404);
    let unknown = get(&fake, "/apiary");
    assert_eq!(
        unknown.header("content-type"),
        Some("text/html; charset=utf-8")
    );
}

// --- through the service ----------------------------------------------------------------------

fn send(running: &crate::service::tests::Running, text: &str) -> (u16, String, Vec<u8>) {
    let mut stream = connect(running.addr(), text.as_bytes());
    stream.flush().expect("flushed");
    answer(stream)
}

#[test]
fn a_token_reads_the_list_in_chunks_and_every_request_counts_as_a_visitor() {
    let fake = busy();
    fake.set_password("correct horse battery").unwrap();
    let token = fake.add_token("laptop").unwrap();
    let running = run(fake, |service| service);
    let host = running.host();
    running.activity.take_requests();

    let (code, head, body) = send(
        &running,
        &format!("GET /api/v1/tasks?state=all HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\r\n"),
    );
    assert_eq!(code, 200, "{head}");
    assert_eq!(header(&head, "transfer-encoding"), Some("chunked"));
    assert_eq!(header(&head, "content-length"), None);
    let list: Value = from_slice(&dechunk(&body)).expect("JSON");
    assert_eq!(list["tasks"].as_array().unwrap().len(), 4);
    assert_eq!(running.activity.take_requests(), 1);

    let (code, _, body) = send(
        &running,
        &format!("GET /api/v1/tasks HTTP/1.1\r\nHost: {host}\r\n\r\n"),
    );
    assert_eq!(code, 401, "no token, no list");
    assert_eq!(body, br#"{"error":"unauthorised"}"#);
    assert_eq!(
        running.activity.take_requests(),
        1,
        "a refused request counts too"
    );

    let (code, head, _) = send(
        &running,
        &format!("POST /api/v1/status HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\n\r\n"),
    );
    assert_eq!(code, 405);
    assert_eq!(header(&head, "allow"), Some("GET"));
    assert_eq!(running.activity.take_requests(), 1);
}

#[test]
fn a_full_page_reaches_the_client_whole_through_a_64_byte_buffer() {
    let fake = crowded(P_API_PAGE + 5);
    fake.set_password("correct horse battery").unwrap();
    let token = fake.add_token("laptop").unwrap();
    let running = run(fake, |service| {
        service.with_chunks(|| Some(Box::new(vec![0u8; 64])))
    });
    let host = running.host();
    let (code, _, body) = send(
        &running,
        &format!(
            "GET /api/v1/tasks HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\r\n"
        ),
    );
    assert_eq!(code, 200);
    let list: Value = from_slice(&dechunk(&body)).expect("JSON");
    assert_eq!(list["tasks"].as_array().unwrap().len(), P_API_PAGE);
    assert_eq!(list["next"], 2);
}
