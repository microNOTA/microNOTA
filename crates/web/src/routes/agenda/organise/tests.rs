// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use nota_core::agenda::model::{ChangeKind, EventId, QuestionId, TaskId};
use nota_core::date::{CivilDate, Clock};
use nota_core::organise::answer::OrgReason;
use nota_core::organise::queue::OrgState;
use nota_core::time::UnixSecs;
use nota_core::transcribe::answer::{Class, Problem};
use nota_core::transcribe::state::MemoState;

use super::*;
use crate::backend::{
    ChangeLine, ChangeValue, Linked, MemoResult, NextReminder, OrgDone, OrgFailure,
    OrgFailureClass, QuestionLine, Transcript,
};
use crate::fake::FakeBackend;
use crate::pages::strings;
use crate::routes::test_http::{get, post, request, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
const KEY: &str = "sk-test-SECRETKEY-123";
/// Hostile generated text: every place the page shows some must escape it.
const HOSTILE: &str = "<script>alert(1)</script>";

/// A switch of the fake that makes organising impossible.
type Switch = fn(&FakeBackend);

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("id")
}

fn change_id(n: u32) -> ChangeId {
    ChangeId::new(n).expect("change id")
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

/// Ten memos, ORGANISE and TRANSCRIBE on, a key; every memo is transcribed.
fn ready() -> FakeBackend {
    let fake = FakeBackend::new(10);
    fake.set_transcribe_on(true);
    fake.set_key(Some(KEY));
    for n in 1..=10 {
        fake.set_transcript(
            id(n),
            Transcript {
                text: "Words.".to_string(),
                at: None,
                model: String::new(),
            },
        );
    }
    fake
}

fn change(n: u32, title: &str) -> ChangeLine {
    ChangeLine {
        id: change_id(n),
        kind: ChangeKind::Done,
        title: title.to_string(),
        phrase: "the milk one".to_string(),
        before: ChangeValue::Done(false),
        after: ChangeValue::Done(true),
        at: UnixSecs::new(1_792_000_000),
        undone: false,
        more: 0,
    }
}

/// A full result for memo 7.
fn result() -> MemoResult {
    let mut result = MemoResult::titled("Groceries and a call");
    result.summary = vec!["Buy milk".to_string(), "Call Anna at five".to_string()];
    result.tags = vec!["home".to_string(), "Küche Umbau".to_string()];
    result.people = vec!["Anna".to_string()];
    result.projects = vec!["Household".to_string()];
    result.tasks = vec![Linked {
        id: TaskId::new(5).expect("task"),
        title: "Buy milk".to_string(),
    }];
    result.events = vec![Linked {
        id: EventId::new(9).expect("event"),
        title: "Call Anna".to_string(),
    }];
    result.changes = vec![change(3, "Buy bread")];
    result.questions = vec![
        QuestionLine {
            id: QuestionId::new(4).expect("question"),
            text: "Which dentist?".to_string(),
            day: None,
        },
        QuestionLine {
            id: QuestionId::new(6).expect("question"),
            text: String::new(),
            day: None,
        },
    ];
    result.notes = vec!["One task was cut".to_string()];
    result.model = "gpt-5-mini".to_string();
    result.at = Some(UnixSecs::new(1_792_000_000));
    result
}

/// The `Allow` header of a 405 for `method` on `target`.
fn allowed(fake: &FakeBackend, method: &str, target: &str) -> Option<String> {
    let text =
        format!("{method} {target} HTTP/1.1\r\nHost: nota.local\r\nContent-Length: 0\r\n\r\n");
    let answer = request(fake, &text);
    assert_eq!(answer.code, 405);
    answer.header("allow").map(str::to_string)
}

// ---- the detail's blocks --------------------------------------------------------------------

/// The small hours' question in the memo's result names both days as buttons.
#[test]
fn the_detail_offers_the_two_days_of_a_small_hours_question() {
    let fake = ready();
    let mut with_day = result();
    with_day.questions = vec![
        QuestionLine {
            id: QuestionId::new(8).expect("question"),
            text: String::new(),
            day: CivilDate::new(2026, 11, 4).zip(CivilDate::new(2026, 11, 5)),
        },
        QuestionLine {
            id: QuestionId::new(4).expect("question"),
            text: "Which dentist?".to_string(),
            day: None,
        },
    ];
    fake.set_result(id(7), with_day);
    let html = get(&fake, "/r/7").text();
    for (n, day) in [(1, "Wed 04 Nov"), (2, "Thu 05 Nov")] {
        let form = format!(
            "<form method=\"post\" action=\"/q/8/pick/{n}\"><button type=\"submit\" aria-label=\"The day I meant: {day}\">{day}</button></form>"
        );
        assert_eq!(html.matches(&form).count(), 1, "{day}");
    }
    assert!(
        !html.contains("/q/4/pick/"),
        "a question of words has no days"
    );
}

#[test]
fn the_detail_of_an_organised_memo_shows_every_block() {
    let fake = ready();
    fake.set_result(id(7), result());
    let answer = get(&fake, "/r/7");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("<title>Groceries and a call · microNOTA</title>"));
    assert!(html.contains("<h2 class=\"big\">Groceries and a call</h2>"));
    assert!(html.contains(
        "<a class=\"pill\" href=\"/?tag=home\" title=\"Memos with the tag home\">home</a>"
    ));
    assert!(html.contains("href=\"/?tag=K%C3%BCche%20Umbau\""), "{html}");
    assert!(html.contains("<a class=\"pill\" href=\"/?project=Household\""));
    assert!(html.contains("<span class=\"pill\" title=\"PEOPLE\">Anna</span>"));
    assert!(html.contains("<li>Buy milk</li><li>Call Anna at five</li>"));
    assert!(
        html.contains(" · gpt-5-mini</span>"),
        "the model with the time"
    );
    assert!(html.contains("<span>1 TASKS · 1 EVENTS</span>"));
    assert!(
        html.contains(&format!(
            "<p class=\"dim\">{}</p>",
            strings::ORG_RECORD_NOTE
        )),
        "the note that .ORG is the organise-time record"
    );
    assert!(html.contains("<li><a href=\"/tasks?edit=5\">Buy milk</a></li>"));
    assert!(html.contains("<li><a href=\"/calendar?edit=9\">Call Anna</a></li>"));
    assert!(html.contains(
        "<span class=\"t\">Done: Buy bread</span> <span class=\"s dim\">open → done</span>"
    ));
    assert!(html.contains(
        "<form method=\"post\" action=\"/r/7/undo/3\"><button type=\"submit\">Undo</button></form>"
    ));
    assert!(html.contains("<li><a href=\"/questions?edit=4\">Which dentist?</a></li>"));
    assert!(html.contains("<li><a href=\"/questions?edit=6\">Which one did you mean?</a></li>"));
    assert!(html.contains("<li>One task was cut</li>"));
    assert!(html.contains("<span>TRANSCRIPT</span>"));
    // An organised memo offers no new organising.
    assert!(!html.contains("/r/7/again"));
    assert!(!html.contains("<span>ORGANISING</span>"));
}

