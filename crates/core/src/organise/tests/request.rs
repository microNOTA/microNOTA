// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The three request bodies byte for byte against hand-written golden files, the context block,
//! the candidates and the hints.
//!
//! A golden file holds `<MODEL>`, `<RULES>` and `<SCHEMA>` where the model id, the developer rules and
//! the schema go (those are tuned by and have their own tests); everything else is the exact
//! text of the body.

use serde_json::Value;

use crate::date::{CivilDate, Clock};
use crate::organise::request::{
    answer, follow_up, hints, hints_of_kinds, keywords, recorded_block, round1, Candidate,
    CandidateSet, Candidates, Context, Pending, Unsendable, ANSWER_RULES, FOLLOW_UP_RULES,
    ROUND1_RULES,
};
use crate::organise::schema::{
    ChangeDraft, ChangeKind, DateOrigin, ANSWER_ROUND, FOLLOW_UP, ROUND1,
};
use crate::params::{
    K_NAME_MAX, K_ORG_OUTPUT_MAX, K_ORG_TRANSCRIPT_MAX, P_EDIT_CANDIDATES, P_HINTS_TOTAL_MAX,
    P_ORG_MODEL, P_TX_HINTS_MAX, P_VOCAB_MAX,
};
use crate::time::{LocalTime, UnixSecs};
use crate::tz::{self, unix_from_civil, TzRule};

const ROUND1_GOLDEN: &str = include_str!("golden/round1.json");
const FOLLOW_UP_GOLDEN: &str = include_str!("golden/follow_up.json");
const ANSWER_GOLDEN: &str = include_str!("golden/answer.json");

const RECORDED: &str =
    "Recorded: Thursday 2026-10-22 09:00 (Europe/Berlin)\nCalendar:\nThu 2026-10-22 (+0)";

fn golden(file: &str, rules: &str, schema: &str) -> String {
    assert!(
        !rules.contains(['"', '\\', '\n']),
        "the rules need no escape"
    );
    assert_eq!(file.matches("<SCHEMA>").count(), 1);
    file.replace("<MODEL>", P_ORG_MODEL)
        .replace("<RULES>", rules)
        .replace("<SCHEMA>", schema)
}

fn berlin() -> TzRule {
    tz::parse(crate::tzdb::rule_text("Europe/Berlin").unwrap()).unwrap()
}

/// Local Berlin time as an instant.
fn berlin_at(month: u8, day: u8, hour: u8, minute: u8) -> UnixSecs {
    let rule = berlin();
    let wall = unix_from_civil(&LocalTime::new(2026, month, day, hour, minute, 0).unwrap());
    let east = rule.offset_at(wall).east_secs;
    UnixSecs::new(wall.get() - i64::from(east))
}

fn strings(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

struct Fixture {
    rule: TzRule,
    projects: Vec<String>,
    tags: Vec<String>,
    spelling: Vec<String>,
    recorded: Option<UnixSecs>,
}

impl Fixture {
    fn new() -> Fixture {
        let projects = strings(&["Haus", "Küche Umbau"]);
        Fixture {
            rule: berlin(),
            spelling: hints(&[] as &[&str], &projects),
            projects,
            tags: strings(&["Gesundheit"]),
            recorded: Some(berlin_at(10, 22, 23, 50)),
        }
    }

    fn ctx(&self) -> Context<'_> {
        Context {
            recorded: self.recorded,
            zone: "Europe/Berlin",
            rule: &self.rule,
            projects: &self.projects,
            tags: &self.tags,
            spelling: &self.spelling,
        }
    }
}

fn user_message(body: &[u8]) -> String {
    let value: Value = serde_json::from_slice(body).unwrap();
    value["input"][1]["content"].as_str().unwrap().to_string()
}

fn d(year: u16, month: u8, day: u8) -> CivilDate {
    CivilDate::new(year, month, day).unwrap()
}

fn task(title: &str, project: Option<&str>, date: Option<CivilDate>) -> Candidate {
    Candidate {
        title: title.into(),
        project: project.map(str::to_string),
        date,
        clock: None,
        event: false,
    }
}

fn open_tasks() -> Vec<Candidate> {
    vec![
        task("Call the dentist", None, Some(d(2026, 10, 23))),
        task("Dentist invoice", Some("Haus"), None),
    ]
}

