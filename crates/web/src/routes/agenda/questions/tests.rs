// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use nota_core::agenda::model::{ChangeKind, DayWord, EventId, ItemRef, TaskId};
use nota_core::date::{CivilDate, Clock};
use nota_core::recording::RecordingId;
use nota_core::time::UnixSecs;

use super::*;
use crate::backend::{AnswerRecording, Candidate, PendingChange, Transcript, WaitingQuestion};
use crate::fake::FakeBackend;
use crate::routes::test_http::{get, post, request, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
/// Hostile generated text: every place the page shows some must escape it.
const HOSTILE: &str = "<script>alert(1)</script>";

fn qid(n: u32) -> QuestionId {
    QuestionId::new(n).expect("question id")
}

fn rid(n: u32) -> RecordingId {
    RecordingId::new(n).expect("recording id")
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

fn candidate(item: ItemRef, title: &str) -> Candidate {
    Candidate {
        item,
        title: title.to_string(),
        date: CivilDate::new(2026, 10, 22),
        clock: Clock::new(14, 30),
    }
}

fn task(n: u32) -> ItemRef {
    ItemRef::Task(TaskId::new(n).expect("task"))
}

fn event(n: u32) -> ItemRef {
    ItemRef::Event(EventId::new(n).expect("event"))
}

/// Question `n` of memo `memo`: `Did you mean Call the dentist?`, one candidate, so `YES` is
/// offered.
fn one_candidate(n: u32, memo: u32) -> WaitingQuestion {
    WaitingQuestion {
        id: qid(n),
        memo: rid(memo),
        memo_title: "Dentist and milk".to_string(),
        text: "Did you mean Call the dentist?".to_string(),
        pending: PendingChange::Change {
            kind: ChangeKind::Done,
            new_date: None,
            new_clock: None,
            phrase: "the dentist call".to_string(),
        },
        candidates: vec![candidate(task(5), "Call the dentist")],
        asked: Some(UnixSecs::new(1_792_000_000)),
        answer: None,
        yes_offered: true,
    }
}

/// Two candidates and a move to a new day: no `YES`.
fn two_candidates(n: u32, memo: u32) -> WaitingQuestion {
    WaitingQuestion {
        id: qid(n),
        memo: rid(memo),
        memo_title: String::new(),
        text: "Which meeting?".to_string(),
        pending: PendingChange::Change {
            kind: ChangeKind::RescheduleEvent,
            new_date: CivilDate::new(2026, 10, 23),
            new_clock: Clock::new(9, 0),
            phrase: String::new(),
        },
        candidates: vec![
            candidate(event(2), "Team meeting"),
            candidate(event(3), "Board meeting"),
        ],
        asked: None,
        answer: None,
        yes_offered: false,
    }
}

/// The small hours' question: `"Tomorrow"`, Wed 4 Nov or Thu 5 Nov; the model gave no text.
fn day_question(n: u32, memo: u32) -> WaitingQuestion {
    WaitingQuestion {
        id: qid(n),
        memo: rid(memo),
        memo_title: "Call Lambert".to_string(),
        text: String::new(),
        pending: PendingChange::Day {
            word: DayWord::Tomorrow,
            began: CivilDate::new(2026, 11, 4).expect("day"),
            other: CivilDate::new(2026, 11, 5).expect("day"),
        },
        candidates: vec![candidate(task(5), "Call Lambert")],
        asked: Some(UnixSecs::new(1_792_000_000)),
        answer: None,
        yes_offered: false,
    }
}

fn hostile(n: u32) -> WaitingQuestion {
    WaitingQuestion {
        id: qid(n),
        memo: rid(4),
        memo_title: format!("memo {HOSTILE}"),
        text: format!("text {HOSTILE}"),
        pending: PendingChange::Series {
            title: format!("series {HOSTILE}"),
        },
        candidates: vec![
            candidate(task(1), &format!("one {HOSTILE}")),
            candidate(event(1), &format!("two {HOSTILE}")),
        ],
        asked: Some(UnixSecs::new(1_792_000_000)),
        answer: Some(AnswerRecording {
            id: rid(9),
            length_secs: 12,
        }),
        yes_offered: false,
    }
}

fn fake_with(questions: Vec<WaitingQuestion>) -> FakeBackend {
    let fake = FakeBackend::new(10);
    for question in questions {
        fake.add_question(question);
    }
    fake
}

fn allowed(fake: &FakeBackend, method: &str, target: &str) -> Option<String> {
    let text =
        format!("{method} {target} HTTP/1.1\r\nHost: nota.local\r\nContent-Length: 0\r\n\r\n");
    let answer = request(fake, &text);
    assert_eq!(answer.code, 405);
    answer.header("allow").map(str::to_string)
}

// ---- the list -------------------------------------------------------------------------------

#[test]
fn the_list_shows_each_question_with_its_memo_pending_change_and_candidates() {
    let fake = fake_with(vec![one_candidate(1, 3), two_candidates(2, 7)]);
    let answer = get(&fake, "/questions");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("<h1>clarify<small>2 waiting</small></h1>"));
    assert!(html.contains("<li><a class=\"row\" href=\"/questions?edit=1\""));
    assert!(html.contains("<a class=\"row\" href=\"/questions?edit=2\""));
    assert!(html.contains("Did you mean Call the dentist?"));
    assert!(html.contains("Memo: Dentist and milk · Asked "));
    assert!(html.contains("Mark it done"));
    // A memo without a generated title is named by its number.
    assert!(html.contains("Memo: Memo 007"), "{html}");
    assert!(
        html.contains("Move the event to Fri 23 Oct 09:00"),
        "{html}"
    );
    assert!(html.contains("Team meeting, Board meeting"));
    assert!(
        html.find("href=\"/questions?edit=1\"") < html.find("href=\"/questions?edit=2\""),
        "oldest first, as the device lists them"
    );
    assert!(html.contains(
        "<a href=\"/questions\" aria-current=\"page\"><span class=\"n\" data-n=\"6\">06</span>clarify<span class=\"c q\">2</span></a>"
    ));
}

#[test]
fn the_rail_counts_the_waiting_questions_emphasised_and_plain_at_zero() {
    let fake = fake_with(vec![one_candidate(1, 3), two_candidates(2, 7)]);
    for target in ["/", "/questions", "/settings"] {
        let html = get(&fake, target).text();
        assert_eq!(
            html.matches("<span class=\"c q\">2</span>").count(),
            1,
            "{target}"
        );
    }
    assert_redirect(
        &post(&fake, "/q/2/drop", SAME, ""),
        "/questions?msg=question-dropped",
    );
    let html = get(&fake, "/").text();
    assert!(
        html.contains("clarify<span class=\"c q\">1</span></a>"),
        "{html}"
    );

    assert_redirect(
        &post(&fake, "/q/1/drop", SAME, ""),
        "/questions?msg=question-dropped",
    );
    for target in ["/", "/questions"] {
        let html = get(&fake, target).text();
        assert!(!html.contains("c q"), "{target}: 0 is plain");
        assert!(html.contains("06</span>clarify</a>"), "{target}");
    }
}

#[test]
fn an_empty_list_says_so_and_a_question_without_text_is_worded_by_the_page() {
    let fake = FakeBackend::new(3);
    let html = get(&fake, "/questions").text();
    assert!(html.contains("<small>0 waiting</small>"));
    assert!(html.contains("<p class=\"empty\">No question is waiting.</p>"));
    assert!(!html.contains("<ol class=\"rows\">"));

    let mut blank = two_candidates(3, 2);
    blank.text = "  ".to_string();
    fake.add_question(blank);
    let html = get(&fake, "/questions").text();
    assert!(html.contains("<span class=\"t\">Which one did you mean?<"));
    let html = get(&fake, "/q/3").text();
    assert!(html.contains("<h2 class=\"big\">Which one did you mean?</h2>"));
}

#[test]
fn the_list_marks_a_question_with_an_answer_recording() {
    let mut answered = one_candidate(1, 3);
    answered.answer = Some(AnswerRecording {
        id: rid(9),
        length_secs: 5,
    });
    let fake = fake_with(vec![answered, two_candidates(2, 4)]);
    let html = get(&fake, "/questions").text();
    assert_eq!(
        html.matches("<span class=\"pill\">ANSWERED</span>").count(),
        1
    );
}

#[test]
fn a_message_after_a_redirect_is_shown_on_the_list() {
    let fake = fake_with(vec![one_candidate(1, 3)]);
    let html = get(&fake, "/questions?msg=question-dropped").text();
    assert!(html.contains("The question was dropped."));
    let html = get(&fake, "/questions?msg=question-gone").text();
    assert!(html.contains("That question is not waiting any more."));
    assert!(html.contains("class=\"notice toast problem\""));
    let html = get(&fake, "/questions?msg=question-yes").text();
    assert!(html.contains("The change was applied and the question closed."));
    assert!(!html.contains("problem\" role"));
}

// ---- the question ---------------------------------------------------------------------------

#[test]
fn the_question_shows_its_memo_pending_change_and_candidates_with_links() {
    let fake = fake_with(vec![one_candidate(1, 3), two_candidates(2, 7)]);
    let html = get(&fake, "/q/1").text();
    assert!(html.contains("<title>clarify · microNOTA</title>"));
    assert!(html.contains("<h2 class=\"big\">Did you mean Call the dentist?</h2>"));
    assert!(html.contains("<a href=\"/r/3\">Dentist and milk</a>"));
    assert!(html.contains("<p>Mark it done</p>"));
    assert!(html.contains("Your words: the dentist call"));
    assert!(html.contains("<span>1 candidate</span>"));
    assert!(html.contains(
        "<li><a href=\"/t/5\">Call the dentist · Thu 22 Oct 14:30</a> <span class=\"s dim\">task</span></li>"
    ));
    assert!(html.contains("No answer has been recorded."));

    let html = get(&fake, "/q/2").text();
    assert!(html.contains("<a href=\"/r/7\">Memo 007</a>"));
    assert!(html.contains("<p>Move the event to Fri 23 Oct 09:00</p>"));
    assert!(!html.contains("Your words"));
    assert!(html.contains("<span>2 candidates</span>"));
    assert!(html.contains("<a href=\"/e/2\">Team meeting · Thu 22 Oct 14:30</a>"));
    assert!(html.contains("<a href=\"/e/3\">Board meeting · Thu 22 Oct 14:30</a>"));
}

#[test]
fn the_other_kinds_of_pending_change_are_worded() {
    let mut series = two_candidates(1, 2);
    series.pending = PendingChange::Series {
        title: "Water the plants".to_string(),
    };
    series.candidates.clear();
    let mut reminder = two_candidates(2, 2);
    reminder.pending = PendingChange::Reminder {
        title: "Call Anna".to_string(),
    };
    let mut reopen = one_candidate(3, 2);
    reopen.pending = PendingChange::Change {
        kind: ChangeKind::Reopen,
        new_date: None,
        new_clock: None,
        phrase: String::new(),
    };
    let fake = fake_with(vec![series, reminder, reopen]);
    let html = get(&fake, "/q/1").text();
    assert!(html.contains("<p>Make the repeating task: Water the plants</p>"));
    assert!(html.contains("The question offers no item to choose from."));
    assert!(get(&fake, "/q/2")
        .text()
        .contains("<p>Add a reminder to: Call Anna</p>"));
    assert!(get(&fake, "/q/3")
        .text()
        .contains("<p>Mark it open again</p>"));
}

#[test]
fn the_question_shows_its_answer_recording_and_what_was_said() {
    let fake = FakeBackend::new(10);
    fake.set_answer_recording(rid(9));
    fake.set_transcript(
        rid(9),
        Transcript {
            text: "The first one.\n\nAt five.".to_string(),
            at: Some(UnixSecs::new(1_792_000_100)),
            model: "gpt-4o".to_string(),
        },
    );
    let mut answered = two_candidates(1, 4);
    answered.answer = Some(AnswerRecording {
        id: rid(9),
        length_secs: 75,
    });
    fake.add_question(answered);
    let html = get(&fake, "/q/1").text();
    assert!(
        html.contains("<span>ANSWER</span><span>01:15</span>"),
        "{html}"
    );
    assert!(html.contains("<audio controls preload=\"none\" src=\"/r/9.wav\""));
    assert!(html.contains("<div class=\"tx\"><p>The first one.</p><p>At five.</p></div>"));
    assert!(html.contains("Dropping the question deletes this recording."));
    assert!(!html.contains("No answer has been recorded."));
    // The recording plays although it is not a memo, and has no page of its own.
    assert_eq!(get(&fake, "/r/9.wav").code, 200);
    assert_eq!(get(&fake, "/r/9").code, 404);

    // Not transcribed yet.
    let fake = FakeBackend::new(10);
    let mut waiting = two_candidates(1, 4);
    waiting.answer = Some(AnswerRecording {
        id: rid(8),
        length_secs: 3,
    });
    fake.add_question(waiting);
    assert!(get(&fake, "/q/1")
        .text()
        .contains("The answer has no transcript yet."));
}

#[test]
fn yes_is_offered_only_where_the_device_offers_it() {
    let fake = fake_with(vec![one_candidate(1, 3), two_candidates(2, 7)]);
    let html = get(&fake, "/q/1").text();
    assert!(html.contains(
        "<form method=\"post\" action=\"/q/1/yes\"><button type=\"submit\">Yes</button></form>"
    ));
    assert!(html.contains("Yes applies the change to the one item named above."));
    assert!(html.contains("<a class=\"button danger\" href=\"/q/1/drop\">Drop</a>"));
    let html = get(&fake, "/q/2").text();
    assert!(!html.contains("/q/2/yes"));
    assert!(html.contains("href=\"/q/2/drop\""));
}

#[test]
fn a_question_that_is_not_waiting_is_a_404() {
    let fake = fake_with(vec![one_candidate(1, 3)]);
    let answer = get(&fake, "/q/9");
    assert_eq!(answer.code, 404);
    assert!(answer
        .text()
        .contains("This question is not waiting any more."));
}

// ---- hostile text ---------------------------------------------------------------------------

#[test]
fn generated_text_is_escaped_in_the_list_the_question_and_the_confirmation() {
    let fake = FakeBackend::new(10);
    fake.set_answer_recording(rid(9));
    fake.set_transcript(
        rid(9),
        Transcript {
            text: format!("said {HOSTILE}"),
            at: None,
            model: String::new(),
        },
    );
    fake.add_question(hostile(1));
    for target in ["/questions", "/q/1", "/q/1/drop"] {
        let html = get(&fake, target).text();
        assert!(html.contains("&lt;script&gt;"), "{target}");
        assert!(!html.contains("<script>alert"), "{target}: {html}");
    }
    let html = get(&fake, "/q/1").text();
    for escaped in [
        "text &lt;script&gt;alert(1)&lt;/script&gt;",
        "memo &lt;script&gt;",
        "series &lt;script&gt;",
        "one &lt;script&gt;",
        "two &lt;script&gt;",
        "said &lt;script&gt;",
    ] {
        assert!(html.contains(escaped), "{escaped}");
    }
    let mut phrase = one_candidate(2, 3);
    phrase.pending = PendingChange::Change {
        kind: ChangeKind::Done,
        new_date: None,
        new_clock: None,
        phrase: HOSTILE.to_string(),
    };
    fake.add_question(phrase);
    let html = get(&fake, "/q/2").text();
    assert!(html.contains("Your words: &lt;script&gt;"));
    assert!(!html.contains("<script>alert"));
}

// ---- drop -----------------------------------------------------------------------------------

#[test]
fn a_drop_asks_first_and_names_what_it_discards() {
    let fake = fake_with(vec![one_candidate(1, 3)]);
    let answer = get(&fake, "/q/1/drop");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("<h1>Drop question</h1>"));
    assert!(html.contains("<p class=\"when\">Did you mean Call the dentist?</p>"));
    assert!(html.contains("Its pending change is discarded and nothing is applied."));
    assert!(html.contains("An answer recording of it is deleted."));
    assert!(html.contains("<form method=\"post\" action=\"/q/1/drop\">"));
    assert!(html.contains("<a class=\"button\" href=\"/q/1\">Cancel</a>"));
    assert!(fake.dropped_questions().is_empty(), "a GET drops nothing");
    assert_redirect(&get(&fake, "/q/9/drop"), "/questions?msg=question-gone");
}