/// A delete is worded `Deleted: Climbing (+1)` with no `no date → no
/// date` after it, and still has its undo.
#[test]
fn a_delete_shows_its_word_and_the_count_of_the_further_items_and_has_its_undo() {
    let fake = ready();
    let mut done = result();
    done.changes[0].kind = ChangeKind::Delete;
    done.changes[0].title = "Climbing".to_string();
    done.changes[0].before = ChangeValue::Gone;
    done.changes[0].after = ChangeValue::Gone;
    done.changes[0].more = 1;
    fake.set_result(id(7), done);
    let html = get(&fake, "/r/7").text();
    assert!(
        html.contains("<span class=\"t\">Deleted: Climbing (+1)</span> <span class=\"s dim\">the milk one</span>"),
        "{html}"
    );
    assert!(html.contains("action=\"/r/7/undo/3\""), "{html}");
}

#[test]
fn an_undone_change_shows_undone_and_no_button() {
    let fake = ready();
    let mut done = result();
    done.changes[0].undone = true;
    fake.set_result(id(7), done);
    let html = get(&fake, "/r/7").text();
    assert!(html.contains("<span class=\"s dim\">Undone</span>"));
    assert!(!html.contains("/r/7/undo/3"));
}

#[test]
fn a_change_of_a_date_shows_both_dates() {
    let fake = ready();
    let mut moved = result();
    let when = |day, clock: Option<Clock>| ChangeValue::Date {
        date: CivilDate::new(2026, 10, day).expect("date"),
        clock,
    };
    moved.changes[0].kind = ChangeKind::RescheduleTask;
    moved.changes[0].before = when(22, Clock::new(14, 30));
    moved.changes[0].after = when(23, None);
    fake.set_result(id(7), moved);
    let html = get(&fake, "/r/7").text();
    assert!(html.contains("Rescheduled task: Buy bread"));
    assert!(html.contains("Thu 22 Oct 14:30 → Fri 23 Oct"), "{html}");
}

#[test]
fn a_result_without_a_title_keeps_the_memo_number() {
    let fake = ready();
    fake.set_result(id(7), MemoResult::titled("  "));
    let html = get(&fake, "/r/7").text();
    assert!(html.contains("<h2 class=\"big\">Memo 007</h2>"));
    assert!(html.contains(strings::NO_SUMMARY));
    assert!(html.contains(strings::NO_ITEMS));
}