fn change(kind: ChangeKind, phrase: &str) -> ChangeDraft {
    ChangeDraft {
        kind,
        phrase: phrase.into(),
        all: false,
        new_date: None,
        new_time: None,
        day_part: None,
        weekend: false,
        date_origin: DateOrigin::Unknown,
    }
}

// --- Byte for byte ---------------------------------------------------------------------------

#[test]
fn round_one_is_byte_exact() {
    let fixture = Fixture::new();
    let body = round1(
        &fixture.ctx(),
        "Remind me tomorrow at nine to call the dentist.",
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(body).unwrap(),
        golden(ROUND1_GOLDEN, ROUND1_RULES, ROUND1)
    );
}

#[test]
fn a_follow_up_is_byte_exact() {
    let mut meeting = change(ChangeKind::RescheduleEvent, "the meeting");
    meeting.new_date = Some("2026-10-30".into());
    meeting.new_time = Some("10:00".into());
    let events = [Candidate {
        title: "Team meeting".into(),
        project: None,
        date: Some(d(2026, 10, 29)),
        clock: Clock::new(10, 0),
        event: true,
    }];
    let tasks = open_tasks();
    let body = follow_up(
        RECORDED,
        &[change(ChangeKind::Done, "the dentist task"), meeting],
        &Candidates {
            open_tasks: &tasks,
            events: &events,
            ..Candidates::default()
        },
    );
    assert_eq!(
        String::from_utf8(body).unwrap(),
        golden(FOLLOW_UP_GOLDEN, FOLLOW_UP_RULES, FOLLOW_UP)
    );
}

#[test]
fn an_answer_round_is_byte_exact() {
    let fixture = Fixture::new();
    let mut pending = change(ChangeKind::RescheduleTask, "the dentist task");
    pending.new_date = Some("2026-10-30".into());
    let tasks = open_tasks();
    let body = answer(
        &fixture.ctx(),
        "Which dentist task?",
        Pending::Change(&pending),
        Some((CandidateSet::OpenTasks, &tasks)),
        "The one for Anna.",
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(body).unwrap(),
        golden(ANSWER_GOLDEN, ANSWER_RULES, ANSWER_ROUND)
    );
}

// --- The limits of this memo ---------------------------------------

#[test]
fn round_one_tells_the_model_the_limits_of_this_memo() {
    let fixture = Fixture::new();
    let long = "word ".repeat(3_600);
    let short = "Remind me tomorrow at nine to call the dentist.";
    let long_user = user_message(&round1(&fixture.ctx(), &long).unwrap());
    let short_user = user_message(&round1(&fixture.ctx(), short).unwrap());
    assert_eq!(long.len(), 18_000);
    assert!(long_user.contains("\nLimits: summary 8, tasks 25, events 25, changes 25\n\n"));
    assert!(short_user.contains("\nLimits: summary 3, tasks 10, events 10, changes 10\n\n"));
    // after the user's names, before the transcript; one line each
    for user in [&long_user, &short_user] {
        let at = |needle: &str| user.find(needle).unwrap();
        assert!(at("Spelling:") < at("Limits:") && at("Limits:") < at("\n\n"));
        assert_eq!(user.matches("Limits:").count(), 1);
    }
}

#[test]
fn only_round_one_carries_a_limits_line() {
    let fixture = Fixture::new();
    let answer = answer(
        &fixture.ctx(),
        "q",
        Pending::Text("t"),
        None,
        &"word ".repeat(3_600),
    );
    assert!(!user_message(&answer.unwrap()).contains("Limits:"));
}

// --- The envelope every request shares -------------------------------------------------------

#[test]
fn every_request_is_stateless_strict_and_bounded() {
    let fixture = Fixture::new();
    let bodies = [
        round1(&fixture.ctx(), "x").unwrap(),
        follow_up(
            RECORDED,
            &[change(ChangeKind::Done, "x")],
            &Candidates::default(),
        ),
        answer(&fixture.ctx(), "q", Pending::Text("t"), None, "x").unwrap(),
    ];
    for (body, schema) in bodies.iter().zip([ROUND1, FOLLOW_UP, ANSWER_ROUND]) {
        let value: Value = serde_json::from_slice(body).unwrap();
        assert_eq!(value["model"], P_ORG_MODEL);
        assert_eq!(value["store"], false);
        assert_eq!(value["reasoning"]["effort"], "none");
        assert_eq!(value["max_output_tokens"], K_ORG_OUTPUT_MAX);
        assert_eq!(value["input"][0]["role"], "developer");
        assert_eq!(value["input"][1]["role"], "user");
        let format = &value["text"]["format"];
        assert_eq!(format["type"], "json_schema");
        assert_eq!(format["strict"], true);
        assert_eq!(
            format["schema"],
            serde_json::from_str::<Value>(schema).unwrap()
        );
    }
}