#[test]
fn a_drop_discards_the_question_and_deletes_its_answer_recording() {
    let fake = fake_with(vec![one_candidate(1, 3)]);
    fake.set_answer_recording(rid(9));
    let mut answered = two_candidates(2, 4);
    answered.answer = Some(AnswerRecording {
        id: rid(9),
        length_secs: 6,
    });
    fake.add_question(answered);
    assert!(fake.ids().contains(&rid(9)));

    assert_redirect(
        &post(&fake, "/q/2/drop", SAME, ""),
        "/questions?msg=question-dropped",
    );
    assert_eq!(fake.dropped_questions(), [qid(2)]);
    assert_eq!(fake.waiting_question_ids(), [qid(1)]);
    assert!(!fake.ids().contains(&rid(9)), "a dropped question is gone");
    assert!(fake.yes_questions().is_empty(), "nothing is applied");

    // A second drop of the same question finds it gone.
    assert_redirect(
        &post(&fake, "/q/2/drop", SAME, ""),
        "/questions?msg=question-gone",
    );
    assert_eq!(get(&fake, "/q/2").code, 404);
    assert_eq!(fake.waiting_question_ids(), [qid(1)]);
}

#[test]
fn a_refused_drop_keeps_the_question() {
    let fake = fake_with(vec![one_candidate(1, 3)]);
    fake.set_question_reply(Some(WebReply::Failed));
    assert_redirect(
        &post(&fake, "/q/1/drop", SAME, ""),
        "/q/1?msg=question-not-taken",
    );
    assert_eq!(fake.waiting_question_ids(), [qid(1)]);
    let html = get(&fake, "/q/1?msg=question-not-taken").text();
    assert!(html.contains("The device could not take that."));
    assert!(html.contains("class=\"notice toast problem\""));
}