/// Titles, summaries, names and questions are generated text and shown escaped.
#[test]
fn hostile_generated_text_is_escaped_everywhere() {
    let fake = ready();
    let mut hostile = MemoResult::titled(HOSTILE);
    hostile.summary = vec![HOSTILE.to_string()];
    hostile.tags = vec![HOSTILE.to_string()];
    hostile.people = vec![HOSTILE.to_string()];
    hostile.projects = vec![HOSTILE.to_string()];
    hostile.tasks = vec![Linked {
        id: TaskId::new(1).expect("task"),
        title: HOSTILE.to_string(),
    }];
    hostile.events = vec![Linked {
        id: EventId::new(1).expect("event"),
        title: HOSTILE.to_string(),
    }];
    let mut line = change(1, HOSTILE);
    line.phrase = HOSTILE.to_string();
    hostile.changes = vec![line];
    hostile.questions = vec![QuestionLine {
        id: QuestionId::new(1).expect("question"),
        text: HOSTILE.to_string(),
        day: None,
    }];
    hostile.notes = vec![HOSTILE.to_string()];
    hostile.model = HOSTILE.to_string();
    fake.set_result(id(7), hostile);
    for target in [
        "/r/7",
        "/",
        "/?tag=%3Cscript%3Ealert(1)%3C%2Fscript%3E",
        "/?project=%22%3E%3Cscript%3Ealert(1)%3C%2Fscript%3E",
        "/r/7?msg=%3Cscript%3E",
    ] {
        let answer = get(&fake, target);
        assert_eq!(answer.code, 200, "{target}");
        assert!(!answer.text().contains("<script>alert"), "{target}");
    }
    let detail = get(&fake, "/r/7").text();
    let escaped = "&lt;script&gt;alert(1)&lt;/script&gt;";
    // Title (and its aria label and heading), summary, tag, project, person, task, event,
    // change title and phrase, question, note and model.
    assert!(detail.matches(escaped).count() >= 12, "{detail}");
    assert!(detail.contains("href=\"/?tag=%3Cscript%3Ealert%281%29%3C%2Fscript%3E\""));
    let filtered = get(&fake, "/?tag=%3Cscript%3Ealert(1)%3C%2Fscript%3E").text();
    assert!(filtered.contains(escaped));
    // The confirmation of an undo shows the change's title escaped too.
    fake.set_item_edited(change_id(1));
    let asked = post(&fake, "/r/7/undo/1", SAME, "").text();
    assert!(asked.contains(escaped));
    assert!(!asked.contains("<script>alert"));
}

#[test]
fn a_memo_refused_for_a_full_agenda_says_agenda_full_and_offers_process_again() {
    let fake = ready();
    fake.set_org_state(id(7), OrgState::Failed(OrgReason::AgendaFull));
    let html = get(&fake, "/r/7").text();
    assert!(
        html.contains("Agenda full. Nothing was created."),
        "the full agenda is worded"
    );
    assert!(!html.contains("Failed: Agenda full"));
    assert!(html.contains("<button type=\"submit\">Process again</button>"));
}

#[test]
fn a_memo_not_organised_shows_its_state_and_the_button() {
    let fake = ready();
    let button = "<form method=\"post\" action=\"/r/7/again\"><button type=\"submit\">";
    let html = get(&fake, "/r/7").text();
    assert!(html.contains("Not organised."));
    assert!(html.contains(&format!("{button}Process again</button></form>")));
    fake.set_org_state(id(7), OrgState::Failed(OrgReason::Refused));
    let html = get(&fake, "/r/7").text();
    assert!(html.contains("Failed: Refused"));
    assert!(html.contains(&format!("{button}Process again</button></form>")));
    for (state, words) in [
        (OrgState::Queued, "Queued for organising."),
        (OrgState::Working, "Being organised now."),
    ] {
        fake.set_org_state(id(7), state);
        let html = get(&fake, "/r/7").text();
        assert!(html.contains(words), "{state:?}");
        assert!(!html.contains("/r/7/again"), "{state:?}");
    }
}

#[test]
fn a_memo_queued_after_a_cut_answer_says_it_will_retry_and_why() {
    let fake = ready();
    fake.set_org_retry(id(7), Class::Incomplete);
    let html = get(&fake, "/r/7").text();
    assert!(
        html.contains(
            "Queued for organising. Will retry: the answer was too long and was cut off (incomplete)."
        ),
        "{html}"
    );
    assert!(!html.contains("Waiting for Wi-Fi"));
}

#[test]
fn the_button_waits_for_the_transcript_and_for_the_settings() {
    let fake = ready();
    fake.set_tx_state(id(7), MemoState::Queued);
    let html = get(&fake, "/r/7").text();
    assert!(html.contains(strings::ORG_NEEDS_TRANSCRIPT));
    assert!(!html.contains("/r/7/again"));
    let switches: [Switch; 3] = [
        |f| f.set_organise_on(false),
        |f| f.set_transcribe_on(false),
        |f| f.set_key(None),
    ];
    for off in switches {
        let fake = ready();
        off(&fake);
        let html = get(&fake, "/r/7").text();
        assert!(html.contains(strings::ORG_UNAVAILABLE));
        assert!(!html.contains("/r/7/again"));
    }
}

// ---- process again, its organising half --------------------------------------------------------------------------------

