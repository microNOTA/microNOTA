// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The records and the rules that keep them consistent.

use crate::agenda::arena::TextRef;
use crate::agenda::model::{
    Agenda, ChangeKind, ChangeRecord, End, Error, Event, EventId, Fields, ItemRef, MemoRecord,
    NextIds, Origin, Pending, ProjectId, Question, Reminder, ReminderSpec, ReminderState, Series,
    Source, TagId, Task, TaskBody, TaskId, When,
};
use crate::agenda::series::Rule;
use crate::date::{CivilDate, Clock};
use crate::recording::RecordingId;
use crate::time::UnixSecs;

pub(super) fn ts(secs: i64) -> UnixSecs {
    UnixSecs::new(secs)
}

pub(super) fn date(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).unwrap()
}

fn rec(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

fn task(a: &mut Agenda, title: &str, project: ProjectId) -> TaskId {
    let title = a.add_text(title).unwrap();
    a.add_task(|id| Task::new(id, TaskBody::new(title, project), Source::Page, ts(100)))
        .unwrap()
}

fn event(a: &mut Agenda, title: &str) -> EventId {
    let title = a.add_text(title).unwrap();
    a.add_event(|id| Event::new(id, title, Source::Page, ts(100)))
        .unwrap()
}

#[test]
fn a_new_agenda_has_inbox_and_nothing_else() {
    let a = Agenda::new();
    let inbox = a.project(ProjectId::INBOX).unwrap();
    assert_eq!(a.text(inbox.title), "Inbox");
    assert!(!inbox.archived);
    assert_eq!(a.projects().len(), 1);
    assert_eq!(a.tasks().len() + a.events().len() + a.memos().len(), 0);
    assert_eq!(a.project_by_name("  INBOX "), Some(ProjectId::INBOX));
    assert_eq!(a.next_ids().project, 2);
}

#[test]
fn inbox_cannot_be_deleted_renamed_or_archived() {
    let mut a = Agenda::new();
    assert_eq!(a.remove_project(ProjectId::INBOX, ts(1)), Err(Error::Inbox));
    assert_eq!(
        a.rename_project(ProjectId::INBOX, "Home", ts(1)),
        Err(Error::Inbox)
    );
    assert_eq!(
        a.archive_project(ProjectId::INBOX, true, ts(1)),
        Err(Error::Inbox)
    );
    assert_eq!(
        a.add_project("inbox", "", ts(1)),
        Err(Error::Held(ProjectId::INBOX))
    );
    assert!(a.project(ProjectId::INBOX).is_some());
}

#[test]
fn a_task_holds_every_field() {
    let mut a = Agenda::new();
    let work = a.add_project("Work", "the day job", ts(5)).unwrap();
    let urgent = a.add_tag("urgent", ts(5)).unwrap();
    let home = a.add_tag("home", ts(5)).unwrap();
    let berlin = a.intern_zone("Europe/Berlin").unwrap();
    let remind = a
        .add_reminders(&[Reminder::new(ReminderSpec::Before(30))])
        .unwrap();
    let body = TaskBody {
        description: a.add_text("with the invoice attached").unwrap(),
        tags: a.add_ids(&[urgent, home]).unwrap(),
        priority: 4,
        due: Some(When {
            date: date(2026, 10, 27),
            clock: Clock::new(15, 0),
            zone: berlin,
        }),
        date_phrase: a.add_text("tomorrow at three").unwrap(),
        date_origin: Origin::Relative,
        reminders: remind,
        ..TaskBody::new(a.add_text("Send the invoice").unwrap(), work)
    };
    let series = Series {
        id: a.new_series_id().unwrap(),
        rule: Rule::Days(7),
    };
    let id = a
        .add_task(|id| Task {
            series: Some(series),
            ..Task::new(id, body, Source::Memo(rec(42)), ts(1_000))
        })
        .unwrap();

    let t = a.task(id).unwrap();
    assert_eq!(a.text(t.body.title), "Send the invoice");
    assert_eq!(a.text(t.body.description), "with the invoice attached");
    assert!(!t.done && t.done_at.is_none());
    let due = t.body.due.unwrap();
    assert_eq!(
        (due.date, due.clock),
        (date(2026, 10, 27), Clock::new(15, 0))
    );
    assert_eq!(a.zone(due.zone), "Europe/Berlin");
    assert_eq!(t.body.priority, 4);
    assert_eq!(t.body.project, work);
    assert_eq!(a.ids(t.body.tags).collect::<Vec<_>>(), [urgent, home]);
    assert_eq!(a.reminders(t.body.reminders).len(), 1);
    assert_eq!(t.series, Some(series));
    assert_eq!(t.source, Source::Memo(rec(42)));
    assert_eq!(a.text(t.body.date_phrase), "tomorrow at three");
    assert_eq!(t.body.date_origin, Origin::Relative);
    assert_eq!((t.created, t.changed), (ts(1_000), ts(1_000)));
    assert_eq!(a.text(t.remote_id), "");
}

#[test]
fn a_task_marked_done_keeps_its_id_fields_and_memo_link_and_reopening_clears_the_time() {
    let mut a = Agenda::new();
    let title = a.add_text("Pay rent").unwrap();
    let id = a
        .add_task(|id| {
            Task::new(
                id,
                TaskBody::new(title, ProjectId::INBOX),
                Source::Memo(rec(7)),
                ts(10),
            )
        })
        .unwrap();
    let before = *a.task(id).unwrap();

    let t = a.task_mut(id).unwrap();
    (t.done, t.done_at, t.changed) = (true, Some(ts(50)), ts(50));
    let done = *a.task(id).unwrap();
    assert_eq!(
        (done.id, done.body, done.source),
        (before.id, before.body, before.source)
    );
    assert!(done.done && a.tasks().len() == 1);

    let t = a.task_mut(id).unwrap();
    (t.done, t.done_at) = (false, None);
    assert!(a.task(id).unwrap().done_at.is_none());
}

#[test]
fn ids_are_never_reused_not_even_after_a_deletion() {
    let mut a = Agenda::new();
    let first = task(&mut a, "one", ProjectId::INBOX);
    let second = task(&mut a, "two", ProjectId::INBOX);
    assert!(a.remove_task(second).is_some());
    let third = task(&mut a, "three", ProjectId::INBOX);
    assert!(first < second && second < third);
    assert_eq!(a.next_ids().task, third.get() + 1);
    assert!(a.task(second).is_none());
}

#[test]
fn restoring_keeps_the_counters_above_every_id_and_a_counter_never_goes_down() {
    let mut a = Agenda::new();
    let title = a.add_text("restored").unwrap();
    let id = TaskId::new(40).unwrap();
    a.restore_task(Task::new(
        id,
        TaskBody::new(title, ProjectId::INBOX),
        Source::Page,
        ts(1),
    ))
    .unwrap();
    assert_eq!(a.next_ids().task, 41);
    assert_eq!(
        a.restore_task(Task::new(
            id,
            TaskBody::new(title, ProjectId::INBOX),
            Source::Page,
            ts(1)
        )),
        Err(Error::Exists)
    );
    a.set_next_ids(NextIds {
        task: 100,
        ..NextIds::default()
    });
    assert_eq!(a.next_ids().task, 100);
    a.set_next_ids(NextIds::default());
    assert_eq!(a.next_ids().task, 100);
    assert_eq!(a.next_ids().project, 2);
    assert_eq!(task(&mut a, "next", ProjectId::INBOX).get(), 100);
}

#[test]
fn tables_stay_sorted_and_lookups_find_every_item() {
    let mut a = Agenda::new();
    let ids: Vec<_> = (0..50)
        .map(|i| task(&mut a, &format!("t{i}"), ProjectId::INBOX))
        .collect();
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(a.text(a.task(*id).unwrap().body.title), format!("t{i}"));
    }
    let listed: Vec<_> = a.tasks().map(|t| t.id).collect();
    assert_eq!(listed, ids);
    assert!(a.task(TaskId::new(9_999).unwrap()).is_none());
}