// ---- yes ------------------------------------------------------------------------------------

#[test]
fn yes_applies_the_one_candidates_change_and_closes_the_question() {
    let fake = fake_with(vec![one_candidate(1, 3), two_candidates(2, 7)]);
    assert_redirect(
        &post(&fake, "/q/1/yes", SAME, ""),
        "/questions?msg=question-yes",
    );
    assert_eq!(fake.yes_questions(), [qid(1)]);
    assert_eq!(fake.waiting_question_ids(), [qid(2)]);
    assert!(fake.dropped_questions().is_empty());
    assert_redirect(
        &post(&fake, "/q/1/yes", SAME, ""),
        "/questions?msg=question-gone",
    );
    assert_eq!(
        fake.yes_questions().len(),
        1,
        "the gone question is not asked"
    );
}

#[test]
fn yes_is_refused_by_the_page_where_it_is_not_offered() {
    let fake = fake_with(vec![two_candidates(2, 7)]);
    assert_redirect(
        &post(&fake, "/q/2/yes", SAME, ""),
        "/q/2?msg=question-not-taken",
    );
    assert!(fake.yes_questions().is_empty(), "the device is not asked");
    assert_eq!(fake.waiting_question_ids(), [qid(2)]);
}

#[test]
fn a_yes_the_device_cannot_take_keeps_the_question() {
    let fake = fake_with(vec![one_candidate(1, 3)]);
    fake.set_question_reply(Some(WebReply::Failed));
    assert_redirect(
        &post(&fake, "/q/1/yes", SAME, ""),
        "/q/1?msg=question-not-taken",
    );
    assert_eq!(fake.waiting_question_ids(), [qid(1)]);
    fake.set_question_reply(Some(WebReply::AlreadyGone));
    assert_redirect(
        &post(&fake, "/q/1/yes", SAME, ""),
        "/questions?msg=question-gone",
    );
}