#[test]
fn the_static_part_comes_before_the_part_that_differs() {
    let fixture = Fixture::new();
    let a = round1(&fixture.ctx(), "first memo").unwrap();
    let b = round1(&fixture.ctx(), "a different one").unwrap();
    let text = String::from_utf8(a.clone()).unwrap();
    let static_end = text.find("\"role\":\"user\"").unwrap();
    assert_eq!(a[..static_end], b[..static_end]);
    assert!(text.find("developer").unwrap() < static_end);
}

#[test]
fn the_rules_say_what_the_schema_cannot() {
    for rules in [ROUND1_RULES, FOLLOW_UP_RULES] {
        assert!(rules.contains("Never guess") || rules.contains("never invent"));
    }
    for rules in [ROUND1_RULES, ANSWER_RULES] {
        assert!(rules.contains("never against today"));
    }
}

#[test]
fn the_rules_say_what_schema_3_says_of_dates_deletes_and_several_numbers() {
    for word in [
        "null date",
        "day_part",
        "weekend to true",
        "kind delete",
        "set all to true",
        "is the first Tuesday after the recording day",
        "give the time and leave day_part null",
        "'remind me tomorrow') is complete",
    ] {
        assert!(ROUND1_RULES.contains(word), "{word}");
    }
    for word in [
        "as matches",
        "A change marked 'all' needs no question",
        "give all their numbers as matches and set clear to true",
        "relative to the Recorded line",
        "matches and possible are empty",
    ] {
        assert!(FOLLOW_UP_RULES.contains(word), "{word}");
    }
    for word in ["matches", "several", "null date"] {
        assert!(ANSWER_RULES.contains(word), "{word}");
    }
    for rules in [ROUND1_RULES, FOLLOW_UP_RULES, ANSWER_RULES] {
        assert!(!rules.contains("match is null"), "the old wording is gone");
        assert!(!rules.contains(" as match "), "the old wording is gone");
    }
}

// --- The context block -----------------------------------------------------------------------

#[test]
fn the_calendar_runs_from_two_days_before_to_fourteen_after_with_weekdays() {
    let fixture = Fixture::new();
    let message = user_message(&round1(&fixture.ctx(), "x").unwrap());
    let lines: Vec<&str> = message.lines().collect();
    assert_eq!(lines[0], "Recorded: Thu 2026-10-22 23:50 (Europe/Berlin)");
    assert_eq!(lines[1], "Calendar:");
    let days = &lines[2..19];
    assert_eq!(days.len(), 17);
    assert_eq!(days[0], "Tue 2026-10-20 (-2)");
    assert_eq!(days[2], "Thu 2026-10-22 (+0)");
    assert_eq!(days[16], "Thu 2026-11-05 (+14)");
    assert_eq!(lines[19], "Projects: Haus, Küche Umbau");
    assert_eq!(lines[21], "Spelling: microNOTA, Nota, Haus, Küche Umbau");
}

#[test]
fn a_memo_recorded_just_after_midnight_is_dated_by_the_local_day() {
    let mut fixture = Fixture::new();
    fixture.recorded = Some(berlin_at(10, 23, 0, 10));
    let message = user_message(&round1(&fixture.ctx(), "x").unwrap());
    assert!(
        message.starts_with("Recorded: Fri 2026-10-23 00:10 (Europe/Berlin)\n"),
        "{message}"
    );
    assert!(message.contains("\nThu 2026-10-22 (-1)\n"));
    assert!(message.contains("\nFri 2026-10-23 (+0)\n"));
}