#[test]
fn an_event_without_a_start_time_is_all_day_and_one_without_a_start_is_undated() {
    let mut a = Agenda::new();
    let zone = a.intern_zone("Europe/Berlin").unwrap();
    let day = event(&mut a, "Fair");
    let at_noon = event(&mut a, "Lunch");
    let nowhere = event(&mut a, "Sometime");
    a.event_mut(day).unwrap().start = Some(When {
        date: date(2026, 10, 30),
        clock: None,
        zone,
    });
    a.event_mut(at_noon).unwrap().start = Some(When {
        date: date(2026, 10, 30),
        clock: Clock::new(12, 0),
        zone,
    });

    let (day, at_noon, nowhere) = (
        a.event(day).unwrap(),
        a.event(at_noon).unwrap(),
        a.event(nowhere).unwrap(),
    );
    assert!(day.all_day() && !day.is_undated());
    assert!(!at_noon.all_day() && !at_noon.is_undated());
    assert!(!nowhere.all_day() && nowhere.is_undated());
    assert_eq!(
        at_noon.end,
        End::Point,
        "no end is a point, never an invented one"
    );
}

#[test]
fn an_event_holds_place_people_notes_and_reminders() {
    let mut a = Agenda::new();
    let title = a.add_text("Dinner").unwrap();
    let people = a.add_texts(&["Ana", "Ben"]).unwrap();
    let place = a.add_text("Luigi's").unwrap();
    let notes = a.add_text("bring wine").unwrap();
    let reminders = a
        .add_reminders(&[Reminder::new(ReminderSpec::Before(60))])
        .unwrap();
    let id = a
        .add_event(|id| Event {
            people,
            place,
            notes,
            reminders,
            end: End::Length(90),
            ..Event::new(id, title, Source::Memo(rec(3)), ts(9))
        })
        .unwrap();
    let e = a.event(id).unwrap();
    assert_eq!(a.texts(e.people).collect::<Vec<_>>(), ["Ana", "Ben"]);
    assert_eq!(
        (a.text(e.place), a.text(e.notes)),
        ("Luigi's", "bring wine")
    );
    assert_eq!(e.end, End::Length(90));
    assert_eq!(a.reminders(e.reminders)[0].state, ReminderState::Pending);
}