// ---- the small hours' two days ---------------------------------------------

const FIRST: &str = "<form method=\"post\" action=\"/q/6/pick/1\"><button type=\"submit\" aria-label=\"The day I meant: Wed 04 Nov\">Wed 04 Nov</button></form>";
const SECOND: &str = "<form method=\"post\" action=\"/q/6/pick/2\"><button type=\"submit\" aria-label=\"The day I meant: Thu 05 Nov\">Thu 05 Nov</button></form>";

#[test]
fn the_list_and_the_question_offer_both_days_as_plain_forms() {
    let fake = fake_with(vec![day_question(6, 3), one_candidate(1, 3)]);
    // The card is over the list, so both hold the buttons.
    for (target, shown) in [("/questions", 1), ("/q/6", 1), ("/questions?edit=6", 2)] {
        let html = get(&fake, target).text();
        assert_eq!(html.matches(FIRST).count(), shown, "{target}");
        assert_eq!(html.matches(SECOND).count(), shown, "{target}");
        assert!(
            html.contains("Tomorrow&quot;: Wed 04 Nov or Thu 05 Nov?"),
            "{target}: the question is worded"
        );
        assert!(!html.contains("/q/6/yes"), "{target}: no YES for the days");
        assert!(
            !html.contains("/q/1/pick/"),
            "{target}: a change has no days"
        );
    }
    let detail = get(&fake, "/q/6").text();
    assert!(detail.contains("Pick the day you meant."));
    let actions = detail
        .split("<div class=\"actions\">")
        .nth(1)
        .and_then(|rest| rest.split("</div>").next())
        .expect("the buttons");
    assert_eq!(
        actions,
        format!("{FIRST}{SECOND}"),
        "plain forms, no script"
    );
    let change = get(&fake, "/q/1").text();
    assert!(!change.contains("/pick/"), "{change}");
}

