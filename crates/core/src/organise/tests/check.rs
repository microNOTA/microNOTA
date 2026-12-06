// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The seven steps of the check, one group of tests each, and the property that no date is invented
//! or moved.

use proptest::prelude::*;

use crate::agenda::series::Rule;
use crate::date::{CivilDate, Clock, LocalDateTime};
use crate::organise::answer::check::{
    check, CheckCtx, Checked, EventEnd, ItemRef, MissingQuestion, NoteKind, Pending, QuestionKind,
    ReminderSpec,
};
use crate::organise::answer::OrgOutcome;
use crate::organise::dayparts::Defaults;
use crate::organise::limits::Limits;
use crate::organise::schema::{
    ChangeDraft, ChangeKind, DateOrigin, DayName, DayPartName, EventDraft, ReminderDraft,
    RepeatDraft, RepeatUnit, Round1, TaskDraft,
};
use crate::params::{
    K_NAME_MAX, K_TEXT_MAX, P_ITEMS_MAX, P_ORG_TITLE_MAX, P_QST_MAX, P_QST_PER_MEMO, P_SUMMARY_MAX,
};
use crate::time::Millis;

fn d(year: u16, month: u8, day: u8) -> CivilDate {
    CivilDate::new(year, month, day).unwrap()
}

fn c(hour: u8, minute: u8) -> Clock {
    Clock::new(hour, minute).unwrap()
}

fn s(text: &str) -> Option<String> {
    Some(text.to_string())
}

struct Fx {
    recorded: Option<LocalDateTime>,
    projects: Vec<String>,
    aliases: Vec<(String, String)>,
    parents: Vec<(String, String)>,
    tags: Vec<String>,
    project_slots: usize,
    tag_slots: usize,
    waiting: usize,
    defaults: Defaults,
    limits: Limits,
}

impl Fx {
    /// Recorded on Thursday 2026-10-22 at 23:50.
    fn new() -> Fx {
        Fx {
            recorded: Some(LocalDateTime {
                date: d(2026, 10, 22),
                clock: c(23, 50),
            }),
            projects: vec!["Haus".into(), "Küche Umbau".into()],
            aliases: Vec::new(),
            parents: Vec::new(),
            tags: vec!["Gesundheit".into()],
            project_slots: 5,
            tag_slots: 5,
            waiting: 0,
            defaults: Defaults::default(),
            limits: Limits::SHORT,
        }
    }

    fn run(&self, draft: Round1) -> Checked {
        self.try_run(draft)
            .expect("every question the draft needs has the model's text")
    }

    fn try_run(&self, draft: Round1) -> Result<Checked, MissingQuestion> {
        check(
            draft,
            &CheckCtx {
                recorded: self.recorded,
                projects: &self.projects,
                project_aliases: &self.aliases,
                project_parents: &self.parents,
                tags: &self.tags,
                project_slots: self.project_slots,
                tag_slots: self.tag_slots,
                questions_waiting: self.waiting,
                defaults: self.defaults,
            },
            self.limits,
        )
    }
}

fn memo() -> Round1 {
    Round1 {
        language: "en".into(),
        title: "Memo".into(),
        summary: vec![],
        tags: vec![],
        people: vec![],
        projects: vec![],
        events: vec![],
        tasks: vec![],
        changes: vec![],
    }
}

fn task(title: &str) -> TaskDraft {
    TaskDraft {
        title: title.into(),
        description: None,
        project: None,
        tags: vec![],
        priority: 0,
        due_date: None,
        due_time: None,
        day_part: None,
        weekend: false,
        date_phrase: None,
        date_origin: DateOrigin::Unknown,
        reminders: vec![],
        repeat: None,
    }
}

fn due(title: &str, date: &str, origin: DateOrigin) -> TaskDraft {
    TaskDraft {
        due_date: s(date),
        date_origin: origin,
        ..task(title)
    }
}

fn event(title: &str) -> EventDraft {
    EventDraft {
        title: title.into(),
        start_date: None,
        start_time: None,
        day_part: None,
        weekend: false,
        end_date: None,
        end_time: None,
        length_minutes: None,
        place: None,
        people: vec![],
        notes: None,
        date_phrase: None,
        date_origin: DateOrigin::Unknown,
        reminders: vec![],
    }
}

fn at(title: &str, date: &str, time: Option<&str>) -> EventDraft {
    EventDraft {
        start_date: s(date),
        start_time: time.and_then(s),
        date_origin: DateOrigin::Explicit,
        ..event(title)
    }
}