#[test]
fn a_project_is_found_by_its_name_apart_from_case_spaces_and_accents() {
    let mut a = Agenda::new();
    let id = a.add_project("Büro  Umzug", "", ts(1)).unwrap();
    for spoken in ["büro umzug", "BURO-UMZUG", " buro_umzug "] {
        assert_eq!(a.project_by_name(spoken), Some(id), "{spoken}");
    }
    assert_eq!(a.add_project("Buro umzug", "", ts(2)), Err(Error::Held(id)));
    assert_eq!(a.project_by_name("Umzug"), None);
    assert_eq!(a.text(a.project(id).unwrap().title), "Büro  Umzug");
}

/// An alias is found like a name (case, spaces and accents folded),
/// and the refusals name the project that holds the name.
#[test]
fn an_alias_is_found_like_a_name_and_a_taken_one_names_its_holder() {
    let mut a = Agenda::new();
    let nota = a.add_project("microNOTA", "", ts(1)).unwrap();
    let home = a.add_project("Home", "", ts(1)).unwrap();
    a.set_aliases(nota, &["Nota project", "Büro"]).unwrap();
    assert_eq!(
        a.aliases(nota).collect::<Vec<_>>(),
        ["Nota project", "Büro"]
    );
    for spoken in ["nota PROJECT", "Nota-Project", "buro", "BÜRO"] {
        assert_eq!(a.project_by_name(spoken), Some(nota), "{spoken}");
    }
    assert_eq!(a.project_by_name("microNOTA"), Some(nota));
    assert_eq!(
        a.project_by_name("Nota"),
        None,
        "an alias is whole, not a prefix"
    );
    assert_eq!(
        a.set_aliases(home, &["buro"]),
        Err(Error::Held(nota)),
        "accents folded"
    );
    assert_eq!(
        a.set_aliases(home, &["MICRONOTA"]),
        Err(Error::Held(nota)),
        "a name"
    );
    assert_eq!(
        a.set_aliases(home, &["house", "Nota Project"]),
        Err(Error::Held(nota))
    );
    assert_eq!(a.aliases(home).count(), 0, "a refused list changes nothing");
    assert_eq!(a.add_project("Büro", "", ts(2)), Err(Error::Held(nota)));
    assert_eq!(
        a.rename_project(home, "nota project", ts(2)),
        Err(Error::Held(nota))
    );
    assert_eq!(a.set_aliases(home, &["Haus"]), Ok(()));
}