#[test]
fn each_pick_reaches_the_device_once_and_closes_the_question() {
    for n in [1, 2] {
        let fake = fake_with(vec![day_question(6, 3), one_candidate(1, 3)]);
        assert_redirect(
            &post(&fake, &format!("/q/6/pick/{n}"), SAME, ""),
            "/questions?msg=question-picked",
        );
        assert_eq!(fake.picked_questions(), [(qid(6), n)]);
        assert_eq!(
            fake.waiting_question_ids(),
            [qid(1)],
            "only the days' is closed"
        );
    }
    let fake = fake_with(vec![day_question(6, 3)]);
    let html = get(&fake, "/questions?msg=question-picked").text();
    assert!(html.contains("The day was noted and the question closed."));
}

#[test]
fn a_question_answered_meanwhile_is_gone_and_the_device_is_not_asked() {
    let fake = fake_with(vec![day_question(6, 3)]);
    assert_redirect(
        &post(&fake, "/q/6/pick/2", SAME, ""),
        "/questions?msg=question-picked",
    );
    assert_redirect(
        &post(&fake, "/q/6/pick/1", SAME, ""),
        "/questions?msg=question-gone",
    );
    assert_eq!(
        fake.picked_questions().len(),
        1,
        "the gone question is not asked"
    );
    assert_redirect(
        &post(&fake, "/q/9/pick/1", SAME, ""),
        "/questions?msg=question-gone",
    );
    assert_eq!(fake.picked_questions().len(), 1);
    // The device found it gone first (answered by voice between the page's read and the pick).
    let fake = fake_with(vec![day_question(6, 3)]);
    fake.set_question_reply(Some(WebReply::AlreadyGone));
    assert_redirect(
        &post(&fake, "/q/6/pick/1", SAME, ""),
        "/questions?msg=question-gone",
    );
}