#[test]
fn the_calendar_crosses_the_change_to_winter_time_by_dates() {
    let mut fixture = Fixture::new();
    fixture.recorded = Some(berlin_at(10, 24, 12, 0));
    let message = user_message(&round1(&fixture.ctx(), "x").unwrap());
    assert!(message.contains("\nSun 2026-10-25 (+1)\nMon 2026-10-26 (+2)\n"));
}

#[test]
fn an_unset_clock_sends_unknown_and_no_calendar() {
    let mut fixture = Fixture::new();
    fixture.recorded = None;
    let message = user_message(&round1(&fixture.ctx(), "Buy milk").unwrap());
    assert_eq!(
        message,
        "Recorded: unknown\nProjects: Haus, Küche Umbau\nTags: Gesundheit\nSpelling: microNOTA, Nota, Haus, Küche Umbau\nLimits: summary 3, tasks 10, events 10, changes 10\n\nBuy milk"
    );
    let message =
        user_message(&answer(&fixture.ctx(), "Q?", Pending::Text("T"), None, "A").unwrap());
    assert!(
        message.starts_with("Recorded: unknown\n\nQuestion: Q?"),
        "{message}"
    );
    assert!(!message.contains("Calendar"));
}

#[test]
fn the_devices_own_question_is_told_to_the_model_in_its_words() {
    let fixture = Fixture::new();
    let message =
        user_message(&answer(&fixture.ctx(), "", Pending::Text("T"), None, "The call").unwrap());
    assert!(
        message.contains("\n\nQuestion: Which one did you mean?\nWaiting for: T"),
        "{message}"
    );
    let message =
        user_message(&answer(&fixture.ctx(), "Which?", Pending::Text("T"), None, "A").unwrap());
    assert!(message.contains("Question: Which?\n"), "{message}");
}

#[test]
fn no_names_say_none_and_a_name_cannot_break_its_line() {
    let mut fixture = Fixture::new();
    fixture.projects = vec![];
    fixture.tags = strings(&["a\nb", &"x".repeat(100)]);
    let message = user_message(&round1(&fixture.ctx(), "x").unwrap());
    assert!(message.contains("\nProjects: (none)\n"));
    let tags = message.lines().find(|l| l.starts_with("Tags:")).unwrap();
    assert_eq!(tags, format!("Tags: a b, {}", "x".repeat(K_NAME_MAX)));
}

#[test]
fn a_transcript_with_quotes_newlines_and_umlauts_survives_the_json() {
    let fixture = Fixture::new();
    let transcript = "Sie sagte \"ja\"\nund \\ weiter \u{1}: Küche, 買い物 😀";
    let body = round1(&fixture.ctx(), transcript).unwrap();
    assert!(user_message(&body).ends_with(&format!("\n\n{transcript}")));
}

#[test]
fn round_one_has_no_place_for_a_task_or_an_event() {
    let fixture = Fixture::new();
    let message = user_message(&round1(&fixture.ctx(), "x").unwrap());
    for heading in ["Open tasks", "Done tasks", "Events", "Candidates"] {
        assert!(!message.contains(heading), "{heading}");
    }
}

// --- The transcript's limits -----------------------------------------------------------------

#[test]
fn an_empty_or_too_long_transcript_is_not_sent() {
    let fixture = Fixture::new();
    for text in ["", "  \n\t "] {
        assert_eq!(round1(&fixture.ctx(), text), Err(Unsendable::NoTranscript));
        assert_eq!(
            answer(&fixture.ctx(), "q", Pending::Text("t"), None, text),
            Err(Unsendable::NoTranscript)
        );
    }
    let longest = "a".repeat(K_ORG_TRANSCRIPT_MAX.get() as usize);
    assert!(round1(&fixture.ctx(), &longest).is_ok());
    assert_eq!(
        round1(&fixture.ctx(), &format!("{longest}a")),
        Err(Unsendable::TooLong)
    );
}

// --- Candidates ------------------------------------------------------------------------------