#[test]
fn an_aliases_own_rules_are_the_count_the_name_and_no_repeats() {
    let mut a = Agenda::new();
    let id = a.add_project("Work", "", ts(1)).unwrap();
    assert_eq!(
        a.set_aliases(id, &["work"]),
        Err(Error::Held(id)),
        "its own name"
    );
    assert_eq!(
        a.set_aliases(id, &["Job", "job "]),
        Err(Error::Held(id)),
        "twice"
    );
    assert_eq!(a.set_aliases(id, &["Job", " - "]), Err(Error::Empty));
    let five = ["a1", "a2", "a3", "a4", "a5"];
    assert_eq!(five.len(), crate::params::P_ALIASES_MAX);
    a.set_aliases(id, &five).unwrap();
    assert_eq!(
        a.set_aliases(id, &["a1", "a2", "a3", "a4", "a5", "a6"]),
        Err(Error::TooLong)
    );
    assert_eq!(a.aliases(id).count(), 5, "the refused list left the five");
    a.set_aliases(id, &[]).unwrap();
    assert_eq!(a.aliases(id).count(), 0);
    assert_eq!(a.project_by_name("a1"), None);
    assert_eq!(
        a.set_aliases(ProjectId::new(99).unwrap(), &["x"]),
        Err(Error::Missing)
    );
}

#[test]
fn renaming_a_project_to_one_of_its_aliases_drops_that_alias() {
    let mut a = Agenda::new();
    let id = a.add_project("microNOTA", "", ts(1)).unwrap();
    a.set_aliases(id, &["Nota", "Project N"]).unwrap();
    a.rename_project(id, "nota", ts(2)).unwrap();
    assert_eq!(a.aliases(id).collect::<Vec<_>>(), ["Project N"]);
    assert_eq!(a.project_by_name("microNOTA"), None, "the old name is free");
    assert_eq!(a.project_by_name(" nota-"), Some(id));
}

#[test]
fn projects_get_increasing_orders_and_the_page_can_rename_and_archive_them() {
    let mut a = Agenda::new();
    let one = a.add_project("One", "", ts(1)).unwrap();
    let two = a.add_project("Two", "", ts(1)).unwrap();
    assert!(a.project(one).unwrap().order < a.project(two).unwrap().order);
    assert_eq!(a.rename_project(two, "one", ts(2)), Err(Error::Held(one)));
    a.rename_project(two, "Second", ts(3)).unwrap();
    assert_eq!(a.project_by_name("second"), Some(two));
    assert_eq!(a.project_by_name("two"), None);
    a.rename_project(two, "SECOND", ts(4)).unwrap();
    a.archive_project(two, true, ts(5)).unwrap();
    let p = a.project(two).unwrap();
    assert!(p.archived);
    assert_eq!(p.changed, ts(5));
    assert_eq!(
        a.rename_project(ProjectId::new(77).unwrap(), "x", ts(1)),
        Err(Error::Missing)
    );
}

#[test]
fn deleting_a_project_moves_its_tasks_to_inbox_and_stamps_them() {
    let mut a = Agenda::new();
    let gone = a.add_project("Gone", "", ts(1)).unwrap();
    let kept = a.add_project("Kept", "", ts(1)).unwrap();
    let in_gone = task(&mut a, "a", gone);
    let in_kept = task(&mut a, "b", kept);
    a.remove_project(gone, ts(900)).unwrap();
    assert_eq!(a.task(in_gone).unwrap().body.project, ProjectId::INBOX);
    assert_eq!(a.task(in_gone).unwrap().changed, ts(900));
    assert_eq!(a.task(in_kept).unwrap().body.project, kept);
    assert_eq!(a.task(in_kept).unwrap().changed, ts(100));
    assert_eq!(a.tasks_in(ProjectId::INBOX).count(), 1);
    assert_eq!(a.project_by_name("gone"), None);
    assert_eq!(a.remove_project(gone, ts(1)), Err(Error::Missing));
}