#[test]
fn a_pick_of_a_question_that_is_not_the_days_is_refused_by_the_page() {
    let fake = fake_with(vec![one_candidate(1, 3), two_candidates(2, 7)]);
    for n in [1, 2] {
        assert_redirect(
            &post(&fake, &format!("/q/1/pick/{n}"), SAME, ""),
            "/q/1?msg=question-not-taken",
        );
    }
    assert!(
        fake.picked_questions().is_empty(),
        "the device is not asked"
    );
    assert_eq!(fake.waiting_question_ids(), [qid(1), qid(2)]);
}

#[test]
fn a_pick_the_device_cannot_take_keeps_the_question() {
    let fake = fake_with(vec![day_question(6, 3)]);
    fake.set_question_reply(Some(WebReply::Failed));
    assert_redirect(
        &post(&fake, "/q/6/pick/2", SAME, ""),
        "/q/6?msg=question-not-taken",
    );
    assert_eq!(fake.waiting_question_ids(), [qid(6)]);
}

#[test]
fn a_pick_is_a_post_from_this_site_and_only_one_or_two() {
    let fake = fake_with(vec![day_question(6, 3)]);
    assert_eq!(post(&fake, "/q/6/pick/1", CROSS, "").code, 403);
    let foreign = "Origin: http://evil.example\r\n";
    assert_eq!(post(&fake, "/q/6/pick/2", foreign, "").code, 403);
    for path in [
        "/q/6/pick",
        "/q/6/pick/0",
        "/q/6/pick/3",
        "/q/6/pick/1/x",
        "/q/6/pick/01",
    ] {
        assert_eq!(post(&fake, path, SAME, "").code, 404, "{path}");
    }
    assert_eq!(
        allowed(&fake, "GET", "/q/6/pick/1").as_deref(),
        Some("POST")
    );
    assert!(fake.picked_questions().is_empty());
    assert_eq!(fake.waiting_question_ids(), [qid(6)]);
}