#[test]
fn a_follow_up_names_only_the_lists_its_changes_need() {
    let tasks = open_tasks();
    let done = [task("Old job", Some("Haus"), Some(d(2026, 10, 1)))];
    let all = Candidates {
        open_tasks: &tasks,
        done_tasks: &done,
        events: &[],
        items: &[],
    };
    let text = |kinds: &[ChangeKind]| {
        let changes: Vec<ChangeDraft> = kinds.iter().map(|k| change(*k, "x")).collect();
        user_message(&follow_up(RECORDED, &changes, &all))
    };
    let reopen = text(&[ChangeKind::Reopen]);
    assert!(reopen.contains("Done tasks:\n1. Old job · Haus · due 2026-10-01"));
    assert!(!reopen.contains("Open tasks:"));
    let both = text(&[ChangeKind::Done, ChangeKind::RescheduleTask]);
    assert_eq!(
        both.matches("Open tasks:").count(),
        1,
        "shared, not repeated"
    );
    assert!(both.contains("\n0. done · \"x\" · open tasks\n1. reschedule_task"));
    let events = text(&[ChangeKind::RescheduleEvent]);
    assert!(events.ends_with("Events: (none)"), "{events}");
}

#[test]
fn candidates_are_numbered_from_one_and_never_carry_an_id() {
    let tasks = open_tasks();
    let message = user_message(&follow_up(
        RECORDED,
        &[change(ChangeKind::Done, "x")],
        &Candidates {
            open_tasks: &tasks,
            ..Candidates::default()
        },
    ));
    assert!(message.contains(
        "\n1. Call the dentist · Inbox · due 2026-10-23\n2. Dentist invoice · Haus · no date"
    ));
    assert!(!message.to_lowercase().contains("id"), "{message}");
}

#[test]
fn a_candidate_line_stays_one_line_and_a_due_time_is_shown() {
    let tasks = [Candidate {
        title: "Line one\nline two\r\n".into(),
        project: Some("A\nB".into()),
        date: Some(d(2026, 10, 23)),
        clock: Clock::new(9, 5),
        event: false,
    }];
    let message = user_message(&follow_up(
        RECORDED,
        &[change(ChangeKind::Done, "say \"hi\"\nnow")],
        &Candidates {
            open_tasks: &tasks,
            ..Candidates::default()
        },
    ));
    assert!(
        message.contains("0. done · \"say 'hi' now\" · open tasks\n"),
        "{message}"
    );
    assert!(message.ends_with("1. Line one line two · A B · due 2026-10-23 09:05"));
}

#[test]
fn at_most_the_most_candidates_are_sent_in_the_order_given() {
    let tasks: Vec<Candidate> = (0..P_EDIT_CANDIDATES + 50)
        .map(|n| task(&format!("Task {n}"), None, None))
        .collect();
    let candidates = Candidates {
        open_tasks: &tasks,
        ..Candidates::default()
    };
    let message = user_message(&follow_up(
        RECORDED,
        &[change(ChangeKind::Done, "x")],
        &candidates,
    ));
    let last = format!("{P_EDIT_CANDIDATES}. Task {}", P_EDIT_CANDIDATES - 1);
    assert!(
        message.ends_with(&format!("{last} · Inbox · no date")),
        "{}",
        &message[message.len() - 60..]
    );
    assert!(!message.contains(&format!("{}. ", P_EDIT_CANDIDATES + 1)));
    let fixture = Fixture::new();
    let message = user_message(
        &answer(
            &fixture.ctx(),
            "q",
            Pending::Text("t"),
            Some((CandidateSet::OpenTasks, &tasks)),
            "a",
        )
        .unwrap(),
    );
    assert!(message.contains(&format!("\n{P_EDIT_CANDIDATES}. Task ")));
    assert!(!message.contains(&format!("\n{}. Task ", P_EDIT_CANDIDATES + 1)));
}

#[test]
fn an_event_candidate_shows_its_start_and_a_missing_one_says_so() {
    let events = [
        Candidate {
            title: "Dentist".into(),
            project: Some("ignored".into()),
            date: Some(d(2026, 10, 27)),
            clock: Clock::new(8, 30),
            event: true,
        },
        task("Open end", None, None),
    ];
    let message = user_message(&follow_up(
        RECORDED,
        &[change(ChangeKind::RescheduleEvent, "x")],
        &Candidates {
            events: &events,
            ..Candidates::default()
        },
    ));
    assert!(message.ends_with("Events:\n1. Dentist · 2026-10-27 08:30\n2. Open end · no date"));
}