#[test]
fn a_tag_is_found_by_key_and_deleting_it_takes_it_off_the_tasks_without_touching_shared_lists() {
    let mut a = Agenda::new();
    let keep = a.add_tag("Keep", ts(1)).unwrap();
    let drop = a.add_tag("Fältchen", ts(1)).unwrap();
    assert_eq!(a.tag_by_name("faltchen"), Some(drop));
    assert_eq!(a.add_tag("FALTCHEN", ts(1)), Err(Error::Exists));

    let shared = a.add_ids(&[keep, drop]).unwrap();
    let mut made = Vec::new();
    for title in ["first", "second"] {
        let title = a.add_text(title).unwrap();
        let body = TaskBody {
            tags: shared,
            ..TaskBody::new(title, ProjectId::INBOX)
        };
        made.push(
            a.add_task(|id| Task::new(id, body, Source::Page, ts(100)))
                .unwrap(),
        );
    }
    let untouched = task(&mut a, "plain", ProjectId::INBOX);
    assert_eq!(a.tasks_tagged(drop).count(), 2);

    a.remove_tag(drop, ts(700)).unwrap();
    assert_eq!(a.tasks_tagged(drop).count(), 0);
    assert_eq!(a.tasks_tagged(keep).count(), 2);
    for id in made {
        let t = a.task(id).unwrap();
        assert_eq!(a.ids(t.body.tags).collect::<Vec<_>>(), [keep]);
        assert_eq!(t.changed, ts(700));
    }
    assert_eq!(a.task(untouched).unwrap().changed, ts(100));
    assert_eq!(a.tag_by_name("faltchen"), None);
}

#[test]
fn a_memo_result_holds_every_field_and_one_per_recording() {
    let mut a = Agenda::new();
    let model = a.intern_model("gpt-test").unwrap();
    let again = a.intern_model("gpt-test").unwrap();
    assert_eq!(model, again, "a model id is kept once");
    let t = task(&mut a, "from the memo", ProjectId::INBOX);
    let record = MemoRecord {
        memo: rec(12),
        title: a.add_text("Planning the week").unwrap(),
        summary: a.add_texts(&["one", "two", "three"]).unwrap(),
        tags: a.add_ids::<TagId>(&[]).unwrap(),
        people: a.add_texts(&["Ana"]).unwrap(),
        projects: a.add_ids(&[ProjectId::INBOX]).unwrap(),
        tasks: a.add_ids(&[t]).unwrap(),
        events: Default::default(),
        changes: Default::default(),
        notes: a.add_texts(&["No task found for \"the dentist\""]).unwrap(),
        model,
        schema: 1,
        at: ts(5_000),
        usage: None,
    };
    a.add_memo(record).unwrap();
    assert_eq!(a.add_memo(record), Err(Error::Exists));

    let r = a.memo(rec(12)).unwrap();
    assert_eq!(a.text(r.title), "Planning the week");
    assert_eq!(a.texts(r.summary).count(), 3);
    assert_eq!(a.texts(r.people).collect::<Vec<_>>(), ["Ana"]);
    assert_eq!(a.ids(r.tasks).collect::<Vec<_>>(), [t]);
    assert_eq!(
        (a.model(r.model), r.schema, r.at),
        ("gpt-test", 1, ts(5_000))
    );
    assert!(a.memo(rec(13)).is_none());
}

#[test]
fn memo_results_may_arrive_in_any_order_and_are_found() {
    let mut a = Agenda::new();
    let model = a.intern_model("m").unwrap();
    for n in [30, 10, 20] {
        let record = MemoRecord {
            memo: rec(n),
            title: TextRef::EMPTY,
            summary: Default::default(),
            tags: Default::default(),
            people: Default::default(),
            projects: Default::default(),
            tasks: Default::default(),
            events: Default::default(),
            changes: Default::default(),
            notes: Default::default(),
            model,
            schema: 1,
            at: ts(1),
            usage: None,
        };
        a.add_memo(record).unwrap();
    }
    let order: Vec<_> = a.memos().map(|m| m.memo.number()).collect();
    assert_eq!(order, [10, 20, 30]);
    assert!(a.remove_memo(rec(20)).is_some());
    assert!(a.memo(rec(20)).is_none() && a.memo(rec(10)).is_some());
}

#[test]
fn zones_are_kept_once() {
    let mut a = Agenda::new();
    let berlin = a.intern_zone("Europe/Berlin").unwrap();
    let paris = a.intern_zone("Europe/Paris").unwrap();
    assert_ne!(berlin, paris);
    assert_eq!(a.intern_zone("Europe/Berlin").unwrap(), berlin);
    assert_eq!(
        (a.zone(berlin), a.zone(paris)),
        ("Europe/Berlin", "Europe/Paris")
    );
    let before = a.footprint().used;
    a.intern_zone("Europe/Berlin").unwrap();
    assert_eq!(a.footprint().used, before);
}