// ---- the rules every POST obeys, the paths ---------------------------------------------------

#[test]
fn every_post_is_from_this_site_and_reaches_nothing_otherwise() {
    let fake = fake_with(vec![one_candidate(1, 3)]);
    for path in ["/q/1/drop", "/q/1/yes"] {
        assert_eq!(post(&fake, path, CROSS, "").code, 403, "{path}");
        let foreign = "Origin: http://evil.example\r\n";
        assert_eq!(post(&fake, path, foreign, "").code, 403, "{path}: origin");
    }
    assert!(fake.dropped_questions().is_empty());
    assert!(fake.yes_questions().is_empty());
    assert_eq!(fake.waiting_question_ids(), [qid(1)]);
}

#[test]
fn the_methods_of_each_path_are_listed() {
    let fake = fake_with(vec![one_candidate(1, 3)]);
    assert_eq!(
        allowed(&fake, "POST", "/questions").as_deref(),
        Some("GET, HEAD")
    );
    assert_eq!(allowed(&fake, "POST", "/q/1").as_deref(), Some("GET, HEAD"));
    assert_eq!(
        allowed(&fake, "DELETE", "/q/1/drop").as_deref(),
        Some("GET, HEAD, POST")
    );
    assert_eq!(allowed(&fake, "GET", "/q/1/yes").as_deref(), Some("POST"));
    assert!(fake.dropped_questions().is_empty());
}