#[test]
fn an_answer_round_without_candidates_has_no_list() {
    let fixture = Fixture::new();
    let message = user_message(
        &answer(
            &fixture.ctx(),
            "Until when does it repeat?",
            Pending::Text("Water the plants, every Monday, no end"),
            None,
            "until Christmas",
        )
        .unwrap(),
    );
    assert!(message.contains(
        "Question: Until when does it repeat?\nWaiting for: Water the plants, every Monday, no end\n\nAnswer:\nuntil Christmas"
    ));
}

// --- The hints for transcription -------------------------------------------------------------

#[test]
fn hints_lose_the_characters_the_service_rejects() {
    assert_eq!(
        keywords(&["Haus <Umbau>", "Küche\r\nUmbau", "  Garten  "]),
        ["Haus Umbau", "KücheUmbau", "Garten"]
    );
}

#[test]
fn empty_hints_are_skipped_and_do_not_count() {
    let names: Vec<String> = ["", "<>", " ", "\n", "Haus", "  "]
        .iter()
        .map(|n| n.to_string())
        .collect();
    assert_eq!(keywords(&names), ["Haus"]);
    let none: [&str; 0] = [];
    assert!(keywords(&none).is_empty());
}

#[test]
fn at_most_fifty_keywords_in_the_order_given_each_cut_to_the_name_length() {
    let names: Vec<String> = (0..P_HINTS_TOTAL_MAX + 5)
        .map(|n| format!("P{n}"))
        .collect();
    let hints = keywords(&names);
    assert_eq!(hints.len(), P_HINTS_TOTAL_MAX);
    assert_eq!(hints.first().map(String::as_str), Some("P0"));
    assert_eq!(hints.last().map(|h| h.as_str()), Some("P49"));
    let long = ["ü".repeat(K_NAME_MAX + 10)];
    assert_eq!(keywords(&long)[0].chars().count(), K_NAME_MAX);
    let blanks_first: Vec<String> = std::iter::repeat_n("<>".to_string(), 60)
        .chain(["Haus".to_string()])
        .collect();
    assert_eq!(keywords(&blanks_first), ["Haus"]);
}

#[test]
fn the_hints_are_the_product_the_vocabulary_and_the_projects_in_that_order() {
    assert_eq!(
        hints(&["Vikunja", "E-Ink"], &["microNOTA"]),
        ["microNOTA", "Nota", "Vikunja", "E-Ink"]
    );
    assert_eq!(
        hints(&["Vikunja"], &["Haus", "Küche Umbau"]),
        ["microNOTA", "Nota", "Vikunja", "Haus", "Küche Umbau"]
    );
    let none: [&str; 0] = [];
    assert_eq!(hints(&none, &none), ["microNOTA", "Nota"]);
}

#[test]
fn the_kinds_count_what_was_kept_of_each() {
    let (names, kinds) = hints_of_kinds(
        &["nota", "Vikunja", "E-Ink"],
        &["vikunja", "Haus", "<>"],
        &[] as &[&str],
    );
    assert_eq!(names, ["microNOTA", "Nota", "Vikunja", "E-Ink", "Haus"]);
    assert_eq!(
        (kinds.product, kinds.vocab, kinds.projects),
        (2, 2, 1),
        "a dropped duplicate counts for no kind"
    );
}

/// the aliases follow every project name, are counted apart, and a
/// duplicate of a name or an earlier alias is dropped.
#[test]
fn the_aliases_follow_the_project_names_and_the_cut_takes_them_first() {
    let (names, kinds) = hints_of_kinds(
        &["Vikunja"],
        &["microNOTA", "Haus"],
        &["Nota project", "haus", "Büro", "BÜRO"],
    );
    assert_eq!(
        names,
        [
            "microNOTA",
            "Nota",
            "Vikunja",
            "Haus",
            "Nota project",
            "Büro"
        ],
        "the first spelling stays; a name apart from case is dropped"
    );
    assert_eq!(
        (kinds.product, kinds.vocab, kinds.projects, kinds.aliases),
        (2, 1, 1, 2),
        "microNOTA is a product name already"
    );
    let vocab: Vec<String> = (0..P_VOCAB_MAX).map(|n| format!("W{n}")).collect();
    let projects: Vec<String> = (0..10).map(|n| format!("P{n}")).collect();
    let aliases: Vec<String> = (0..20).map(|n| format!("A{n}")).collect();
    let (names, kinds) = hints_of_kinds(&vocab, &projects, &aliases);
    assert_eq!(names.len(), P_HINTS_TOTAL_MAX);
    assert_eq!(kinds.projects, 10, "every name is kept");
    assert_eq!(
        kinds.aliases as usize,
        P_HINTS_TOTAL_MAX - 2 - P_VOCAB_MAX - 10
    );
    assert_eq!(
        names.last().map(String::as_str),
        Some("A7"),
        "the tail goes"
    );
    assert_eq!(
        hints(&vocab, &projects)[..2 + P_VOCAB_MAX + 10],
        names[..2 + P_VOCAB_MAX + 10],
        "`hints` is the same without the aliases"
    );
}