#[test]
fn questions_and_change_records_get_ids_from_their_own_counters() {
    let mut a = Agenda::new();
    let t = task(&mut a, "Call the dentist", ProjectId::INBOX);
    let phrase = a.add_text("the dentist task").unwrap();
    let candidates = a.add_items(&[ItemRef::Task(t)]).unwrap();
    let q = a
        .add_question(|id| Question {
            id,
            memo: rec(5),
            text: TextRef::EMPTY,
            pending: Pending::Change {
                kind: ChangeKind::Done,
                phrase,
                new_date: None,
                new_clock: None,
                origin: Origin::Unknown,
            },
            candidates,
            answer: None,
            asked: ts(10),
            moment: None,
        })
        .unwrap();
    let c = a
        .add_change(|id| ChangeRecord {
            id,
            memo: rec(5),
            kind: ChangeKind::Done,
            item: ItemRef::Task(t),
            title: phrase,
            phrase,
            before: Fields::Done {
                done: false,
                done_at: None,
            },
            after: Fields::Done {
                done: true,
                done_at: Some(ts(11)),
            },
            at: ts(11),
            stamp: ts(11),
            undone: false,
        })
        .unwrap();
    assert_eq!((q.get(), c.get()), (1, 1));
    assert_eq!(
        a.items(a.question(q).unwrap().candidates),
        [ItemRef::Task(t)]
    );
    assert!(!a.change(c).unwrap().undone);
    a.remove_question(q).unwrap();
    assert!(a.question(q).is_none());
    let next = a
        .add_question(|id| Question {
            id,
            memo: rec(5),
            text: TextRef::EMPTY,
            pending: Pending::Reminder {
                item: ItemRef::Task(t),
                phrase,
            },
            candidates: Default::default(),
            answer: None,
            asked: ts(12),
            moment: Some(ts(20)),
        })
        .unwrap();
    assert_eq!(next.get(), 2, "a removed question's id is not reused");
}

#[test]
fn the_debug_form_of_the_agenda_never_prints_a_word_of_a_memo() {
    let mut a = Agenda::new();
    task(&mut a, "secret surprise party", ProjectId::INBOX);
    a.add_project("hidden plans", "", ts(1)).unwrap();
    assert!(!format!("{a:?}").contains("surprise"));
    assert!(!format!("{:?}", a.tasks().next().unwrap()).contains("surprise"));
}

#[test]
fn restoring_inbox_takes_its_description_and_order_and_keeps_its_title() {
    let mut a = Agenda::new();
    a.restore_project(
        ProjectId::INBOX,
        "Inbox",
        "everything unfiled",
        false,
        0,
        ts(9),
    )
    .unwrap();
    let inbox = a.project(ProjectId::INBOX).unwrap();
    assert_eq!(a.text(inbox.description), "everything unfiled");
    assert_eq!(inbox.changed, ts(9));
    assert_eq!(a.projects().len(), 1);
    a.restore_project(ProjectId::new(5).unwrap(), "Work", "", true, 3, ts(9))
        .unwrap();
    assert!(a.project(ProjectId::new(5).unwrap()).unwrap().archived);
    assert_eq!(a.next_ids().project, 6);
    assert_eq!(a.add_project("Home", "", ts(10)).unwrap().get(), 6);
}

fn work_with_alpha_and_beta() -> (Agenda, ProjectId, ProjectId, ProjectId) {
    let mut a = Agenda::new();
    let work = a.add_project("Work", "", ts(1)).unwrap();
    let alpha = a.add_project("Alpha", "", ts(1)).unwrap();
    let beta = a.add_project("Beta", "", ts(1)).unwrap();
    a.set_parent(alpha, Some(work)).unwrap();
    a.set_parent(beta, Some(work)).unwrap();
    (a, work, alpha, beta)
}