#[test]
fn the_paths_of_this_area_are_exactly_its_own() {
    assert_eq!(question_target("/q/7"), Some((qid(7), Action::Show)));
    assert_eq!(question_target("/q/7/drop"), Some((qid(7), Action::Drop)));
    assert_eq!(question_target("/q/7/yes"), Some((qid(7), Action::Yes)));
    assert_eq!(
        question_target("/q/7/pick/1"),
        Some((qid(7), Action::Pick(1)))
    );
    assert_eq!(
        question_target("/q/7/pick/2"),
        Some((qid(7), Action::Pick(2)))
    );
    for path in [
        "/q",
        "/q/",
        "/q/0",
        "/q/07",
        "/q/x",
        "/q/7/",
        "/q/7/answer",
        "/q/7/drop/",
        "/q/7/yes/x",
        "/q/1234567890",
        "/questions/7",
        "/t/7",
    ] {
        assert_eq!(question_target(path), None, "{path}");
    }
}

#[test]
fn the_typed_answer_is_not_built_yet() {
    // The typed answer is a COULD and the core has no event for it: the path answers
    // as any page that does not exist, and no question is touched.
    let fake = fake_with(vec![one_candidate(1, 3)]);
    assert_eq!(post(&fake, "/q/1/answer", SAME, "answer=Yes").code, 404);
    assert_eq!(get(&fake, "/q/1/answer").code, 404);
    assert_eq!(fake.waiting_question_ids(), [qid(1)]);
    assert!(fake.dropped_questions().is_empty());
}

#[test]
fn the_question_list_and_pages_never_show_a_key_or_password() {
    let fake = fake_with(vec![one_candidate(1, 3)]);
    fake.set_key(Some("sk-test-SECRETKEY-123"));
    for target in ["/questions", "/q/1", "/q/1/drop"] {
        assert!(!get(&fake, target).text().contains("SECRETKEY"), "{target}");
    }
}

// --- the edit card ------------------------------------------------------

/// The part of the page from the card's wrapper on.
fn card_of(html: &str) -> &str {
    let at = html.find("<div class=\"cardwrap\"").expect("the card");
    &html[at..]
}

#[test]
fn a_question_opens_in_a_card_over_the_list() {
    let fake = fake_with(vec![one_candidate(1, 1), two_candidates(2, 2)]);
    let answer = get(&fake, "/questions?edit=1");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    let rows = html.find("<ol class=\"rows\">").expect("the list");
    let card = html.find("<div class=\"cardwrap\"").expect("the card");
    assert!(rows < card && card < html.find("</main>").expect("main"));
    let card = card_of(&html);
    assert!(card.contains("<dialog class=\"editcard\" open aria-label=\"Edit entry\">"));
    assert!(card.contains("<h2 class=\"big\">Did you mean Call the dentist?</h2>"));
    // The actions: the yes form, and the drop link to its confirmation.
    assert!(card.contains("action=\"/q/1/yes\""));
    assert!(card.contains("href=\"/q/1/drop\""));
    assert!(card.contains("data-close=\"/questions\""));
    assert!(card.contains("<a class=\"backdrop\" href=\"/questions\""));
    assert!(card.contains("href=\"/questions\" data-close-card>Close</a>"));
    assert!(!card.contains("<script"));
    assert!(!get(&fake, "/questions").text().contains("<dialog"));
}

#[test]
fn a_question_card_that_is_gone_is_a_notice_and_a_bad_number_is_refused() {
    let fake = fake_with(vec![one_candidate(1, 1)]);
    let html = get(&fake, "/questions?edit=99");
    assert_eq!(html.code, 200);
    let html = html.text();
    assert!(html.contains("That question is not waiting any more."));
    assert!(!html.contains("<dialog"));
    for bad in ["abc", "0", "01", "-1", "1x", "", "99999999999"] {
        assert_eq!(
            get(&fake, &format!("/questions?edit={bad}")).code,
            400,
            "{bad:?}"
        );
    }
}

#[test]
fn the_question_card_escapes_what_the_question_holds() {
    let mut hostile = two_candidates(1, 1);
    hostile.text = HOSTILE.to_string();
    let fake = fake_with(vec![hostile]);
    let html = get(&fake, "/questions?edit=1").text();
    assert!(!html.contains(HOSTILE), "{html}");
    assert!(card_of(&html).contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
}