#[test]
fn process_again_organises_a_transcribed_memo() {
    let fake = ready();
    assert_redirect(&post(&fake, "/r/7/again", SAME, ""), "/r/7?msg=org-queued");
    assert_eq!(fake.org_state(id(7)), OrgState::Queued);
    assert_eq!(fake.org_state(id(6)), OrgState::NotOrganised);
    let html = get(&fake, "/r/7?msg=org-queued").text();
    assert!(html.contains("The memo is queued for organising."));
    assert!(!html.contains("/r/7/again"));
}

#[test]
fn process_again_requeues_a_failed_organising() {
    let fake = ready();
    fake.set_org_state(id(7), OrgState::Failed(OrgReason::BadAnswer));
    assert_redirect(&post(&fake, "/r/7/again", SAME, ""), "/r/7?msg=org-queued");
    assert_eq!(fake.org_state(id(7)), OrgState::Queued);
}

#[test]
fn process_again_organising_is_refused_before_the_application_is_asked() {
    let cases: [(Switch, &str); 3] = [
        (|f| f.set_organise_on(false), "org-off"),
        (|f| f.set_transcribe_on(false), "transcribe-off"),
        (|f| f.set_key(None), "no-key"),
    ];
    for (setup, notice) in cases {
        let fake = ready();
        setup(&fake);
        assert_redirect(
            &post(&fake, "/r/7/again", SAME, ""),
            &format!("/r/7?msg={notice}"),
        );
        assert_eq!(fake.org_state(id(7)), OrgState::NotOrganised);
    }
}

#[test]
fn process_again_has_its_own_answers_for_the_other_cases_of_the_organising() {
    let fake = ready();
    fake.set_result(id(3), MemoResult::titled("Done"));
    assert_redirect(
        &post(&fake, "/r/3/again", SAME, ""),
        "/r/3?msg=already-organised",
    );
    // No transcript: the first step without a result is the transcription, the organising waits.
    fake.set_tx_state(id(4), MemoState::NoSpeech);
    assert_redirect(&post(&fake, "/r/4/again", SAME, ""), "/r/4?msg=queued");
    assert_eq!(fake.tx_state(id(4)), MemoState::Queued);
    assert_eq!(fake.org_state(id(4)), OrgState::NotOrganised);
    // Gone: the list says so.
    assert_redirect(&post(&fake, "/r/99/again", SAME, ""), "/?page=1&msg=gone");
    fake.set_org_reply(Some(WebReply::AlreadyGone));
    assert_redirect(&post(&fake, "/r/5/again", SAME, ""), "/?page=1&msg=gone");
}

#[test]
fn the_answer_to_a_question_is_not_a_memo() {
    let fake = ready();
    fake.set_answer_recording(id(9));
    let list = get(&fake, "/").text();
    assert!(!list.contains("href=\"/r/9\""), "hidden from the list");
    assert!(list.contains("href=\"/r/8\""));
    assert!(list.contains("<h1>memos<small>9</small></h1>"));
    // A page delete answers AlreadyGone; the audio is still served.
    assert_redirect(&post(&fake, "/r/9/delete", SAME, ""), "/?page=1&msg=gone");
    assert!(fake.ids().contains(&id(9)));
    assert_eq!(get(&fake, "/r/9.wav").code, 200);
    assert_eq!(get(&fake, "/r/9").code, 404);
    assert_redirect(&post(&fake, "/r/9/again", SAME, ""), "/?page=1&msg=gone");
    assert_eq!(fake.org_state(id(9)), OrgState::NotOrganised);
}

// ---- organise all ---------------------------------------------------------------------------

#[test]
fn the_list_and_the_settings_offer_organise_all_with_the_count() {
    let fake = ready();
    fake.set_result(id(1), MemoResult::titled("Done"));
    fake.set_tx_state(id(2), MemoState::NoSpeech);
    fake.set_org_state(id(3), OrgState::Queued);
    let link = "<a class=\"button\" href=\"/org/all\">Organise all not yet organised (7)</a>";
    assert!(get(&fake, "/").text().contains(link));
    assert!(get(&fake, "/settings/transcription").text().contains(link));
    fake.set_organise_on(false);
    assert!(!get(&fake, "/").text().contains("/org/all"));
    assert!(!get(&fake, "/settings/transcription")
        .text()
        .contains("/org/all"));
    fake.set_organise_on(true);
    fake.set_key(None);
    assert!(!get(&fake, "/").text().contains("/org/all"));
}