/// (`P_SUBPROJECT_DEPTH` = 1): a sub-project has no sub-projects, a parent has
/// no parent, `Inbox` is neither, and a project is not its own parent.
#[test]
fn a_project_goes_one_level_deep_and_inbox_is_neither_parent_nor_child() {
    let (mut a, work, alpha, beta) = work_with_alpha_and_beta();
    let home = a.add_project("Home", "", ts(1)).unwrap();
    assert_eq!(a.parent_of(alpha), Some(work));
    assert_eq!(
        a.children_of(work).map(|p| p.id).collect::<Vec<_>>(),
        [alpha, beta]
    );
    assert_eq!(
        a.set_parent(home, Some(alpha)),
        Err(Error::Parent),
        "a child"
    );
    assert_eq!(
        a.set_parent(work, Some(home)),
        Err(Error::Parent),
        "has children"
    );
    assert_eq!(a.set_parent(home, Some(home)), Err(Error::Parent), "itself");
    assert_eq!(
        a.set_parent(home, Some(ProjectId::INBOX)),
        Err(Error::Parent)
    );
    assert_eq!(
        a.set_parent(ProjectId::INBOX, Some(work)),
        Err(Error::Inbox)
    );
    assert_eq!(
        a.set_parent(home, Some(ProjectId::new(99).unwrap())),
        Err(Error::Missing)
    );
    assert_eq!(a.parent_of(home), None, "a refusal changes nothing");
    a.set_parent(alpha, None).unwrap();
    assert_eq!(a.parent_of(alpha), None);
    a.set_parent(beta, None).unwrap();
    a.set_parent(work, Some(home)).unwrap();
    assert_eq!(
        a.parent_of(work),
        Some(home),
        "no children left: now a child"
    );
}

/// A parent may hold tasks of its own; the sub-project's are not the parent's.
#[test]
fn a_parent_may_hold_tasks_of_its_own() {
    let (mut a, work, alpha, _) = work_with_alpha_and_beta();
    task(&mut a, "Plan the quarter", work);
    task(&mut a, "Write the spec", alpha);
    assert_eq!(a.tasks_in(work).count(), 1);
    assert_eq!(a.tasks_in(alpha).count(), 1);
}

/// Archiving a parent archives its sub-projects (and stamps them); restoring a
/// parent restores none, and a second archive does not touch a sub-project restored since.
#[test]
fn archiving_a_parent_archives_its_sub_projects_once() {
    let (mut a, work, alpha, beta) = work_with_alpha_and_beta();
    let home = a.add_project("Home", "", ts(1)).unwrap();
    a.archive_project(work, true, ts(50)).unwrap();
    for id in [work, alpha, beta] {
        assert!(a.project(id).unwrap().archived, "{id:?}");
    }
    assert_eq!(a.project(alpha).unwrap().changed, ts(50));
    assert!(!a.project(home).unwrap().archived);
    a.archive_project(work, false, ts(60)).unwrap();
    assert!(!a.project(work).unwrap().archived);
    assert!(
        a.project(alpha).unwrap().archived,
        "restoring cascades nowhere"
    );
    a.archive_project(alpha, false, ts(70)).unwrap();
    a.archive_project(work, true, ts(80)).unwrap();
    assert!(
        a.project(alpha).unwrap().archived,
        "archived with its parent again"
    );
    a.archive_project(alpha, false, ts(90)).unwrap();
    a.archive_project(work, true, ts(100)).unwrap();
    assert!(
        !a.project(alpha).unwrap().archived,
        "a parent that was archived already archives nothing again"
    );
}

/// Deleting a parent makes its sub-projects top-level projects, their tasks stay
/// with them, and the parent's own tasks go to `Inbox`; merging a parent away does the same.
#[test]
fn deleting_a_parent_lifts_its_sub_projects() {
    let (mut a, work, alpha, beta) = work_with_alpha_and_beta();
    let own = task(&mut a, "Plan the quarter", work);
    let kept = task(&mut a, "Write the spec", alpha);
    a.remove_project(work, ts(70)).unwrap();
    assert_eq!(a.parent_of(alpha), None);
    assert_eq!(a.parent_of(beta), None);
    assert_eq!(a.project(alpha).unwrap().changed, ts(70));
    assert_eq!(a.task(kept).unwrap().body.project, alpha);
    assert_eq!(a.task(own).unwrap().body.project, ProjectId::INBOX);
    assert!(a.project_by_name("Alpha").is_some());
}