fn reminder() -> ReminderDraft {
    ReminderDraft {
        at_date: None,
        at_time: None,
        day_part: None,
        weekend: false,
        before_minutes: None,
        phrase: s("remind me"),
        question: s("When shall I remind you?"),
    }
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

fn with_task(t: TaskDraft) -> Round1 {
    Round1 {
        tasks: vec![t],
        ..memo()
    }
}

fn with_event(e: EventDraft) -> Round1 {
    Round1 {
        events: vec![e],
        ..memo()
    }
}

fn kinds(checked: &Checked) -> Vec<NoteKind> {
    checked.notes.iter().map(|n| n.kind).collect()
}

// --- Step 1: lengths and counts -----------------------------------------------------------------

#[test]
fn a_clean_answer_passes_unchanged_without_notes() {
    let draft = Round1 {
        title: "Dentist".into(),
        summary: vec!["a".into(), "b".into()],
        people: vec!["Anna".into()],
        ..memo()
    };
    let checked = Fx::new().run(draft);
    assert_eq!(checked.title, "Dentist");
    assert_eq!(checked.summary, ["a", "b"]);
    assert_eq!(checked.people, ["Anna"]);
    assert_eq!(checked.language, "en");
    assert!(checked.notes.is_empty());
}

#[test]
fn a_long_title_is_cut_to_the_title_limit_and_noted() {
    let draft = Round1 {
        title: "ä".repeat(P_ORG_TITLE_MAX + 7),
        ..memo()
    };
    let checked = Fx::new().run(draft);
    assert_eq!(checked.title.chars().count(), P_ORG_TITLE_MAX);
    assert_eq!(kinds(&checked), [NoteKind::Cut]);
    let exact = Fx::new().run(Round1 {
        title: "x".repeat(P_ORG_TITLE_MAX),
        ..memo()
    });
    assert!(exact.notes.is_empty());
}

#[test]
fn the_two_titles_of_the_field_report_end_at_a_word_and_are_noted_as_cut() {
    // stored as "…Weboberfläch" and "…konsoli" before the title cut changed
    for (title, stored) in [
        (
            "Verarbeitungsstatus auf der Weboberfläche anzeigen",
            "Verarbeitungsstatus auf der\u{2026}",
        ),
        (
            "Lambert antworten und Unterlagen konsolidieren",
            "Lambert antworten und Unterlagen\u{2026}",
        ),
    ] {
        let checked = Fx::new().run(Round1 {
            title: title.into(),
            ..memo()
        });
        assert_eq!(checked.title, stored);
        assert_eq!(kinds(&checked), [NoteKind::Cut]);
    }
}

#[test]
fn a_title_of_52_characters_is_stored_ending_at_a_word_within_the_limit() {
    let title = "Home Assistant Schalter und Flurlampe sauber anlegen";
    assert_eq!(title.chars().count(), 52);
    let checked = Fx::new().run(Round1 {
        title: title.into(),
        ..memo()
    });
    assert_eq!(
        checked.title,
        "Home Assistant Schalter und Flurlampe\u{2026}"
    );
    assert!(checked.title.chars().count() <= P_ORG_TITLE_MAX);
}

#[test]
fn a_project_name_over_the_name_limit_is_cut_at_a_word() {
    let name = "Tattoo Planungs App fuer den Instagram Klon von Anna";
    let checked = Fx::new().run(Round1 {
        projects: vec![name.into()],
        ..memo()
    });
    assert_eq!(
        checked.projects[0].name,
        "Tattoo Planungs App fuer den Instagram\u{2026}"
    );
}

#[test]
fn the_summary_keeps_the_first_bullets_skips_empty_ones_and_cuts_each_to_the_text_limit() {
    let draft = Round1 {
        summary: vec![
            "one".into(),
            "  ".into(),
            "two".into(),
            "x".repeat(K_TEXT_MAX + 1),
            "four".into(),
        ],
        ..memo()
    };
    let checked = Fx::new().run(draft);
    assert_eq!(checked.summary.len(), P_SUMMARY_MAX);
    assert_eq!(checked.summary[2].chars().count(), K_TEXT_MAX);
    assert_eq!(
        kinds(&checked),
        [NoteKind::Cut, NoteKind::Cut],
        "the long bullet and the fourth"
    );
}

#[test]
fn a_long_memo_keeps_what_the_short_limits_cut_and_still_notes_a_cut() {
    // 7 bullets and 20 tasks stay whole at the long limits, 30 tasks keep 25
    let mut fx = Fx::new();
    fx.limits = Limits::of(18_000);
    let draft = Round1 {
        summary: (0..7).map(|n| format!("bullet {n}")).collect(),
        tasks: (0..20).map(|n| task(&format!("T{n}"))).collect(),
        ..memo()
    };
    let checked = fx.run(draft);
    assert_eq!((checked.summary.len(), checked.tasks.len()), (7, 20));
    assert!(checked.notes.is_empty(), "{:?}", checked.notes);

    let draft = Round1 {
        summary: (0..9).map(|n| format!("bullet {n}")).collect(),
        tasks: (0..30).map(|n| task(&format!("T{n}"))).collect(),
        events: (0..26).map(|n| event(&format!("E{n}"))).collect(),
        changes: (0..27)
            .map(|n| change(ChangeKind::Done, &format!("C{n}")))
            .collect(),
        ..memo()
    };
    let checked = fx.run(draft);
    assert_eq!(checked.summary.len(), 8);
    assert_eq!(
        (
            checked.tasks.len(),
            checked.events.len(),
            checked.changes.len()
        ),
        (25, 25, 25)
    );
    assert_eq!(checked.tasks[24].title, "T24");
    let mut cuts: Vec<(usize, &str)> = checked
        .notes
        .iter()
        .map(|n| (n.count, n.subject.as_str()))
        .collect();
    cuts.sort();
    assert_eq!(
        cuts,
        [(1, "events"), (1, "summary"), (2, "changes"), (5, "tasks")]
    );
}

#[test]
fn a_memo_in_between_gets_the_limits_of_its_length() {
    let mut fx = Fx::new();
    fx.limits = Limits::of(3_600);
    let draft = Round1 {
        summary: (0..5).map(|n| format!("bullet {n}")).collect(),
        tasks: (0..14).map(|n| task(&format!("T{n}"))).collect(),
        ..memo()
    };
    let checked = fx.run(draft);
    assert_eq!((checked.summary.len(), checked.tasks.len()), (4, 13));
}

#[test]
fn text_is_one_line_and_names_are_cut_to_the_name_limit() {
    let draft = Round1 {
        title: "a\nb\tc\u{0}".into(),
        people: vec!["x".repeat(K_NAME_MAX + 5)],
        tags: vec!["t\nag".into()],
        ..memo()
    };
    let checked = Fx::new().run(draft);
    assert_eq!(checked.title, "a b c");
    assert_eq!(checked.people[0].chars().count(), K_NAME_MAX);
    assert_eq!(checked.tags[0].name, "t ag");
}

#[test]
fn more_than_the_most_tasks_and_events_are_cut_and_the_cut_is_noted() {
    let draft = Round1 {
        tasks: (0..P_ITEMS_MAX + 3)
            .map(|n| task(&format!("T{n}")))
            .collect(),
        events: (0..P_ITEMS_MAX + 1)
            .map(|n| event(&format!("E{n}")))
            .collect(),
        changes: (0..P_ITEMS_MAX + 2)
            .map(|n| change(ChangeKind::Done, &format!("C{n}")))
            .collect(),
        ..memo()
    };
    let checked = Fx::new().run(draft);
    assert_eq!(checked.tasks.len(), P_ITEMS_MAX);
    assert_eq!(checked.events.len(), P_ITEMS_MAX);
    assert_eq!(checked.changes.len(), P_ITEMS_MAX);
    assert_eq!(
        checked.tasks[P_ITEMS_MAX - 1].title,
        format!("T{}", P_ITEMS_MAX - 1)
    );
    let cuts: Vec<(usize, &str)> = checked
        .notes
        .iter()
        .filter(|n| n.kind == NoteKind::ItemsCut)
        .map(|n| (n.count, n.subject.as_str()))
        .collect();
    assert_eq!(cuts, [(3, "tasks"), (1, "events"), (2, "changes")]);
}

#[test]
fn priority_is_clamped_to_zero_through_five() {
    for (given, expected) in [
        (0, 0),
        (3, 3),
        (5, 5),
        (6, 5),
        (900, 5),
        (-1, 0),
        (i64::MIN, 0),
        (i64::MAX, 5),
    ] {
        let checked = Fx::new().run(with_task(TaskDraft {
            priority: given,
            ..task("T")
        }));
        assert_eq!(checked.tasks[0].priority, expected, "{given}");
        let noted = kinds(&checked).contains(&NoteKind::PriorityClamped);
        assert_eq!(noted, given != i64::from(expected), "{given}");
    }
}

#[test]
fn a_task_or_event_without_a_title_is_dropped_and_noted() {
    let draft = Round1 {
        tasks: vec![task("  "), task("Keep")],
        events: vec![event("\n")],
        ..memo()
    };
    let checked = Fx::new().run(draft);
    assert_eq!(checked.tasks.len(), 1);
    assert!(checked.events.is_empty());
    assert_eq!(kinds(&checked), [NoteKind::Untitled, NoteKind::Untitled]);
}

#[test]
fn a_language_tag_that_is_not_one_becomes_und() {
    for (given, expected) in [
        ("de", "de"),
        (" pt-BR ", "pt-BR"),
        ("German", "German"),
        ("", "und"),
        ("d", "und"),
        ("de_DE", "und"),
        ("1x", "und"),
        ("a b", "und"),
    ] {
        let checked = Fx::new().run(Round1 {
            language: given.into(),
            ..memo()
        });
        assert_eq!(checked.language, expected, "{given:?}");
    }
}

// --- Step 2: dates --------------------------------------------------------------------------------

fn only_due(fx: &Fx, t: TaskDraft) -> crate::organise::answer::check::Dated {
    fx.run(with_task(t)).tasks.remove(0).due
}

#[test]
fn a_date_that_stands_keeps_its_origin_phrase_and_time() {
    let t = TaskDraft {
        due_time: s("09:00"),
        date_phrase: s("tomorrow at nine"),
        ..due("T", "2026-10-23", DateOrigin::Relative)
    };
    let dated = only_due(&Fx::new(), t);
    assert_eq!(dated.date, Some(d(2026, 10, 23)));
    assert_eq!(dated.clock, Some(c(9, 0)));
    assert_eq!(dated.origin, DateOrigin::Relative);
    assert_eq!(dated.phrase.as_deref(), Some("tomorrow at nine"));
}

#[test]
fn a_date_that_does_not_exist_is_dropped_with_the_phrase_kept_and_origin_none() {
    for bad in [
        "2026-02-30",
        "2026-13-01",
        "2026-10-9",
        "26-10-09",
        "tomorrow",
        "",
        "2026-10-23 ",
        "0000-01-01",
    ] {
        let t = TaskDraft {
            date_phrase: s("soon"),
            ..due("T", bad, DateOrigin::Explicit)
        };
        let fx = Fx::new();
        let checked = fx.run(with_task(t));
        let dated = &checked.tasks[0].due;
        assert_eq!(dated.date, None, "{bad:?}");
        assert_eq!(dated.origin, DateOrigin::Unknown, "{bad:?}");
        assert_eq!(dated.phrase.as_deref(), Some("soon"), "{bad:?}");
        assert!(
            checked.questions.is_empty(),
            "an unsure date is not a question"
        );
        assert_eq!(kinds(&checked), [NoteKind::DateDropped], "{bad:?}");
    }
}

#[test]
fn a_time_outside_the_day_drops_the_date_with_it() {
    for bad in ["24:00", "09:60", "9:00", "noon", "", "12:00:00"] {
        let t = TaskDraft {
            due_time: s(bad),
            ..due("T", "2026-10-23", DateOrigin::Explicit)
        };
        let dated = only_due(&Fx::new(), t);
        assert_eq!(dated.date, None, "{bad:?}");
        assert_eq!(dated.clock, None, "{bad:?}");
    }
    let edge = TaskDraft {
        due_time: s("23:59"),
        ..due("T", "2026-10-23", DateOrigin::Explicit)
    };
    assert_eq!(only_due(&Fx::new(), edge).clock, Some(c(23, 59)));
}

#[test]
fn a_time_without_a_date_and_without_a_recording_time_is_dropped() {
    let mut fx = Fx::new();
    fx.recorded = None;
    let t = TaskDraft {
        due_time: s("09:00"),
        date_origin: DateOrigin::Relative,
        ..task("T")
    };
    let checked = fx.run(with_task(t));
    let dated = &checked.tasks[0].due;
    assert_eq!((dated.date, dated.clock), (None, None));
    assert_eq!(kinds(&checked), [NoteKind::DateDropped]);
}

#[test]
fn origin_none_drops_a_date_and_a_date_without_origin_is_never_trusted() {
    let dated = only_due(&Fx::new(), due("T", "2026-10-23", DateOrigin::Unknown));
    assert_eq!(dated.date, None);
    let none = TaskDraft {
        date_origin: DateOrigin::Explicit,
        ..task("T")
    };
    let dated = only_due(&Fx::new(), none);
    assert_eq!((dated.date, dated.origin), (None, DateOrigin::Unknown));
}

#[test]
fn a_relative_date_in_a_memo_without_a_recording_time_is_dropped_an_explicit_one_kept() {
    let mut fx = Fx::new();
    fx.recorded = None;
    let relative = only_due(&fx, due("T", "2026-10-23", DateOrigin::Relative));
    assert_eq!(relative.date, None);
    let explicit = only_due(&fx, due("T", "2026-12-24", DateOrigin::Explicit));
    assert_eq!(explicit.date, Some(d(2026, 12, 24)));
    assert_eq!(explicit.origin, DateOrigin::Explicit);
}

#[test]
fn a_date_beyond_the_horizon_of_the_recording_day_is_dropped() {
    let fx = Fx::new();
    let last = only_due(&fx, due("T", "2028-10-22", DateOrigin::Explicit));
    assert_eq!(last.date, Some(d(2028, 10, 22)));
    let past = only_due(&fx, due("T", "2028-10-23", DateOrigin::Explicit));
    assert_eq!(past.date, None);
    let early = only_due(&fx, due("T", "2020-01-01", DateOrigin::Explicit));
    assert_eq!(
        early.date,
        Some(d(2020, 1, 1)),
        "the past is not the horizon's business"
    );
}

proptest! {
    /// a date comes out exactly as it went in or not at all, whatever the model wrote.
    #[test]
    fn no_date_is_invented_or_moved(
        text in prop_oneof!["[0-9]{4}-[0-9]{2}-[0-9]{2}", "\\PC{0,14}"],
        time in prop_oneof![Just(None), Just(s("09:00")), "[0-9:]{0,6}".prop_map(Some)],
        origin in prop_oneof![Just(DateOrigin::Explicit), Just(DateOrigin::Relative), Just(DateOrigin::Unknown)],
        recorded in any::<bool>(),
    ) {
        let mut fx = Fx::new();
        if !recorded {
            fx.recorded = None;
        }
        let parsed = CivilDate::parse(&text);
        let checked = fx.run(Round1 {
            tasks: vec![TaskDraft { due_time: time.clone(), ..due("T", &text, origin) }],
            events: vec![EventDraft { start_time: time, date_origin: origin, ..at("E", &text, None) }],
            changes: vec![ChangeDraft {
                new_date: Some(text.clone()),
                date_origin: origin,
                ..change(ChangeKind::RescheduleTask, "x")
            }],
            ..memo()
        });
        let mut found = vec![checked.tasks[0].due.date, checked.events[0].start.date];
        found.extend(checked.changes.iter().map(|ch| ch.new_date));
        for date in found.into_iter().flatten() {
            prop_assert_eq!(Some(date), parsed);
            prop_assert!(origin != DateOrigin::Unknown);
            prop_assert!(recorded || origin != DateOrigin::Relative);
        }
    }

    /// Nothing the model writes can make the check panic or exceed a limit.
    #[test]
    fn any_text_ends_inside_the_limits(
        title in "\\PC{0,120}",
        name in "\\PC{0,120}",
        number in any::<i64>(),
    ) {
        let draft = Round1 {
            title: title.clone(),
            tags: vec![name.clone()],
            projects: vec![name.clone()],
            tasks: vec![TaskDraft { priority: number, project: Some(name.clone()), ..task(&title) }],
            events: vec![EventDraft { length_minutes: Some(number), ..at(&title, "2026-10-23", Some("09:00")) }],
            ..memo()
        };
        let checked = Fx::new().run(draft);
        prop_assert!(checked.title.chars().count() <= P_ORG_TITLE_MAX);
        prop_assert!(checked.tags.iter().all(|t| t.name.chars().count() <= K_NAME_MAX));
        prop_assert!(checked.tasks.iter().all(|t| t.priority <= 5));
        prop_assert!(checked.tasks.iter().all(|t| t.title.chars().count() <= K_TEXT_MAX));
    }
}

// --- Step 3: names --------------------------------------------------------------------------------

#[test]
fn a_project_that_matches_an_existing_one_apart_from_case_accents_and_separators_is_that_one() {
    let mut fx = Fx::new();
    fx.projects = vec!["Küche Umbau".into(), "Straße".into()];
    for spelling in [
        "kuche-umbau",
        "KÜCHE_UMBAU",
        "  Kuche   Umbau ",
        "Küche Umbau",
    ] {
        let checked = fx.run(with_task(TaskDraft {
            project: s(spelling),
            ..task("T")
        }));
        let project = checked.tasks[0].project.clone().unwrap();
        assert_eq!(project.name, "Küche Umbau", "{spelling}");
        assert!(!project.is_new, "{spelling}");
    }
    let checked = fx.run(with_task(TaskDraft {
        project: s("strasse"),
        ..task("T")
    }));
    assert_eq!(checked.tasks[0].project.as_ref().unwrap().name, "Straße");
}

/// a memo that says an alias files into the project under its stored
/// name, in the project list and in a task, however the alias is spelled; the name wins over an
/// alias of another project; a word that is neither makes a new project as before.
#[test]
fn an_alias_is_the_project_it_belongs_to_and_never_a_new_one() {
    let mut fx = Fx::new();
    fx.projects = vec!["microNOTA".into(), "Haus".into()];
    fx.aliases = vec![
        ("Nota project".into(), "microNOTA".into()),
        ("Büro".into(), "Haus".into()),
    ];
    for spelling in ["Nota project", "nota-PROJECT", " Nota  Project "] {
        let checked = fx.run(Round1 {
            projects: vec![spelling.into()],
            tasks: vec![TaskDraft {
                project: s(spelling),
                ..task("T")
            }],
            ..memo()
        });
        for project in checked
            .projects
            .iter()
            .chain(checked.tasks[0].project.iter())
        {
            assert_eq!(
                (project.name.as_str(), project.is_new),
                ("microNOTA", false),
                "{spelling}"
            );
        }
        assert_eq!(checked.projects.len(), 1, "{spelling}");
    }
    let checked = fx.run(with_task(TaskDraft {
        project: s("buro"),
        ..task("T")
    }));
    assert_eq!(checked.tasks[0].project.as_ref().unwrap().name, "Haus");
    fx.aliases.push(("Haus".into(), "microNOTA".into()));
    let checked = fx.run(with_task(TaskDraft {
        project: s("haus"),
        ..task("T")
    }));
    assert_eq!(
        checked.tasks[0].project.as_ref().unwrap().name,
        "Haus",
        "a name is found before any alias"
    );
    let checked = fx.run(with_task(TaskDraft {
        project: s("Nota"),
        ..task("T")
    }));
    let project = checked.tasks[0].project.clone().unwrap();
    assert_eq!((project.name.as_str(), project.is_new), ("Nota", true));
}

fn nested_fixture() -> Fx {
    let mut fx = Fx::new();
    fx.projects = vec!["Work".into(), "Alpha".into(), "Beta".into(), "Haus".into()];
    fx.parents = vec![
        ("Alpha".into(), "Work".into()),
        ("Beta".into(), "Work".into()),
    ];
    fx.aliases = vec![("Job".into(), "Work".into())];
    fx
}

fn project_of(checked: &Checked) -> (String, bool, Option<String>) {
    let project = checked.tasks[0].project.clone().expect("a project");
    (project.name, project.is_new, project.parent)
}

/// A name written as the context shows it
/// (`Work › Alpha`), or just `Alpha`, files into the sub-project that is there, in the project list
/// and in a task; nothing is made.
#[test]
fn a_sub_project_is_found_by_its_own_name_or_as_the_context_shows_it() {
    let fx = nested_fixture();
    for spelling in [
        "Alpha",
        "alpha",
        "Work › Alpha",
        "work\u{a0}›ALPHA",
        "Job › Alpha",
        "Haus › Alpha",
    ] {
        let checked = fx.run(Round1 {
            projects: vec![spelling.into()],
            tasks: vec![TaskDraft {
                project: s(spelling),
                ..task("T")
            }],
            ..memo()
        });
        assert_eq!(
            project_of(&checked),
            ("Alpha".into(), false, None),
            "{spelling}"
        );
        assert_eq!(checked.projects.len(), 1, "{spelling}");
        assert!(!checked.projects[0].is_new, "{spelling}");
    }
    let checked = fx.run(with_task(TaskDraft {
        project: s("Work"),
        ..task("T")
    }));
    assert_eq!(
        project_of(&checked),
        ("Work".into(), false, None),
        "the parent itself"
    );
}

/// a project the memo names under an existing top-level parent is new, with that
/// parent, and is made once; the parent may be said by an alias. A new project said alone is
/// top-level, and so is one under a parent that is not there, is `Inbox`, is a sub-project
/// itself, or is new in this memo.
#[test]
fn a_new_project_has_a_parent_only_when_the_memo_names_an_existing_top_level_one() {
    let fx = nested_fixture();
    let new = |spelling: &str| {
        let checked = fx.run(with_task(TaskDraft {
            project: s(spelling),
            ..task("T")
        }));
        project_of(&checked)
    };
    let under_work = ("Gamma".to_owned(), true, Some("Work".to_owned()));
    assert_eq!(new("Work › Gamma"), under_work);
    assert_eq!(new("job › Gamma"), under_work, "the parent by its alias");
    assert_eq!(new("Gamma"), ("Gamma".into(), true, None));
    assert_eq!(new("Nowhere › Gamma"), ("Gamma".into(), true, None));
    assert_eq!(new("Inbox › Gamma"), ("Gamma".into(), true, None));
    assert_eq!(
        new("Alpha › Gamma"),
        ("Gamma".into(), true, None),
        "one level"
    );
    assert_eq!(
        new("Work ›"),
        ("Work".into(), false, None),
        "no name after it"
    );
    let both = fx.run(Round1 {
        projects: vec!["Work › Gamma".into(), "Gamma".into()],
        tasks: vec![TaskDraft {
            project: s("gamma"),
            ..task("T")
        }],
        ..memo()
    });
    assert_eq!(both.projects.len(), 1, "made once");
    assert_eq!(
        project_of(&both),
        under_work,
        "and under its parent wherever it is said"
    );
    let mut chain = fx.run(Round1 {
        projects: vec!["Gamma".into(), "Gamma › Delta".into()],
        ..memo()
    });
    assert_eq!(chain.projects.len(), 2);
    assert_eq!(
        chain.projects.remove(1).parent,
        None,
        "not under a project that is new"
    );
}

/// A tag is a tag whatever it contains; only projects nest.
#[test]
fn a_tag_with_the_separator_is_just_a_name() {
    let fx = nested_fixture();
    let checked = fx.run(Round1 {
        tags: vec!["Work › Alpha".into()],
        ..memo()
    });
    assert_eq!(checked.tags[0].name, "Work › Alpha");
    assert_eq!(checked.tags[0].parent, None);
}

#[test]
fn a_new_project_is_made_once_per_memo_however_it_is_spelled() {
    let draft = Round1 {
        projects: vec!["Garten".into()],
        tasks: vec![
            TaskDraft {
                project: s("garten"),
                ..task("A")
            },
            TaskDraft {
                project: s("GARTEN"),
                ..task("B")
            },
        ],
        ..memo()
    };
    let fx = Fx::new();
    let checked = fx.run(draft);
    assert_eq!(checked.projects.len(), 1);
    assert!(checked.projects[0].is_new);
    assert_eq!(checked.projects[0].name, "Garten");
    for task in &checked.tasks {
        let project = task.project.as_ref().unwrap();
        assert_eq!((project.name.as_str(), project.is_new), ("Garten", true));
    }
}

#[test]
fn a_new_project_beyond_the_capacity_sends_the_task_to_inbox_and_is_noted() {
    let mut fx = Fx::new();
    fx.project_slots = 1;
    let draft = Round1 {
        tasks: vec![
            TaskDraft {
                project: s("Erstes"),
                ..task("A")
            },
            TaskDraft {
                project: s("Zweites"),
                ..task("B")
            },
            TaskDraft {
                project: s("Haus"),
                ..task("C")
            },
        ],
        ..memo()
    };
    let checked = fx.run(draft);
    assert!(checked.tasks[0].project.as_ref().unwrap().is_new);
    assert_eq!(checked.tasks[1].project, None, "Inbox");
    assert!(
        !checked.tasks[2].project.as_ref().unwrap().is_new,
        "an existing one still fits"
    );
    assert_eq!(kinds(&checked), [NoteKind::ProjectFull]);
    assert_eq!(checked.notes[0].subject, "Zweites");
}

#[test]
fn inbox_and_empty_names_are_no_project() {
    for name in ["Inbox", "INBOX", " inbox ", "", "  ", "-_-"] {
        let checked = Fx::new().run(with_task(TaskDraft {
            project: s(name),
            ..task("T")
        }));
        assert_eq!(checked.tasks[0].project, None, "{name:?}");
        assert!(checked.notes.is_empty(), "{name:?}");
    }
}

#[test]
fn tags_reuse_an_existing_spelling_and_a_full_book_drops_the_new_one() {
    let mut fx = Fx::new();
    fx.tag_slots = 1;
    let draft = Round1 {
        tags: vec![
            "gesundheit".into(),
            "Neu".into(),
            "neu".into(),
            "Noch".into(),
        ],
        ..memo()
    };
    let checked = fx.run(draft);
    let names: Vec<(&str, bool)> = checked
        .tags
        .iter()
        .map(|t| (t.name.as_str(), t.is_new))
        .collect();
    assert_eq!(names, [("Gesundheit", false), ("Neu", true)]);
    assert_eq!(kinds(&checked), [NoteKind::TagFull]);
}

// --- Step 4: reminders ----------------------------------------------------------------------------

fn reminding(t: TaskDraft, r: ReminderDraft) -> TaskDraft {
    TaskDraft {
        reminders: vec![r],
        ..t
    }
}

#[test]
fn a_reminder_at_a_full_date_and_time_stands() {
    let r = ReminderDraft {
        at_date: s("2026-10-25"),
        at_time: s("08:30"),
        ..reminder()
    };
    let checked = Fx::new().run(with_task(reminding(task("T"), r)));
    assert_eq!(
        checked.tasks[0].reminders,
        [ReminderSpec::At {
            date: d(2026, 10, 25),
            clock: c(8, 30)
        }]
    );
    assert!(checked.questions.is_empty());
}

#[test]
fn a_reminder_that_cannot_be_placed_becomes_a_question_and_the_task_is_kept_without_it() {
    let checked = Fx::new().run(with_task(reminding(task("Call"), reminder())));
    assert_eq!(checked.tasks.len(), 1);
    assert!(checked.tasks[0].reminders.is_empty());
    let q = &checked.questions[0];
    assert_eq!(q.kind, QuestionKind::ReminderTime);
    assert_eq!(q.text, "When shall I remind you?", "the model's words");
    assert_eq!(q.title, "Call");
    assert_eq!(
        q.pending,
        Pending::Reminder {
            item: ItemRef::Task(0),
            phrase: s("remind me")
        }
    );
}

#[test]
fn an_empty_reminder_and_a_reminder_with_a_bad_date_or_time_are_questions() {
    for r in [
        reminder(),
        ReminderDraft {
            at_date: s("2026-02-30"),
            at_time: s("08:30"),
            ..reminder()
        },
        ReminderDraft {
            at_date: s("2026-10-25"),
            at_time: s("25:00"),
            ..reminder()
        },
        ReminderDraft {
            at_date: s("2031-10-25"),
            at_time: s("08:30"),
            ..reminder()
        },
    ] {
        let checked = Fx::new().run(with_task(reminding(task("T"), r.clone())));
        assert!(checked.tasks[0].reminders.is_empty(), "{r:?}");
        assert_eq!(checked.questions.len(), 1, "{r:?}");
    }
}

#[test]
fn a_reminder_before_needs_an_item_with_a_time() {
    let before = ReminderDraft {
        before_minutes: Some(60),
        ..reminder()
    };
    let timed = TaskDraft {
        due_time: s("15:00"),
        ..due("T", "2026-10-23", DateOrigin::Relative)
    };
    let checked = Fx::new().run(with_task(reminding(timed, before.clone())));
    assert_eq!(checked.tasks[0].reminders, [ReminderSpec::Before(60)]);
    let date_only = due("T", "2026-10-23", DateOrigin::Relative);
    let checked = Fx::new().run(with_task(reminding(date_only, before.clone())));
    assert!(checked.tasks[0].reminders.is_empty());
    assert_eq!(checked.questions.len(), 1);
    let checked = Fx::new().run(with_task(reminding(task("T"), before)));
    assert_eq!(checked.questions.len(), 1, "no date at all");
}

#[test]
fn a_reminder_before_must_be_a_sane_number_of_minutes() {
    let timed = || TaskDraft {
        due_time: s("15:00"),
        ..due("T", "2026-10-23", DateOrigin::Relative)
    };
    for (minutes, ok) in [
        (1, true),
        (10_080, true),
        (0, false),
        (-5, false),
        (10_081, false),
        (i64::MAX, false),
    ] {
        let r = ReminderDraft {
            before_minutes: Some(minutes),
            ..reminder()
        };
        let checked = Fx::new().run(with_task(reminding(timed(), r)));
        assert_eq!(
            checked.tasks[0].reminders.len(),
            usize::from(ok),
            "{minutes}"
        );
        assert_eq!(checked.questions.len(), usize::from(!ok), "{minutes}");
    }
}

#[test]
fn a_reminder_date_cannot_be_judged_without_a_recording_time_so_it_is_a_question() {
    let mut fx = Fx::new();
    fx.recorded = None;
    let r = ReminderDraft {
        at_date: s("2026-10-25"),
        at_time: s("08:30"),
        ..reminder()
    };
    let checked = fx.run(with_task(reminding(task("T"), r)));
    assert!(checked.tasks[0].reminders.is_empty());
    assert_eq!(checked.questions[0].kind, QuestionKind::ReminderTime);
}

#[test]
fn an_events_reminders_point_at_the_event() {
    let ev = EventDraft {
        reminders: vec![ReminderDraft {
            before_minutes: Some(30),
            ..reminder()
        }],
        ..at("Lunch", "2026-10-23", None)
    };
    let checked = Fx::new().run(with_event(ev));
    assert_eq!(
        checked.questions.len(),
        1,
        "an all-day event has no time to be before"
    );
    assert_eq!(
        checked.questions[0].pending,
        Pending::Reminder {
            item: ItemRef::Event(0),
            phrase: s("remind me")
        }
    );
    let timed = EventDraft {
        reminders: vec![ReminderDraft {
            before_minutes: Some(30),
            ..reminder()
        }],
        ..at("Lunch", "2026-10-23", Some("12:00"))
    };
    let checked = Fx::new().run(with_event(timed));
    assert_eq!(checked.events[0].reminders, [ReminderSpec::Before(30)]);
}

// --- A reminder gives its task a day ---------------------------------

fn remind_on(date: &str, time: Option<&str>) -> ReminderDraft {
    ReminderDraft {
        at_date: s(date),
        at_time: time.and_then(s),
        ..reminder()
    }
}

fn reminders(t: TaskDraft, rs: Vec<ReminderDraft>) -> TaskDraft {
    TaskDraft { reminders: rs, ..t }
}

#[test]
fn a_reminder_tomorrow_gives_the_task_that_day_without_a_time() {
    let t = reminding(task("Buy batteries"), remind_on("2026-10-23", None));
    let task = &Fx::new().run(with_task(t)).tasks[0];
    assert_eq!(task.due.date, Some(d(2026, 10, 23)));
    assert_eq!(task.due.clock, None);
    assert_eq!(task.due.origin, DateOrigin::Relative);
    assert_eq!(
        task.reminders,
        [ReminderSpec::At {
            date: d(2026, 10, 23),
            clock: Defaults::default().morning
        }]
    );
}

#[test]
fn the_earliest_reminder_gives_the_day_and_the_phrase_is_kept() {
    let t = TaskDraft {
        date_phrase: s("tomorrow"),
        ..reminders(
            task("T"),
            vec![
                remind_on("2026-10-27", Some("09:00")),
                remind_on("2026-10-24", Some("18:00")),
                remind_on("2026-10-25", Some("07:00")),
            ],
        )
    };
    let task = &Fx::new().run(with_task(t)).tasks[0];
    assert_eq!(task.due.date, Some(d(2026, 10, 24)));
    assert_eq!(task.due.clock, None);
    assert_eq!(task.due.phrase, s("tomorrow"));
}

#[test]
fn a_named_due_date_wins_over_the_reminders_day() {
    let t = reminding(
        due("T", "2026-10-30", DateOrigin::Explicit),
        remind_on("2026-10-28", Some("08:00")),
    );
    let task = &Fx::new().run(with_task(t)).tasks[0];
    assert_eq!(task.due.date, Some(d(2026, 10, 30)));
    assert_eq!(task.due.origin, DateOrigin::Explicit);

    let timed = TaskDraft {
        due_time: s("15:00"),
        ..reminding(
            due("T", "2026-10-30", DateOrigin::Relative),
            remind_on("2026-10-28", None),
        )
    };
    let task = &Fx::new().run(with_task(timed)).tasks[0];
    assert_eq!(
        (task.due.date, task.due.clock),
        (Some(d(2026, 10, 30)), Some(c(15, 0)))
    );
}

#[test]
fn a_due_date_the_memo_named_but_the_check_dropped_is_not_replaced_by_a_reminders_day() {
    let t = reminding(
        due("T", "2026-02-30", DateOrigin::Explicit),
        remind_on("2026-10-28", None),
    );
    let checked = Fx::new().run(with_task(t));
    assert_eq!(checked.tasks[0].due.date, None);
    assert_eq!(kinds(&checked), [NoteKind::DateDropped]);
}

#[test]
fn a_relative_reminder_keeps_the_earlier_rule_and_gives_no_day() {
    let before = ReminderDraft {
        before_minutes: Some(60),
        ..reminder()
    };
    let checked = Fx::new().run(with_task(reminding(task("T"), before.clone())));
    assert_eq!(checked.tasks[0].due.date, None);
    assert_eq!(checked.questions.len(), 1);
    let date_only = due("T", "2026-10-23", DateOrigin::Relative);
    let checked = Fx::new().run(with_task(reminding(date_only, before.clone())));
    assert_eq!(checked.tasks[0].due.date, Some(d(2026, 10, 23)));
    assert_eq!(checked.tasks[0].due.clock, None);
    let both = reminders(task("T"), vec![before, remind_on("2026-10-25", None)]);
    let checked = Fx::new().run(with_task(both));
    assert_eq!(
        checked.tasks[0].due.date,
        Some(d(2026, 10, 25)),
        "the At one"
    );
    assert_eq!(
        checked.questions.len(),
        1,
        "the Before one is still a question"
    );
}

#[test]
fn a_reminder_that_cannot_be_placed_gives_no_day_and_an_event_keeps_its_own_rule() {
    let checked = Fx::new().run(with_task(reminding(task("T"), reminder())));
    assert_eq!(checked.tasks[0].due.date, None);
    let ev = EventDraft {
        reminders: vec![remind_on("2026-10-25", Some("08:00"))],
        ..event("Party")
    };
    let checked = Fx::new().run(with_event(ev));
    assert_eq!(checked.events[0].start.date, None);
}

#[test]
fn a_series_without_a_first_day_still_asks_for_its_rule() {
    let t = TaskDraft {
        due_date: None,
        date_origin: DateOrigin::Unknown,
        reminders: vec![remind_on("2026-10-26", Some("08:00"))],
        ..monday_series(Some("2026-12-28"))
    };
    let checked = Fx::new().run(with_task(t));
    assert!(checked.tasks.is_empty());
    assert_eq!(checked.questions[0].kind, QuestionKind::SeriesRule);
}

#[test]
fn the_index_of_a_question_counts_only_the_tasks_that_were_made() {
    let r = reminder();
    let draft = Round1 {
        tasks: vec![task(""), task("B"), reminding(task("C"), r)],
        ..memo()
    };
    let checked = Fx::new().run(draft);
    assert_eq!(checked.tasks[1].title, "C");
    assert_eq!(
        checked.questions[0].pending,
        Pending::Reminder {
            item: ItemRef::Task(1),
            phrase: s("remind me")
        }
    );
}

// --- Step 5: series -------------------------------------------------------------------------------

fn monday_series(until: Option<&str>) -> TaskDraft {
    TaskDraft {
        repeat: Some(RepeatDraft {
            every: RepeatUnit::Week,
            interval: 1,
            weekdays: vec![DayName::Mon],
            month_day: None,
            until_date: until.and_then(s),
            phrase: s("every Monday"),
            until_question: "Until when?".into(),
            rule_question: s("From which day?"),
        }),
        ..due("Water the plants", "2026-10-26", DateOrigin::Relative)
    }
}

#[test]
fn every_monday_until_christmas_makes_nine_instances_ending_on_the_21st() {
    let checked = Fx::new().run(with_task(monday_series(Some("2026-12-25"))));
    assert!(checked.questions.is_empty());
    let plan = checked.tasks[0].repeat.as_ref().unwrap();
    assert_eq!(plan.dates.len(), 9);
    assert_eq!(plan.dates.first(), Some(&d(2026, 10, 26)));
    assert_eq!(plan.dates.last(), Some(&d(2026, 12, 21)));
}

#[test]
fn a_series_without_an_end_is_the_models_question_and_no_task_is_made() {
    for until in [None, Some("2026-12-32"), Some("soon")] {
        let checked = Fx::new().run(with_task(monday_series(until)));
        assert!(checked.tasks.is_empty(), "{until:?}");
        let q = &checked.questions[0];
        assert_eq!(q.kind, QuestionKind::SeriesEnd);
        assert_eq!(q.text, "Until when?");
        let Pending::Series { task, rule } = &q.pending else {
            panic!("a series is pending");
        };
        assert_eq!(task.title, "Water the plants");
        assert!(matches!(rule, Some(Rule::Weeks { n: 1, .. })));
    }
}

#[test]
fn an_end_before_the_first_instance_is_asked_again() {
    let checked = Fx::new().run(with_task(monday_series(Some("2026-10-25"))));
    assert_eq!(checked.questions[0].kind, QuestionKind::SeriesEnd);
    assert!(checked.tasks.is_empty());
}

#[test]
fn an_end_in_2030_asks_a_question_that_names_the_cap() {
    let checked = Fx::new().run(with_task(monday_series(Some("2030-12-31"))));
    assert!(checked.tasks.is_empty());
    let q = &checked.questions[0];
    assert_eq!(q.kind, QuestionKind::SeriesCap);
    assert_eq!(q.text, "Until when? ≤ 100 × · ≤ 2 y");
}

#[test]
fn more_than_a_hundred_instances_inside_the_horizon_is_the_cap_question() {
    let daily = TaskDraft {
        repeat: Some(RepeatDraft {
            every: RepeatUnit::Day,
            interval: 1,
            weekdays: vec![],
            month_day: None,
            until_date: s("2027-03-01"),
            phrase: None,
            until_question: "Wie lange?".into(),
            rule_question: None,
        }),
        ..due("Stretch", "2026-10-23", DateOrigin::Relative)
    };
    let checked = Fx::new().run(with_task(daily));
    let q = &checked.questions[0];
    assert_eq!(q.kind, QuestionKind::SeriesCap);
    assert_eq!(q.text, "Wie lange? ≤ 100 × · ≤ 2 y");
}

#[test]
fn a_series_without_a_first_date_or_with_a_rule_the_device_lacks_is_the_models_rule_question() {
    let mut no_date = monday_series(Some("2026-12-25"));
    no_date.due_date = None;
    no_date.date_origin = DateOrigin::Unknown;
    let checked = Fx::new().run(with_task(no_date));
    assert_eq!(checked.questions[0].kind, QuestionKind::SeriesRule);
    assert_eq!(checked.questions[0].text, "From which day?");
    assert!(checked.tasks.is_empty());

    let mut bimonthly = monday_series(Some("2027-10-01"));
    bimonthly.repeat = Some(RepeatDraft {
        every: RepeatUnit::Month,
        interval: 2,
        month_day: Some(1),
        weekdays: vec![],
        ..bimonthly.repeat.unwrap()
    });
    let checked = Fx::new().run(with_task(bimonthly));
    assert_eq!(checked.questions[0].kind, QuestionKind::SeriesRule);
    assert_eq!(checked.questions[0].text, "From which day?");
}

#[test]
fn a_monthly_series_uses_the_day_the_model_gave_or_the_first_dates_day() {
    let monthly = |month_day: Option<i64>| TaskDraft {
        repeat: Some(RepeatDraft {
            every: RepeatUnit::Month,
            interval: 1,
            weekdays: vec![],
            month_day,
            until_date: s("2027-01-31"),
            phrase: None,
            until_question: "?".into(),
            rule_question: None,
        }),
        ..due("Rent", "2026-10-31", DateOrigin::Explicit)
    };
    let checked = Fx::new().run(with_task(monthly(Some(31))));
    let dates = &checked.tasks[0].repeat.as_ref().unwrap().dates;
    assert_eq!(
        dates,
        &[
            d(2026, 10, 31),
            d(2026, 11, 30),
            d(2026, 12, 31),
            d(2027, 1, 31)
        ]
    );
    let checked = Fx::new().run(with_task(monthly(Some(99))));
    assert_eq!(
        checked.tasks[0].repeat.as_ref().unwrap().dates.len(),
        4,
        "from the first date's day"
    );
}

#[test]
fn a_series_end_cannot_be_judged_without_a_recording_time() {
    let mut fx = Fx::new();
    fx.recorded = None;
    let mut series = monday_series(Some("2026-12-25"));
    series.date_origin = DateOrigin::Explicit;
    let checked = fx.run(with_task(series));
    assert_eq!(checked.questions[0].kind, QuestionKind::SeriesEnd);
}

#[test]
fn a_series_keeps_the_items_time_for_every_instance() {
    let mut series = monday_series(Some("2026-11-10"));
    series.due_time = s("18:00");
    let checked = Fx::new().run(with_task(series));
    assert_eq!(checked.tasks[0].due.clock, Some(c(18, 0)));
    assert_eq!(checked.tasks[0].repeat.as_ref().unwrap().dates.len(), 3);
}

// --- Step 6: questions ------------------------------------------------------------------------------

fn tasks_with_open_reminders(n: usize) -> Round1 {
    Round1 {
        tasks: (0..n)
            .map(|i| reminding(task(&format!("T{i}")), reminder()))
            .collect(),
        ..memo()
    }
}

#[test]
fn at_most_three_questions_per_memo_and_the_rest_noted() {
    let checked = Fx::new().run(tasks_with_open_reminders(5));
    assert_eq!(checked.questions.len(), P_QST_PER_MEMO);
    assert_eq!(checked.tasks.len(), 5, "the tasks stay");
    let dropped: Vec<&str> = checked
        .notes
        .iter()
        .filter(|n| n.kind == NoteKind::QuestionDropped)
        .map(|n| n.subject.as_str())
        .collect();
    assert_eq!(dropped, ["T3", "T4"]);
}

#[test]
fn the_waiting_questions_leave_less_room() {
    for (waiting, room) in [(0, 3), (17, 3), (18, 2), (19, 1), (20, 0), (50, 0)] {
        let mut fx = Fx::new();
        fx.waiting = waiting;
        let checked = fx.run(tasks_with_open_reminders(4));
        assert_eq!(
            checked.questions.len(),
            room,
            "{waiting} waiting of {P_QST_MAX}"
        );
    }
}

#[test]
fn a_series_whose_question_is_not_asked_is_not_created() {
    let mut fx = Fx::new();
    fx.waiting = P_QST_MAX;
    let checked = fx.run(with_task(monday_series(None)));
    assert!(checked.tasks.is_empty());
    assert!(checked.questions.is_empty());
    assert_eq!(kinds(&checked), [NoteKind::QuestionDropped]);
}

// --- Questions need the model's text (schema version 2) ---------------------------------

fn missing(draft: Round1) -> Option<QuestionKind> {
    Fx::new().try_run(draft).err().map(|e| e.kind)
}

fn unplaced_reminder(question: Option<String>) -> TaskDraft {
    let r = ReminderDraft {
        question,
        ..reminder()
    };
    reminding(task("Call"), r)
}

#[test]
fn a_reminder_that_cannot_be_placed_needs_the_models_question() {
    for question in [None, s(""), s("  \n ")] {
        let draft = with_task(unplaced_reminder(question.clone()));
        assert_eq!(
            missing(draft),
            Some(QuestionKind::ReminderTime),
            "{question:?}"
        );
    }
    let event = EventDraft {
        reminders: vec![ReminderDraft {
            question: None,
            ..reminder()
        }],
        ..at("Lunch", "2026-10-23", None)
    };
    assert_eq!(missing(with_event(event)), Some(QuestionKind::ReminderTime));
    let checked = Fx::new().run(with_task(unplaced_reminder(s("Um wie viel Uhr?"))));
    assert_eq!(checked.questions[0].text, "Um wie viel Uhr?");
}

#[test]
fn a_reminder_that_is_placed_needs_no_question() {
    let r = ReminderDraft {
        at_date: s("2026-10-25"),
        at_time: s("08:30"),
        question: None,
        ..reminder()
    };
    let checked = Fx::new().run(with_task(reminding(task("T"), r)));
    assert_eq!(checked.tasks[0].reminders.len(), 1);
    assert!(checked.questions.is_empty());
}

#[test]
fn a_series_rule_the_device_cannot_use_needs_the_models_rule_question() {
    let mut no_date = monday_series(Some("2026-12-25"));
    no_date.due_date = None;
    no_date.date_origin = DateOrigin::Unknown;
    let mut bimonthly = monday_series(Some("2027-10-01"));
    bimonthly.repeat = Some(RepeatDraft {
        every: RepeatUnit::Month,
        interval: 2,
        weekdays: vec![],
        ..bimonthly.repeat.unwrap()
    });
    for series in [no_date, bimonthly] {
        let mut without = series.clone();
        without.repeat.as_mut().unwrap().rule_question = None;
        assert_eq!(missing(with_task(without)), Some(QuestionKind::SeriesRule));
        let mut blank = series;
        blank.repeat.as_mut().unwrap().rule_question = s(" ");
        assert_eq!(missing(with_task(blank)), Some(QuestionKind::SeriesRule));
    }
}

#[test]
fn the_rule_question_is_not_used_where_the_end_is_missing_and_the_end_question_is_not_used_for_the_rule(
) {
    let mut series = monday_series(None);
    series.repeat.as_mut().unwrap().rule_question = None;
    let checked = Fx::new().run(with_task(series));
    assert_eq!(checked.questions[0].text, "Until when?");

    let mut no_date = monday_series(Some("2026-12-25"));
    no_date.due_date = None;
    no_date.repeat.as_mut().unwrap().until_question = String::new();
    let checked = Fx::new().run(with_task(no_date));
    assert_eq!(checked.questions[0].kind, QuestionKind::SeriesRule);
    assert_eq!(checked.questions[0].text, "From which day?");
}

#[test]
fn a_series_end_or_cap_without_the_models_until_question_is_unusable() {
    for until in [None, Some("2030-12-31")] {
        let mut series = monday_series(until);
        series.repeat.as_mut().unwrap().until_question = " ".into();
        let kind = if until.is_none() {
            QuestionKind::SeriesEnd
        } else {
            QuestionKind::SeriesCap
        };
        assert_eq!(missing(with_task(series)), Some(kind), "{until:?}");
    }
}

#[test]
fn a_missing_question_text_is_a_transient_bad_answer_never_an_english_fallback() {
    let draft = with_task(unplaced_reminder(None));
    let error = Fx::new().try_run(draft).unwrap_err();
    let outcome = error.outcome::<()>(200);
    assert_eq!(outcome.class(), "transient");
    assert!(matches!(outcome, OrgOutcome::Transient(t) if t.status == 200));
    assert_eq!(
        format!("{error:?}"),
        "MissingQuestion { kind: ReminderTime }"
    );
}

#[test]
fn one_missing_text_fails_the_whole_answer_even_beside_good_items() {
    let draft = Round1 {
        tasks: vec![
            task("Fine"),
            unplaced_reminder(s("When?")),
            unplaced_reminder(None),
        ],
        ..memo()
    };
    assert_eq!(missing(draft), Some(QuestionKind::ReminderTime));
}

// --- Step 7: events ---------------------------------------------------------------------------------

#[test]
fn an_event_without_a_start_time_is_all_day() {
    let checked = Fx::new().run(with_event(at("Fair", "2026-10-24", None)));
    assert!(checked.events[0].all_day());
    assert_eq!(checked.events[0].end, EventEnd::Point);
    let timed = Fx::new().run(with_event(at("Lunch", "2026-10-24", Some("12:00"))));
    assert!(!timed.events[0].all_day());
}

#[test]
fn a_timed_event_without_an_end_or_a_length_lasts_the_default_and_an_all_day_one_has_none() {
    let checked = Fx::new().run(with_event(at("Lunch", "2026-10-24", Some("12:00"))));
    assert_eq!(checked.events[0].end, EventEnd::Length(60));
    assert!(checked.notes.is_empty());
    let all_day = Fx::new().run(with_event(at("Fair", "2026-10-24", None)));
    assert_eq!(all_day.events[0].end, EventEnd::Point);
}

#[test]
fn a_stated_end_after_the_start_stands() {
    let same_day = EventDraft {
        end_time: s("13:00"),
        ..at("Lunch", "2026-10-24", Some("12:00"))
    };
    let checked = Fx::new().run(with_event(same_day));
    assert_eq!(
        checked.events[0].end,
        EventEnd::Until {
            date: d(2026, 10, 24),
            clock: Some(c(13, 0))
        }
    );
    let overnight = EventDraft {
        end_date: s("2026-10-25"),
        end_time: s("02:00"),
        ..at("Party", "2026-10-24", Some("22:00"))
    };
    let checked = Fx::new().run(with_event(overnight));
    assert_eq!(
        checked.events[0].end,
        EventEnd::Until {
            date: d(2026, 10, 25),
            clock: Some(c(2, 0))
        }
    );
    let days = EventDraft {
        end_date: s("2026-10-26"),
        ..at("Trip", "2026-10-24", None)
    };
    let checked = Fx::new().run(with_event(days));
    assert_eq!(
        checked.events[0].end,
        EventEnd::Until {
            date: d(2026, 10, 26),
            clock: None
        }
    );
}

#[test]
fn an_end_that_is_not_after_the_start_is_dropped_and_noted() {
    for (end_date, end_time) in [
        (None, "12:00"),
        (None, "11:00"),
        (Some("2026-10-23"), "13:00"),
        (Some("nonsense"), "13:00"),
        (None, "25:00"),
    ] {
        let ev = EventDraft {
            end_date: end_date.and_then(s),
            end_time: s(end_time),
            ..at("Lunch", "2026-10-24", Some("12:00"))
        };
        let checked = Fx::new().run(with_event(ev));
        assert_eq!(
            checked.events[0].end,
            EventEnd::Length(60),
            "{end_date:?} {end_time}: no usable end, so the default"
        );
        assert_eq!(
            kinds(&checked),
            [NoteKind::EndDropped],
            "{end_date:?} {end_time}"
        );
    }
}

#[test]
fn a_length_is_kept_when_there_is_no_end_and_a_start_time() {
    let ev = |minutes: i64, time: Option<&str>| EventDraft {
        length_minutes: Some(minutes),
        ..at("Lunch", "2026-10-24", time)
    };
    let checked = Fx::new().run(with_event(ev(60, Some("12:00"))));
    assert_eq!(checked.events[0].end, EventEnd::Length(60));
    for (minutes, time, end) in [
        (0, Some("12:00"), EventEnd::Length(60)),
        (-5, Some("12:00"), EventEnd::Length(60)),
        (10_081, Some("12:00"), EventEnd::Length(60)),
        (60, None, EventEnd::Point),
    ] {
        let checked = Fx::new().run(with_event(ev(minutes, time)));
        assert_eq!(checked.events[0].end, end, "{minutes} {time:?}");
        assert_eq!(
            kinds(&checked),
            [NoteKind::EndDropped],
            "{minutes} {time:?}"
        );
    }
}

#[test]
fn a_stated_end_wins_over_a_length_and_a_bad_end_falls_back_to_the_length() {
    let both = EventDraft {
        end_time: s("14:00"),
        length_minutes: Some(30),
        ..at("Lunch", "2026-10-24", Some("12:00"))
    };
    assert!(matches!(
        Fx::new().run(with_event(both)).events[0].end,
        EventEnd::Until { .. }
    ));
    let bad_end = EventDraft {
        end_time: s("11:00"),
        length_minutes: Some(30),
        ..at("Lunch", "2026-10-24", Some("12:00"))
    };
    let checked = Fx::new().run(with_event(bad_end));
    assert_eq!(checked.events[0].end, EventEnd::Length(30));
    assert!(checked.notes.is_empty());
}

#[test]
fn an_event_whose_start_was_dropped_has_no_end_and_keeps_its_phrase() {
    let ev = EventDraft {
        end_time: s("13:00"),
        length_minutes: Some(30),
        date_phrase: s("some time"),
        ..at("Lunch", "2026-02-30", Some("12:00"))
    };
    let checked = Fx::new().run(with_event(ev));
    let event = &checked.events[0];
    assert_eq!(event.start.date, None);
    assert_eq!(event.start.phrase.as_deref(), Some("some time"));
    assert_eq!(event.end, EventEnd::Point);
    assert_eq!(
        kinds(&checked),
        [NoteKind::DateDropped, NoteKind::EndDropped]
    );
}

#[test]
fn an_event_keeps_its_place_people_and_notes_clamped() {
    let ev = EventDraft {
        place: s("Main street"),
        people: vec!["Anna".into(), "anna".into(), "Ben".into()],
        notes: Some("n".repeat(K_TEXT_MAX + 1)),
        ..at("Dentist", "2026-10-27", Some("08:30"))
    };
    let checked = Fx::new().run(with_event(ev));
    let event = &checked.events[0];
    assert_eq!(event.place.as_deref(), Some("Main street"));
    assert_eq!(event.people, ["Anna", "Ben"]);
    assert_eq!(
        event.notes.as_ref().map(|n| n.chars().count()),
        Some(K_TEXT_MAX)
    );
}

// --- Changes ----------------------------------------------------------------------------------------

#[test]
fn a_done_or_reopen_change_carries_no_date_even_if_the_model_gave_one() {
    for kind in [ChangeKind::Done, ChangeKind::Reopen] {
        let ch = ChangeDraft {
            new_date: s("2026-10-30"),
            new_time: s("10:00"),
            date_origin: DateOrigin::Explicit,
            ..change(kind, "the dentist task")
        };
        let checked = Fx::new().run(Round1 {
            changes: vec![ch],
            ..memo()
        });
        let item = &checked.changes[0];
        assert_eq!((item.new_date, item.new_time), (None, None), "{kind:?}");
        assert_eq!(item.origin, DateOrigin::Unknown);
    }
}

#[test]
fn a_reschedule_keeps_what_it_says_and_a_time_alone_is_enough() {
    let both = ChangeDraft {
        new_date: s("2026-10-30"),
        new_time: s("10:00"),
        date_origin: DateOrigin::Relative,
        ..change(ChangeKind::RescheduleEvent, "the meeting")
    };
    let time_only = ChangeDraft {
        new_time: s("15:00"),
        ..change(ChangeKind::RescheduleTask, "the call")
    };
    let checked = Fx::new().run(Round1 {
        changes: vec![both, time_only],
        ..memo()
    });
    assert_eq!(checked.changes[0].new_date, Some(d(2026, 10, 30)));
    assert_eq!(checked.changes[0].new_time, Some(c(10, 0)));
    assert_eq!(checked.changes[0].origin, DateOrigin::Relative);
    assert_eq!(
        (checked.changes[1].new_date, checked.changes[1].new_time),
        (None, Some(c(15, 0)))
    );
}

#[test]
fn a_delete_is_kept_with_its_phrase_and_ignores_every_date_field() {
    let fx = Fx::new();
    let noisy = ChangeDraft {
        new_date: s("2026-10-30"),
        new_time: s("10:00"),
        weekend: true,
        day_part: Some(DayPartName::Evening),
        date_origin: DateOrigin::Explicit,
        ..change(ChangeKind::Delete, "the climbing appointment")
    };
    let checked = fx.run(Round1 {
        changes: vec![
            change(ChangeKind::Delete, "den heutigen Klettertermin"),
            noisy,
        ],
        ..memo()
    });
    assert!(kinds(&checked).is_empty(), "{:?}", kinds(&checked));
    assert_eq!(checked.changes.len(), 2);
    for kept in &checked.changes {
        assert_eq!(kept.kind, ChangeKind::Delete);
        assert_eq!((kept.new_date, kept.new_time), (None, None));
        assert_eq!(kept.origin, DateOrigin::Unknown);
    }
    assert_eq!(checked.changes[0].phrase, "den heutigen Klettertermin");
    let nothing = fx.run(Round1 {
        changes: vec![change(ChangeKind::Delete, "  ")],
        ..memo()
    });
    assert!(nothing.changes.is_empty());
    assert_eq!(kinds(&nothing), vec![NoteKind::ChangeDropped]);
}

#[test]
fn a_change_with_something_unplaceable_is_dropped_so_nothing_is_changed() {
    let bad = |date: Option<&str>, time: Option<&str>, origin| ChangeDraft {
        new_date: date.and_then(s),
        new_time: time.and_then(s),
        date_origin: origin,
        ..change(ChangeKind::RescheduleTask, "the call")
    };
    let mut fx = Fx::new();
    let drafts = vec![
        bad(None, None, DateOrigin::Unknown),
        bad(Some("2026-02-30"), Some("10:00"), DateOrigin::Explicit),
        bad(Some("2026-10-30"), Some("10:00"), DateOrigin::Unknown),
        bad(Some("2026-10-30"), Some("25:00"), DateOrigin::Explicit),
        bad(None, Some("25:00"), DateOrigin::Unknown),
        change(ChangeKind::Done, "   "),
    ];
    let count = drafts.len();
    let checked = fx.run(Round1 {
        changes: drafts.clone(),
        ..memo()
    });
    assert!(checked.changes.is_empty());
    assert_eq!(kinds(&checked), vec![NoteKind::ChangeDropped; count]);
    fx.recorded = None;
    let relative = bad(Some("2026-10-30"), None, DateOrigin::Relative);
    let checked = fx.run(Round1 {
        changes: vec![relative],
        ..memo()
    });
    assert!(
        checked.changes.is_empty(),
        "a relative date needs a recording time"
    );
}

// --- The result as a whole ----------------------------------------------------------------------------

#[test]
fn a_memo_with_nothing_to_organise_is_still_a_result_with_title_summary_and_tags() {
    let draft = Round1 {
        title: "Just a thought".into(),
        summary: vec!["It rained".into()],
        tags: vec!["weather".into()],
        ..memo()
    };
    let checked = Fx::new().run(draft);
    assert_eq!(checked.title, "Just a thought");
    assert_eq!(checked.tags[0].name, "weather");
    assert!(checked.tasks.is_empty() && checked.events.is_empty() && checked.changes.is_empty());
    assert!(checked.questions.is_empty() && checked.notes.is_empty());
}

#[test]
fn an_unsure_date_of_a_plain_task_keeps_the_task_without_a_date_or_a_question() {
    let t = TaskDraft {
        date_phrase: s("sometime soon"),
        ..task("Do the taxes")
    };
    let checked = Fx::new().run(with_task(t));
    let task = &checked.tasks[0];
    assert_eq!(task.due.date, None);
    assert_eq!(task.due.origin, DateOrigin::Unknown);
    assert_eq!(task.due.phrase.as_deref(), Some("sometime soon"));
    assert!(checked.questions.is_empty());
}

#[test]
fn the_debug_of_a_checked_result_shows_counts_and_none_of_the_models_words() {
    let t = TaskDraft {
        description: s("secret details"),
        ..task("Secret title")
    };
    let checked = Fx::new().run(Round1 {
        title: "Secret memo".into(),
        ..with_task(t)
    });
    let shown = format!("{checked:?}");
    assert_eq!(
        shown,
        "Checked(<1 tasks, 0 events, 0 changes, 0 questions, 0 notes>)"
    );
    assert!(!shown.contains("Secret"));
}

// --- Dates and defaults ---------

/// A fixture recorded on the given local day and time (2026-10-22 is a Thursday, 10-24 the Saturday).
fn fx_at(month: u8, day: u8, hour: u8, minute: u8) -> Fx {
    let mut fx = Fx::new();
    fx.recorded = Some(LocalDateTime {
        date: d(2026, month, day),
        clock: c(hour, minute),
    });
    fx
}

fn said_time(title: &str, time: &str, phrase: &str) -> TaskDraft {
    TaskDraft {
        due_time: s(time),
        date_phrase: s(phrase),
        date_origin: DateOrigin::Relative,
        ..task(title)
    }
}

fn part_of(title: &str, part: DayPartName) -> TaskDraft {
    TaskDraft {
        day_part: Some(part),
        date_origin: DateOrigin::Relative,
        ..task(title)
    }
}

fn weekend_task(title: &str) -> TaskDraft {
    TaskDraft {
        weekend: true,
        date_origin: DateOrigin::Relative,
        ..task(title)
    }
}

fn due_of(fx: &Fx, t: TaskDraft) -> (Option<CivilDate>, Option<Clock>) {
    let due = only_due(fx, t);
    (due.date, due.clock)
}

#[test]
fn r19_um_17_uhr_is_a_task_due_today_at_17_not_a_task_without_a_date() {
    // The shape of the field day's R0000004.ORG: the task carried a time and the phrase but no date,
    // only its reminder had a date.
    let fx = fx_at(10, 22, 15, 20);
    let t = TaskDraft {
        reminders: vec![ReminderDraft {
            at_date: s("2026-10-22"),
            at_time: s("17:00"),
            ..reminder()
        }],
        ..said_time("Müll rausbringen", "17:00", "um 17 Uhr")
    };
    let checked = fx.run(with_task(t));
    let due = &checked.tasks[0].due;
    assert_eq!(
        (due.date, due.clock),
        (Some(d(2026, 10, 22)), Some(c(17, 0)))
    );
    assert_eq!(due.origin, DateOrigin::Relative);
    assert_eq!(due.phrase.as_deref(), Some("um 17 Uhr"));
    assert_eq!(
        checked.tasks[0].reminders,
        [ReminderSpec::At {
            date: d(2026, 10, 22),
            clock: c(17, 0)
        }]
    );
    assert!(checked.notes.is_empty() && checked.questions.is_empty());
}

#[test]
fn a_time_after_the_recording_is_today_and_one_before_it_is_tomorrow() {
    let task = || said_time("Müll rausbringen", "17:00", "um 17 Uhr");
    assert_eq!(
        due_of(&fx_at(10, 22, 15, 0), task()),
        (Some(d(2026, 10, 22)), Some(c(17, 0)))
    );
    assert_eq!(
        due_of(&fx_at(10, 22, 18, 0), task()),
        (Some(d(2026, 10, 23)), Some(c(17, 0)))
    );
    assert_eq!(
        due_of(&fx_at(10, 22, 17, 0), task()),
        (Some(d(2026, 10, 23)), Some(c(17, 0))),
        "the recording's own minute is already past"
    );
    assert_eq!(
        due_of(&fx_at(12, 31, 23, 59), said_time("T", "00:00", "midnight")),
        (Some(d(2027, 1, 1)), Some(c(0, 0))),
        "across a year"
    );
}

#[test]
fn an_events_start_time_without_a_day_is_the_next_such_time_and_lasts_the_default() {
    let ev = EventDraft {
        start_time: s("17:00"),
        date_origin: DateOrigin::Relative,
        date_phrase: s("um 17 Uhr"),
        ..event("Zahnarzt")
    };
    let checked = fx_at(10, 22, 18, 0).run(with_event(ev));
    let e = &checked.events[0];
    assert_eq!(
        (e.start.date, e.start.clock),
        (Some(d(2026, 10, 23)), Some(c(17, 0)))
    );
    assert_eq!(e.start.origin, DateOrigin::Relative);
    assert_eq!(e.start.phrase.as_deref(), Some("um 17 Uhr"));
    assert_eq!(e.end, EventEnd::Length(60));
    assert!(checked.notes.is_empty());
}

#[test]
fn a_reminders_time_without_a_day_is_the_next_such_time_and_no_question() {
    let at_five = ReminderDraft {
        at_time: s("17:00"),
        ..reminder()
    };
    for (hour, date) in [(15, d(2026, 10, 22)), (18, d(2026, 10, 23))] {
        let checked = fx_at(10, 22, hour, 0).run(with_task(reminding(task("T"), at_five.clone())));
        assert_eq!(
            checked.tasks[0].reminders,
            [ReminderSpec::At {
                date,
                clock: c(17, 0)
            }],
            "recorded at {hour}:00"
        );
        assert!(checked.questions.is_empty());
    }
}

#[test]
fn a_time_without_a_day_needs_the_recording_time_as_before() {
    let mut fx = Fx::new();
    fx.recorded = None;
    let at_five = ReminderDraft {
        at_time: s("17:00"),
        ..reminder()
    };
    let checked = fx.run(with_task(reminding(said_time("T", "17:00", "5"), at_five)));
    assert_eq!(checked.tasks[0].due.date, None);
    assert!(checked.tasks[0].reminders.is_empty());
    assert_eq!(checked.questions.len(), 1);
}

#[test]
fn a_part_of_the_day_is_its_default_time() {
    for (part, clock) in [
        (DayPartName::Morning, c(9, 0)),
        (DayPartName::Midday, c(12, 0)),
        (DayPartName::Afternoon, c(15, 0)),
        (DayPartName::Evening, c(19, 0)),
    ] {
        let t = TaskDraft {
            due_date: s("2026-10-23"),
            ..part_of("T", part)
        };
        assert_eq!(
            due_of(&Fx::new(), t),
            (Some(d(2026, 10, 23)), Some(clock)),
            "{part:?}"
        );
    }
}

#[test]
fn a_part_of_the_day_without_a_day_is_its_next_occurrence() {
    let evening = || part_of("T", DayPartName::Evening);
    assert_eq!(
        due_of(&fx_at(10, 22, 10, 0), evening()),
        (Some(d(2026, 10, 22)), Some(c(19, 0)))
    );
    assert_eq!(
        due_of(&fx_at(10, 22, 20, 0), evening()),
        (Some(d(2026, 10, 23)), Some(c(19, 0))),
        "tonight, said at 20:00, is tomorrow's"
    );
    assert_eq!(
        due_of(&Fx::new(), part_of("T", DayPartName::Morning)),
        (Some(d(2026, 10, 23)), Some(c(9, 0)))
    );
}

#[test]
fn the_morning_setting_moves_the_morning_the_weekend_and_a_reminders_default_time() {
    let mut fx = fx_at(10, 22, 6, 0);
    fx.defaults.morning = c(7, 30);
    assert_eq!(
        due_of(&fx, part_of("T", DayPartName::Morning)),
        (Some(d(2026, 10, 22)), Some(c(7, 30)))
    );
    let r = ReminderDraft {
        at_date: s("2026-10-23"),
        ..reminder()
    };
    let checked = fx.run(with_task(reminding(task("T"), r)));
    assert_eq!(
        checked.tasks[0].reminders,
        [ReminderSpec::At {
            date: d(2026, 10, 23),
            clock: c(7, 30)
        }]
    );
}

#[test]
fn the_weekend_is_the_coming_saturday_a_date_only() {
    assert_eq!(
        due_of(&Fx::new(), weekend_task("T")),
        (Some(d(2026, 10, 24)), None),
        "from a Thursday"
    );
    assert_eq!(
        due_of(&fx_at(10, 24, 8, 0), weekend_task("T")),
        (Some(d(2026, 10, 24)), None),
        "on the Saturday before the morning default"
    );
    for (day, hour, date) in [
        (24, 9, d(2026, 10, 31)),
        (24, 20, d(2026, 10, 31)),
        (25, 8, d(2026, 10, 31)),
    ] {
        assert_eq!(
            due_of(&fx_at(10, day, hour, 0), weekend_task("T")),
            (Some(date), None),
            "{day} at {hour}:00"
        );
    }
    let due = only_due(&Fx::new(), weekend_task("T"));
    assert_eq!(due.origin, DateOrigin::Relative);
}

#[test]
fn the_weekend_with_a_part_of_the_day_or_a_time_keeps_it() {
    let midday = TaskDraft {
        day_part: Some(DayPartName::Midday),
        ..weekend_task("T")
    };
    assert_eq!(
        due_of(&Fx::new(), midday),
        (Some(d(2026, 10, 24)), Some(c(12, 0)))
    );
    let ten = TaskDraft {
        due_time: s("10:00"),
        ..weekend_task("T")
    };
    assert_eq!(
        due_of(&Fx::new(), ten),
        (Some(d(2026, 10, 24)), Some(c(10, 0)))
    );
}

#[test]
fn the_weekend_cannot_be_placed_without_a_recording_time() {
    let mut fx = Fx::new();
    fx.recorded = None;
    let checked = fx.run(with_task(weekend_task("T")));
    assert_eq!(checked.tasks[0].due.date, None);
    assert_eq!(kinds(&checked), [NoteKind::DateDropped]);
}

#[test]
fn a_reminder_with_a_day_and_no_time_is_at_the_morning_default_and_no_question() {
    let r = ReminderDraft {
        at_date: s("2026-10-25"),
        ..reminder()
    };
    let checked = Fx::new().run(with_task(reminding(task("Call"), r)));
    assert_eq!(
        checked.tasks[0].reminders,
        [ReminderSpec::At {
            date: d(2026, 10, 25),
            clock: c(9, 0)
        }]
    );
    assert!(checked.questions.is_empty());
}

#[test]
fn a_reminder_may_say_a_part_of_the_day_or_the_weekend() {
    let at = |r: ReminderDraft| {
        Fx::new()
            .run(with_task(reminding(task("T"), r)))
            .tasks
            .remove(0)
            .reminders
    };
    assert_eq!(
        at(ReminderDraft {
            at_date: s("2026-10-23"),
            day_part: Some(DayPartName::Evening),
            ..reminder()
        }),
        [ReminderSpec::At {
            date: d(2026, 10, 23),
            clock: c(19, 0)
        }]
    );
    assert_eq!(
        at(ReminderDraft {
            weekend: true,
            ..reminder()
        }),
        [ReminderSpec::At {
            date: d(2026, 10, 24),
            clock: c(9, 0)
        }]
    );
    assert_eq!(
        at(ReminderDraft {
            day_part: Some(DayPartName::Morning),
            ..reminder()
        }),
        [ReminderSpec::At {
            date: d(2026, 10, 23),
            clock: c(9, 0)
        }],
        "at 23:50 the next morning is tomorrow's"
    );
}

#[test]
fn tomorrow_midday_on_saturday_and_the_weekend() {
    let fx = fx_at(10, 22, 10, 0);
    let call = reminding(
        task("Call Anna"),
        ReminderDraft {
            at_date: s("2026-10-23"),
            ..reminder()
        },
    );
    let lunch = EventDraft {
        start_date: s("2026-10-24"),
        day_part: Some(DayPartName::Midday),
        date_origin: DateOrigin::Relative,
        ..event("Lunch with Ben")
    };
    let meet = EventDraft {
        weekend: true,
        date_origin: DateOrigin::Relative,
        ..event("Meet Clara")
    };
    let checked = fx.run(Round1 {
        tasks: vec![call],
        events: vec![lunch, meet],
        ..memo()
    });
    assert_eq!(
        checked.tasks[0].reminders,
        [ReminderSpec::At {
            date: d(2026, 10, 23),
            clock: c(9, 0)
        }]
    );
    let lunch = &checked.events[0];
    assert_eq!(
        (lunch.start.date, lunch.start.clock, lunch.end),
        (Some(d(2026, 10, 24)), Some(c(12, 0)), EventEnd::Length(60))
    );
    let meet = &checked.events[1];
    assert_eq!(
        (meet.start.date, meet.start.clock),
        (Some(d(2026, 10, 24)), None)
    );
    assert!(meet.all_day() && meet.end == EventEnd::Point);
    assert!(checked.questions.is_empty() && checked.notes.is_empty());
}

#[test]
fn a_tasks_date_alone_is_a_whole_day_and_an_events_date_alone_is_all_day() {
    let (date, clock) = due_of(&Fx::new(), due("T", "2026-10-23", DateOrigin::Relative));
    assert_eq!((date, clock), (Some(d(2026, 10, 23)), None));
    let checked = Fx::new().run(with_event(at("Dentist", "2026-10-23", None)));
    assert!(checked.events[0].all_day());
    assert_eq!(checked.events[0].end, EventEnd::Point);
}

#[test]
fn the_event_length_setting_decides_the_end_of_a_timed_event_without_one() {
    for (minutes, want) in [(30, 30), (60, 60), (120, 120)] {
        let mut fx = Fx::new();
        fx.defaults.event_len = Millis::from_secs(minutes * 60);
        let checked = fx.run(with_event(at("Lunch", "2026-10-24", Some("12:00"))));
        assert_eq!(checked.events[0].end, EventEnd::Length(want), "{minutes}");
    }
}

#[test]
fn a_spoken_end_or_length_wins_over_the_default() {
    let mut fx = Fx::new();
    fx.defaults.event_len = Millis::from_secs(2 * 3600);
    let spoken_length = EventDraft {
        length_minutes: Some(45),
        ..at("Lunch", "2026-10-24", Some("12:00"))
    };
    assert_eq!(
        fx.run(with_event(spoken_length)).events[0].end,
        EventEnd::Length(45)
    );
    let spoken_end = EventDraft {
        end_time: s("17:00"),
        ..at("Meeting", "2026-10-24", Some("12:00"))
    };
    assert_eq!(
        fx.run(with_event(spoken_end)).events[0].end,
        EventEnd::Until {
            date: d(2026, 10, 24),
            clock: Some(c(17, 0))
        }
    );
}

#[test]
fn a_changed_default_changes_only_a_later_check_never_one_already_made() {
    let mut fx = Fx::new();
    let before = fx.run(with_event(at("Lunch", "2026-10-24", Some("12:00"))));
    fx.defaults.event_len = Millis::from_secs(2 * 3600);
    fx.defaults.morning = c(7, 0);
    let after = fx.run(with_event(at("Lunch", "2026-10-24", Some("12:00"))));
    assert_eq!(before.events[0].end, EventEnd::Length(60));
    assert_eq!(after.events[0].end, EventEnd::Length(120));
    let r = ReminderDraft {
        at_date: s("2026-10-25"),
        ..reminder()
    };
    let later = fx.run(with_task(reminding(task("T"), r)));
    assert_eq!(
        later.tasks[0].reminders,
        [ReminderSpec::At {
            date: d(2026, 10, 25),
            clock: c(7, 0)
        }]
    );
}

#[test]
fn a_reschedule_may_say_a_part_of_the_day_or_the_weekend() {
    let fx = Fx::new();
    let one = |ch: ChangeDraft| {
        fx.run(Round1 {
            changes: vec![ch],
            ..memo()
        })
        .changes
        .remove(0)
    };
    let to_evening = one(ChangeDraft {
        day_part: Some(DayPartName::Evening),
        ..change(ChangeKind::RescheduleEvent, "the dentist")
    });
    assert_eq!(
        (to_evening.new_date, to_evening.new_time),
        (None, Some(c(19, 0)))
    );
    let to_weekend = one(ChangeDraft {
        weekend: true,
        date_origin: DateOrigin::Relative,
        ..change(ChangeKind::RescheduleTask, "the report")
    });
    assert_eq!(
        (to_weekend.new_date, to_weekend.new_time, to_weekend.origin),
        (Some(d(2026, 10, 24)), None, DateOrigin::Relative)
    );
    let done = one(ChangeDraft {
        weekend: true,
        day_part: Some(DayPartName::Evening),
        ..change(ChangeKind::Done, "the report")
    });
    assert_eq!(
        (done.new_date, done.new_time),
        (None, None),
        "only a reschedule moves"
    );
}

#[test]
fn every_item_leaves_the_kind_of_its_date_and_its_distance_from_the_recording_day() {
    use crate::organise::answer::check::{DateKind, DateRes};
    let at = |kind, off| DateRes {
        kind,
        off,
        shifted: false,
        asked: false,
    };
    let tasks = vec![
        due("Explicit", "2026-11-03", DateOrigin::Explicit),
        due("Relative", "2026-10-23", DateOrigin::Relative),
        TaskDraft {
            due_time: s("09:00"),
            ..task("Time")
        },
        TaskDraft {
            day_part: Some(DayPartName::Evening),
            ..task("Daypart")
        },
        TaskDraft {
            weekend: true,
            ..task("Weekend")
        },
        due("Dropped", "2026-02-30", DateOrigin::Explicit),
        task("Nothing"),
    ];
    let events = vec![EventDraft {
        start_date: s("2026-10-22"),
        date_origin: DateOrigin::Explicit,
        ..event("Today")
    }];
    let checked = Fx::new().run(Round1 {
        tasks,
        events,
        ..memo()
    });
    assert_eq!(
        checked.resolutions,
        [
            at(DateKind::Explicit, Some(12)),
            at(DateKind::Relative, Some(1)),
            at(DateKind::Time, Some(1)),
            at(DateKind::DayPart, Some(1)),
            at(DateKind::Weekend, Some(2)),
            at(DateKind::Dropped, None),
            at(DateKind::Nothing, None),
            at(DateKind::Explicit, Some(0)),
        ]
    );
    let words: Vec<_> = checked.resolutions.iter().map(|r| r.kind.word()).collect();
    assert_eq!(
        words,
        ["explicit", "rel", "time", "daypart", "weekend", "dropped", "none", "explicit"]
    );
}

mod small_hours;