#[test]
fn organise_all_names_the_count_and_queues_only_that_many() {
    let fake = ready();
    fake.set_result(id(1), MemoResult::titled("Done"));
    fake.set_org_state(id(2), OrgState::Failed(OrgReason::TooLong));
    let page = get(&fake, "/org/all");
    assert_eq!(page.code, 200);
    let html = page.text();
    assert!(
        html.contains("Organise 8 memos not yet organised?"),
        "{html}"
    );
    assert!(html.contains(strings::ORG_ALL_COST));
    assert!(html.contains("<input type=\"hidden\" name=\"confirm\" value=\"8\">"));
    assert!(html.contains("<button type=\"submit\">Organise 8 memos</button>"));
    assert_redirect(
        &post(&fake, "/org/all", SAME, "confirm=8"),
        "/?msg=org-queued-n",
    );
    for n in 3..=10 {
        assert_eq!(fake.org_state(id(n)), OrgState::Queued, "{n}");
    }
    // Organised stays; a failed memo is organised again only from its own page.
    assert_eq!(fake.org_state(id(1)), OrgState::Organised);
    assert_eq!(fake.org_state(id(2)), OrgState::Failed(OrgReason::TooLong));
    assert_redirect(&get(&fake, "/org/all"), "/");
}

#[test]
fn a_stale_count_queues_nothing_and_asks_again() {
    let fake = ready();
    let stale = post(&fake, "/org/all", SAME, "confirm=3");
    assert_eq!(stale.code, 200);
    let html = stale.text();
    assert!(html.contains(strings::ORG_ALL_STALE));
    assert!(html.contains("Organise 10 memos not yet organised?"));
    assert!(html.contains("name=\"confirm\" value=\"10\""));
    assert_eq!(fake.org_state(id(10)), OrgState::NotOrganised);
    // The application decides again when the page was right but the device moved on.
    fake.set_org_reply(Some(WebReply::Failed));
    assert_redirect(
        &post(&fake, "/org/all", SAME, "confirm=10"),
        "/?msg=org-not-queued",
    );
}

#[test]
fn organise_all_takes_a_plain_count_from_this_site_only() {
    let fake = ready();
    for body in [
        "",
        "confirm=",
        "confirm=-1",
        "confirm=1e1",
        "confirm=10%20",
        "confirm=12345678",
    ] {
        assert_eq!(post(&fake, "/org/all", SAME, body).code, 400, "{body:?}");
    }
    assert_eq!(post(&fake, "/org/all", CROSS, "confirm=10").code, 403);
    assert_eq!(fake.org_state(id(10)), OrgState::NotOrganised);
    fake.set_organise_on(false);
    assert_redirect(&get(&fake, "/org/all"), "/?msg=org-off");
    assert_redirect(
        &post(&fake, "/org/all", SAME, "confirm=10"),
        "/?msg=org-off",
    );
    assert_eq!(
        allowed(&fake, "PUT", "/org/all").as_deref(),
        Some("GET, HEAD, POST")
    );
}

// ---- undo -----------------------------------------------------------------------------------

#[test]
fn undo_undoes_the_change() {
    let fake = ready();
    fake.set_result(id(7), result());
    assert_redirect(&post(&fake, "/r/7/undo/3", SAME, ""), "/r/7?msg=undone");
    assert!(fake.is_undone(change_id(3)));
    assert_eq!(fake.undos(), [(change_id(3), false)]);
    let html = get(&fake, "/r/7?msg=undone").text();
    assert!(html.contains("The change was undone."));
    assert!(!html.contains("/r/7/undo/3"));
    // A second undo is not an error.
    assert_redirect(&post(&fake, "/r/7/undo/3", SAME, ""), "/r/7?msg=undone");
}

#[test]
fn an_item_edited_since_asks_before_it_is_undone() {
    let fake = ready();
    fake.set_result(id(7), result());
    fake.set_item_edited(change_id(3));
    let asked = post(&fake, "/r/7/undo/3", SAME, "");
    assert_eq!(asked.code, 200);
    let html = asked.text();
    assert!(html.contains("<h1>Changed since</h1>"));
    assert!(html.contains("Done: Buy bread"));
    assert!(html.contains(
        "<form method=\"post\" action=\"/r/7/undo/3\"><input type=\"hidden\" name=\"anyway\" value=\"1\">"
    ));
    assert!(html.contains("<a class=\"button\" href=\"/r/7\">Cancel</a>"));
    assert!(!fake.is_undone(change_id(3)));
    assert_redirect(
        &post(&fake, "/r/7/undo/3", SAME, "anyway=1"),
        "/r/7?msg=undone",
    );
    assert!(fake.is_undone(change_id(3)));
    assert_eq!(fake.undos(), [(change_id(3), false), (change_id(3), true)]);
}

#[test]
fn a_change_of_another_memo_or_a_gone_one_is_not_undone() {
    let fake = ready();
    fake.set_result(id(7), result());
    fake.set_result(id(8), MemoResult::titled("Other"));
    // Change 3 is memo 7's: memo 8's URL does not reach it.
    assert_redirect(&post(&fake, "/r/8/undo/3", SAME, ""), "/r/8?msg=undo-gone");
    assert_redirect(&post(&fake, "/r/7/undo/4", SAME, ""), "/r/7?msg=undo-gone");
    assert!(fake.undos().is_empty(), "the device was not asked");
    fake.set_org_reply(Some(WebReply::AlreadyGone));
    assert_redirect(&post(&fake, "/r/7/undo/3", SAME, ""), "/r/7?msg=undo-gone");
    fake.set_org_reply(Some(WebReply::Failed));
    assert_redirect(&post(&fake, "/r/7/undo/3", SAME, ""), "/r/7?msg=not-saved");
    assert_redirect(&post(&fake, "/r/99/undo/3", SAME, ""), "/?page=1&msg=gone");
}