#[test]
fn a_hint_that_repeats_an_earlier_one_apart_from_case_is_dropped() {
    assert_eq!(
        hints(
            &["nota", "Vikunja", "vikunja"],
            &["VIKUNJA", "MicroNota", "Haus"]
        ),
        ["microNOTA", "Nota", "Vikunja", "Haus"],
        "the first spelling stays, the product's before the user's"
    );
    assert_eq!(
        hints(&["Haus <A>", "Haus A"], &["haus a"]),
        ["microNOTA", "Nota", "Haus A"]
    );
}

#[test]
fn the_hints_are_cleaned_as_the_keywords_are() {
    assert_eq!(
        hints(
            &["a\r\nb", "<>", "  ", "x<y>"],
            &["\n", &"ü".repeat(K_NAME_MAX + 5)]
        ),
        ["microNOTA", "Nota", "ab", "xy", &"ü".repeat(K_NAME_MAX)]
    );
}

#[test]
fn at_most_twenty_projects_and_fifty_names_in_all_the_projects_cut_first() {
    let projects: Vec<String> = (0..P_TX_HINTS_MAX + 5).map(|n| format!("P{n}")).collect();
    let none: [&str; 0] = [];
    let got = hints(&none, &projects);
    assert_eq!(got.len(), 2 + P_TX_HINTS_MAX);
    assert_eq!(got.last().map(String::as_str), Some("P19"));

    let vocab: Vec<String> = (0..P_VOCAB_MAX).map(|n| format!("W{n}")).collect();
    let got = hints(&vocab, &projects);
    assert_eq!(got.len(), P_HINTS_TOTAL_MAX);
    assert_eq!(&got[..2], ["microNOTA", "Nota"]);
    assert_eq!(&got[2..2 + P_VOCAB_MAX], vocab.as_slice());
    assert_eq!(
        got.last().map(String::as_str),
        Some("P17"),
        "the projects lose the tail"
    );
}

#[test]
fn a_dropped_duplicate_does_not_use_up_the_cap() {
    let vocab: Vec<String> = (0..P_VOCAB_MAX).map(|n| format!("W{n}")).collect();
    let projects: Vec<String> = ["w0", "nota", "Haus"]
        .iter()
        .map(|n| n.to_string())
        .collect();
    let got = hints(&vocab, &projects);
    assert_eq!(got.len(), 2 + P_VOCAB_MAX + 1);
    assert_eq!(got.last().map(String::as_str), Some("Haus"));
}

#[test]
fn round_ones_spelling_line_holds_the_hints_and_the_follow_up_has_none() {
    let mut fixture = Fixture::new();
    fixture.spelling = hints(&["Vikunja", "E-Ink"], &fixture.projects);
    let message = user_message(&round1(&fixture.ctx(), "x").unwrap());
    let line = message
        .lines()
        .find(|l| l.starts_with("Spelling:"))
        .unwrap();
    assert_eq!(
        line,
        "Spelling: microNOTA, Nota, Vikunja, E-Ink, Haus, Küche Umbau"
    );
    assert!(
        message.contains("\nProjects: Haus, Küche Umbau\n"),
        "filing keeps its line"
    );
    assert!(!user_message(&follow_up(
        &recorded_block(&fixture.ctx()),
        &[],
        &Candidates::default()
    ))
    .contains("Spelling"));
    fixture.spelling = vec![];
    let message = user_message(&round1(&fixture.ctx(), "x").unwrap());
    assert!(message
        .contains("\nSpelling: (none)\nLimits: summary 3, tasks 10, events 10, changes 10\n\nx"));
}