#[test]
fn undo_is_a_post_from_this_site_with_a_plain_number() {
    let fake = ready();
    fake.set_result(id(7), result());
    assert_eq!(post(&fake, "/r/7/undo/3", CROSS, "").code, 403);
    assert!(fake.undos().is_empty());
    assert_eq!(
        allowed(&fake, "GET", "/r/7/undo/3").as_deref(),
        Some("POST")
    );
    for path in [
        "/r/7/undo/0",
        "/r/7/undo/03",
        "/r/7/undo/x",
        "/r/7/undo/",
        "/r/7/undo/3/x",
        "/r/7/undo/1234567890",
    ] {
        assert_eq!(post(&fake, path, SAME, "").code, 404, "{path}");
    }
}

#[test]
fn the_paths_of_this_area_are_exactly_its_own() {
    assert_eq!(undo_target("/r/7/undo/3"), Some((id(7), change_id(3))));
    for path in [
        "/r/7",
        "/r/7/delete",
        "/r/7/again",
        "/r/7/transcribe",
        "/r/7/organise",
        "/r/7.wav",
        "/r/07/undo/3",
        "/r/7/undo/3/",
        "/r//undo/3",
        "/undo/3",
        "/r/7/undo",
    ] {
        assert_eq!(undo_target(path), None, "{path}");
    }
}

// ---- the toggle, the status -----------------------------------------------------------------

#[test]
fn the_toggle_follows_the_device_row() {
    let fake = ready();
    let form = "<form class=\"row srow\" method=\"post\" action=\"/settings/organise\"><input type=\"hidden\" name=\"on\" value=\"";
    let row = |next: &str| format!("{form}{next}\"><span class=\"k lbl\">ORGANISE</span>");
    assert!(get(&fake, "/settings/transcription")
        .text()
        .contains(&row("0")));
    assert_redirect(
        &post(&fake, "/settings/organise", SAME, "on=0"),
        "/settings/transcription?msg=setting-saved",
    );
    assert!(!fake.organise_on());
    assert!(get(&fake, "/settings/transcription")
        .text()
        .contains(&row("1")));
    assert_redirect(
        &post(&fake, "/settings/organise", SAME, "on=1"),
        "/settings/transcription?msg=setting-saved",
    );
    assert!(fake.organise_on());
    for body in ["", "on=2", "on=", "off=1"] {
        assert_redirect(
            &post(&fake, "/settings/organise", SAME, body),
            "/settings/transcription?msg=not-saved",
        );
    }
    assert_eq!(post(&fake, "/settings/organise", CROSS, "on=0").code, 403);
    assert!(fake.organise_on());
    fake.set_change_fails(true);
    assert_redirect(
        &post(&fake, "/settings/organise", SAME, "on=0"),
        "/settings/transcription?msg=not-saved",
    );
    assert_eq!(
        allowed(&fake, "GET", "/settings/organise").as_deref(),
        Some("POST")
    );
}

#[test]
fn the_status_has_the_organising_rows() {
    let fake = ready();
    fake.set_result(id(1), MemoResult::titled("Done"));
    fake.set_result(id(2), MemoResult::titled("Done"));
    fake.set_org_state(id(3), OrgState::Queued);
    fake.set_org_state(id(4), OrgState::Failed(OrgReason::Refused));
    fake.set_org_report(
        Some(OrgDone {
            at: Some(UnixSecs::new(1_792_000_000)),
            model: "gpt-5-mini".to_string(),
        }),
        Some(OrgFailure {
            class: OrgFailureClass::Memo(OrgReason::TooLong),
            at: Some(UnixSecs::new(1_792_000_100)),
        }),
        2,
        NextReminder::At(UnixSecs::new(1_792_100_000)),
    );
    let html = get(&fake, "/status").text();
    let row = |term: &str, value: &str| format!("<dt>{term}</dt><dd>{value}</dd>");
    assert!(html.contains(&row("Organise", "ON")));
    assert!(
        html.contains(&row(
            "Memos by organise state",
            "6 not organised · 1 queued · 0 working · 2 organised · 1 failed · 0 set aside"
        )),
        "{html}"
    );
    assert!(html.contains("<dt>Last organising</dt><dd>"));
    assert!(html.contains(" · gpt-5-mini</dd>"));
    assert!(html.contains("Memo refused: Too long · "));
    assert!(html.contains(&row("Waiting questions", "2")));
    assert!(html.contains("<dt>Next reminder</dt><dd>"));
    assert!(!html.contains(strings::REMINDER_NONE));
}

#[test]
fn the_status_says_why_there_is_no_reminder() {
    let fake = ready();
    let html = get(&fake, "/status").text();
    assert!(html.contains(&format!(
        "<dt>Next reminder</dt><dd>{}</dd>",
        strings::REMINDER_NONE
    )));
    assert!(html.contains("<dt>Last organising</dt><dd>Never</dd>"));
    assert!(html.contains("<dt>Last organise failure</dt><dd>None</dd>"));
    fake.set_organise_on(false);
    fake.set_org_report(
        None,
        Some(OrgFailure {
            class: OrgFailureClass::Service(Problem::NoCredit),
            at: None,
        }),
        0,
        NextReminder::NoClock,
    );
    let html = get(&fake, "/status").text();
    assert!(html.contains("<dt>Organise</dt><dd>OFF</dd>"));
    assert!(html.contains(strings::REMINDER_NO_CLOCK));
    assert!(html.contains("<dt>Last organise failure</dt><dd>Key or credit</dd>"));
}

#[test]
fn the_status_shows_the_class_and_the_time_of_each_kind_of_failure() {
    let fake = ready();
    let at = Some(UnixSecs::new(1_792_000_100));
    let row = |fake: &FakeBackend, class| {
        fake.set_org_report(None, Some(OrgFailure { class, at }), 0, NextReminder::None);
        let html = get(fake, "/status").text();
        let start = html
            .find("<dt>Last organise failure</dt><dd>")
            .expect("the row");
        let tail = &html[start + "<dt>Last organise failure</dt><dd>".len()..];
        tail[..tail.find("</dd>").expect("the end")].to_string()
    };
    let transient = row(&fake, OrgFailureClass::Transient);
    assert!(
        transient.starts_with(strings::FAILURE_TRANSIENT),
        "{transient}"
    );
    assert!(transient.contains(" · "), "{transient}");
    let full = row(&fake, OrgFailureClass::Memo(OrgReason::AgendaFull));
    assert!(full.starts_with("Memo refused: Agenda full · "), "{full}");
    let service = row(&fake, OrgFailureClass::Service(Problem::KeyRejected));
    assert!(service.starts_with("Key or credit · "), "{service}");
}

// ---- the list -------------------------------------------------------------------------------

#[test]
fn rows_show_the_generated_title_and_the_organise_mark() {
    let fake = ready();
    fake.set_result(id(7), result());
    fake.set_org_state(id(6), OrgState::Queued);
    fake.set_org_state(id(5), OrgState::Working);
    fake.set_org_state(id(4), OrgState::Failed(OrgReason::Refused));
    fake.set_org_state(id(2), OrgState::SetAside(OrgReason::Refused));
    let html = get(&fake, "/").text();
    let row_of = |n: u32| {
        let start = html
            .find(&format!("<li><a class=\"row\" href=\"/r/{n}\""))
            .expect("row");
        html[start..start + html[start..].find("</li>").expect("end of row")].to_string()
    };
    assert!(html.contains("aria-label=\"Open Groceries and a call\""));
    assert!(html.contains("<span class=\"t\">Groceries and a call<span class=\"s dim\">"));
    for (n, shape, words) in [
        (6, "wait", "Organising: waiting"),
        (5, "work", "Organising: working"),
        (4, "fail", "Organising: failed (Refused)"),
        (2, "aside", "Organising: set aside"),
        (7, "done", "Organising: done"),
        (3, "none", "Organising: not organised"),
    ] {
        let row = row_of(n);
        assert!(
            row.contains(&format!(
                "<span class=\"st {shape}\" data-step=\"org\" title=\"{words}\"><span class=\"vh\">{words}</span></span>"
            )),
            "{n}: {row}"
        );
    }
    // Not organised: the title stays `Memo 010`, no organise mark (the first words stay).
    assert!(html.contains(
        "<span class=\"t\">Memo 010<span class=\"s dim\">Wed 21 Oct 14:03</span><span class=\"s\">Words.</span></span>"
    ));
}

#[test]
fn the_list_is_filtered_by_tag_and_by_project() {
    let fake = ready();
    let mut a = MemoResult::titled("A");
    a.tags = vec!["Home".to_string(), "Küche-Umbau".to_string()];
    a.projects = vec!["Household".to_string()];
    let mut b = MemoResult::titled("B");
    b.tags = vec!["work".to_string()];
    b.projects = vec!["Household".to_string()];
    fake.set_result(id(3), a);
    fake.set_result(id(5), b);
    let rows = |target: &str| -> Vec<u32> {
        let html = get(&fake, target).text();
        html.split("<li><a class=\"row\" href=\"/r/")
            .skip(1)
            .map(|row| {
                row.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .expect("number")
            })
            .collect()
    };
    assert_eq!(rows("/?tag=home"), [3], "case does not matter");
    assert_eq!(
        rows("/?tag=kuche%20umbau"),
        [3],
        "accents and a dash do not matter"
    );
    assert_eq!(rows("/?project=household"), [5, 3]);
    assert_eq!(rows("/?project=household&tag=work"), [5]);
    assert_eq!(rows("/?tag=nothing"), Vec::<u32>::new());
    assert_eq!(
        rows("/?tag="),
        (1..=10).rev().collect::<Vec<_>>(),
        "empty = no filter"
    );
    let none = get(&fake, "/?tag=nothing").text();
    assert!(none.contains("<h1>memos<small>0</small></h1>"));
    assert!(none.contains(strings::FILTER_EMPTY));
    assert!(none.contains(
        "<p class=\"meta filter\"><span class=\"lbl\">TAG</span> nothing <a href=\"/\">Show all memos</a></p>"
    ));
    let both = get(&fake, "/?project=household&tag=work").text();
    assert!(both.contains(
        "<span class=\"lbl\">TAG</span> work <span class=\"lbl\">PROJECT</span> household "
    ));
}

#[test]
fn the_pager_keeps_the_filter() {
    let fake = FakeBackend::new(120);
    let mut tagged = MemoResult::titled("T");
    tagged.tags = vec!["a b".to_string()];
    for n in 1..=120 {
        fake.set_result(id(n), tagged.clone());
    }
    let html = get(&fake, "/?tag=a%20b&page=2").text();
    assert!(
        html.contains("<a rel=\"prev\" href=\"/?page=1&amp;tag=a%20b\">Newer</a>"),
        "{html}"
    );
    assert!(html.contains("<a rel=\"next\" href=\"/?page=3&amp;tag=a%20b\">Older</a>"));
    let plain = get(&fake, "/?page=2").text();
    assert!(plain.contains("<a rel=\"next\" href=\"/?page=3\">Older</a>"));
}

#[test]
fn a_bad_filter_is_refused() {
    let fake = ready();
    let long = "x".repeat(161);
    for target in [
        format!("/?tag={long}"),
        format!("/?project={long}"),
        "/?tag=a%00b".to_string(),
        "/?project=a%0Ab".to_string(),
    ] {
        assert_eq!(get(&fake, &target).code, 400, "{target}");
    }
    assert_eq!(get(&fake, &format!("/?tag={}", "x".repeat(160))).code, 200);
}

/// Every state-changing request of this area passes the cross-site rule and
/// changes nothing when it fails it.
#[test]
fn every_post_of_this_area_is_behind_the_cross_site_guard() {
    let fake = ready();
    fake.set_result(id(7), result());
    for (target, body) in [
        ("/r/5/again", ""),
        ("/org/all", "confirm=9"),
        ("/r/7/undo/3", "anyway=1"),
        ("/settings/organise", "on=0"),
    ] {
        for header in [
            CROSS,
            "Sec-Fetch-Site: same-site\r\n",
            "Origin: http://evil.example\r\n",
        ] {
            assert_eq!(
                post(&fake, target, header, body).code,
                403,
                "{target} {header}"
            );
        }
    }
    assert!(fake.organise_on());
    assert_eq!(fake.org_state(id(5)), OrgState::NotOrganised);
    assert!(fake.undos().is_empty(), "nothing reached the device");
}

#[test]
fn a_memo_set_aside_is_counted_and_its_detail_names_the_reason_in_words() {
    // Organising, the reason of the last failure in words
    use nota_core::transcribe::answer::{Class, NetKind};
    let fake = ready();
    fake.set_org_state(
        id(3),
        OrgState::SetAside(OrgReason::Transient(Class::Net(NetKind::Timeout))),
    );
    let html = get(&fake, "/status").text();
    assert!(html.contains(" · 0 failed · 1 set aside"), "{html}");
    let detail = get(&fake, "/r/3").text();
    assert!(
        detail.contains(
            "Set aside after 3 failed sessions: the service did not answer in time (net-timeout)."
        ),
        "{detail}"
    );
    assert!(detail.contains(strings::PROCESS_AGAIN), "{detail}");
}

#[test]
fn an_answer_cut_at_the_limit_is_named_in_the_status_and_the_detail() {
    // "answer too long", never "unusable"
    use nota_core::transcribe::answer::Class;
    let fake = ready();
    let cut = OrgReason::Transient(Class::Incomplete);
    let at = Some(UnixSecs::new(1_792_000_100));
    let class = OrgFailureClass::Memo(cut);
    fake.set_org_report(None, Some(OrgFailure { class, at }), 0, NextReminder::None);
    let html = get(&fake, "/status").text();
    assert!(
        html.contains("Memo refused: the answer was too long and was cut off (incomplete)"),
        "{html}"
    );
    fake.set_org_state(id(3), OrgState::SetAside(cut));
    let detail = get(&fake, "/r/3").text();
    assert!(
        detail.contains(
            "Set aside after 3 failed sessions: the answer was too long and was cut off (incomplete)."
        ),
        "{detail}"
    );
}
