// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `P_CAPACITY`, the allocation count per stored item, the byte total and compaction.

use super::model::{date, ts};
use crate::agenda::arena::TextRef;
use crate::agenda::model::{
    Agenda, ChangeId, ChangeRecord, Error, Event, Kind, MemoRecord, Pending, ProjectId, Question,
    QuestionId, Reminder, ReminderSpec, Source, Tag, TagId, Task, TaskBody, TaskId, When, BLOCKS,
};
use crate::date::Clock;
use crate::params::P_CAPACITY;
use crate::recording::RecordingId;

fn assert_copy<T: Copy>() {}

/// Every record owns no heap, so a stored item costs no allocation of its own.
#[test]
fn every_record_is_plain_copy_data() {
    assert_copy::<Task>();
    assert_copy::<TaskBody>();
    assert_copy::<Event>();
    assert_copy::<MemoRecord>();
    assert_copy::<Question>();
    assert_copy::<ChangeRecord>();
    assert_copy::<Tag>();
    assert_copy::<Pending>();
    assert_copy::<Reminder>();
}

struct Counter {
    last: [usize; BLOCKS],
    allocations: usize,
}

impl Counter {
    fn new(a: &Agenda) -> Counter {
        Counter {
            last: a.capacities(),
            allocations: 0,
        }
    }

    /// A `Vec` allocates only when its capacity changes.
    fn see(&mut self, a: &Agenda) {
        let now = a.capacities();
        self.allocations += now.iter().zip(&self.last).filter(|(n, l)| n != l).count();
        self.last = now;
    }
}

/// One memo's worth of realistic content: 2 tasks, 1 event, a result with its lists.
fn fill_memo(
    a: &mut Agenda,
    n: u32,
    project: ProjectId,
    tags: [TagId; 2],
    model: crate::agenda::model::Sym,
) {
    let zone = a.intern_zone("Europe/Berlin").unwrap();
    let rec = RecordingId::new(n).unwrap();
    let mut tasks = Vec::new();
    for k in 0..2 {
        let body = TaskBody {
            description: a
                .add_text(&format!(
                    "A description of task {k} of memo {n}, long enough to matter."
                ))
                .unwrap(),
            tags: a.add_ids(&tags).unwrap(),
            priority: 2,
            due: Some(When {
                date: date(2026, 11, 1 + (n % 28) as u8),
                clock: Clock::new(9, 30),
                zone,
            }),
            date_phrase: a.add_text("next week on the second").unwrap(),
            reminders: a
                .add_reminders(&[Reminder::new(ReminderSpec::Before(15))])
                .unwrap(),
            ..TaskBody::new(
                a.add_text(&format!("Task {k} of memo {n}")).unwrap(),
                project,
            )
        };
        tasks.push(
            a.add_task(|id| Task::new(id, body, Source::Memo(rec), ts(i64::from(n))))
                .unwrap(),
        );
    }
    let event_title = a.add_text(&format!("Event of memo {n}")).unwrap();
    let people = a.add_texts(&["Ana", "Ben"]).unwrap();
    let place = a.add_text("The usual place").unwrap();
    let event = a
        .add_event(|id| Event {
            people,
            place,
            start: Some(When {
                date: date(2026, 12, 1 + (n % 28) as u8),
                clock: None,
                zone,
            }),
            ..Event::new(id, event_title, Source::Memo(rec), ts(i64::from(n)))
        })
        .unwrap();
    let record = MemoRecord {
        memo: rec,
        title: a.add_text(&format!("Planning, part {n}")).unwrap(),
        summary: a
            .add_texts(&["First point of it", "Second point", "Third"])
            .unwrap(),
        tags: a.add_ids(&tags).unwrap(),
        people: a.add_texts(&["Ana", "Ben"]).unwrap(),
        projects: a.add_ids(&[project]).unwrap(),
        tasks: a.add_ids(&tasks).unwrap(),
        events: a.add_ids(&[event]).unwrap(),
        changes: Default::default(),
        notes: a.add_texts(&["One note of what was cut"]).unwrap(),
        model,
        schema: 1,
        at: ts(i64::from(n)),
        usage: None,
    };
    a.add_memo(record).unwrap();
}

/// Fills to the memo count; the tasks and events of the memos are topped up to the task and
/// event limits afterwards.
pub(crate) fn filled() -> (Agenda, usize, usize) {
    let mut a = Agenda::new();
    let mut counter = Counter::new(&a);
    let model = a.intern_model("test-model").unwrap();
    let projects: Vec<_> = (0..P_CAPACITY.projects)
        .map(|i| {
            a.add_project(&format!("Project number {i}"), "a description", ts(1))
                .unwrap()
        })
        .collect();
    let tags: Vec<_> = (0..P_CAPACITY.tags)
        .map(|i| a.add_tag(&format!("tag {i}"), ts(1)).unwrap())
        .collect();
    let mut items = projects.len() + tags.len();
    for n in 1..=P_CAPACITY.memos {
        let at = n as usize;
        fill_memo(
            &mut a,
            n,
            projects[at % projects.len()],
            [tags[at % tags.len()], tags[(at + 1) % tags.len()]],
            model,
        );
        items += 4;
        counter.see(&a);
    }
    let title = a.add_text("a page task").unwrap();
    while a.slots().tasks > 0 {
        a.add_task(|id| {
            Task::new(
                id,
                TaskBody::new(title, ProjectId::INBOX),
                Source::Page,
                ts(2),
            )
        })
        .unwrap();
        items += 1;
        counter.see(&a);
    }
    (a, items, counter.allocations)
}

#[test]
fn the_agenda_fills_to_p_capacity_and_refuses_one_more_of_each_kind() {
    let (mut a, _, _) = filled();
    let c = P_CAPACITY;
    assert_eq!(a.memos().len(), c.memos as usize);
    assert_eq!(a.tasks().len(), c.tasks as usize);
    assert_eq!(
        a.projects().len(),
        c.projects as usize + 1,
        "Inbox is not counted"
    );
    assert_eq!(a.tags().len(), c.tags as usize);

    let title = a.add_text("one too many").unwrap();
    let before = a.footprint();
    assert_eq!(
        a.add_task(|id| Task::new(
            id,
            TaskBody::new(title, ProjectId::INBOX),
            Source::Page,
            ts(3)
        )),
        Err(Error::Full(Kind::Task))
    );
    assert_eq!(
        a.add_project("One too many", "", ts(3)),
        Err(Error::Full(Kind::Project))
    );
    assert_eq!(
        a.add_tag("one too many", ts(3)),
        Err(Error::Full(Kind::Tag))
    );
    assert_eq!(
        a.add_memo(
            a.memo(RecordingId::new(1).unwrap())
                .copied()
                .map(|m| MemoRecord {
                    memo: RecordingId::new(5_000).unwrap(),
                    ..m
                })
                .unwrap()
        ),
        Err(Error::Full(Kind::Memo))
    );
    assert_eq!(a.footprint().used, before.used, "a refusal changes nothing");
    assert_eq!(a.tasks().len(), c.tasks as usize);
}

#[test]
fn events_stop_at_their_limit_too() {
    let mut a = Agenda::new();
    let title = a.add_text("e").unwrap();
    for _ in 0..P_CAPACITY.events {
        a.add_event(|id| Event::new(id, title, Source::Page, ts(1)))
            .unwrap();
    }
    assert_eq!(a.slots().events, 0);
    assert_eq!(
        a.add_event(|id| Event::new(id, title, Source::Page, ts(1))),
        Err(Error::Full(Kind::Event))
    );
    assert_eq!(a.events().len(), P_CAPACITY.events as usize);
}

#[test]
fn a_full_agenda_allocates_in_a_few_large_blocks_and_not_per_item() {
    let (a, items, allocations) = filled();
    let footprint = a.footprint();
    eprintln!(
        "{items} items filled with {allocations} allocations, {} heap blocks, \
         {} bytes in use, {} bytes reserved (size_of: Task {}, Event {}, MemoRecord {})",
        footprint.blocks,
        footprint.used,
        footprint.reserved,
        std::mem::size_of::<Task>(),
        std::mem::size_of::<Event>(),
        std::mem::size_of::<MemoRecord>(),
    );
    assert!(footprint.blocks <= BLOCKS);
    // A `Vec` that doubles allocates about log2(n) times: nowhere near one per item.
    assert!(allocations <= BLOCKS * 24, "{allocations} allocations");
    assert!(
        allocations * 20 < items,
        "{allocations} allocations for {items} items"
    );
    assert!(
        footprint.reserved < 2 * 1024 * 1024,
        "{} bytes reserved",
        footprint.reserved
    );
}

#[test]
fn reading_a_full_agenda_allocates_nothing() {
    let (a, _, _) = filled();
    let blocks = a.capacities();
    for t in a.tasks() {
        assert!(!a.text(t.body.title).is_empty());
        assert_eq!(
            a.ids(t.body.tags).count(),
            if t.source == Source::Page { 0 } else { 2 }
        );
    }
    for e in a.events() {
        assert_eq!(a.texts(e.people).count(), 2);
    }
    assert!(a.project_by_name("PROJECT number 99").is_some());
    assert!(a.tag_by_name("Tag 5").is_some());
    let tag = a.tag_by_name("tag 7").unwrap();
    assert_eq!(a.tasks_tagged(tag).count(), 2 * 2 * (1_000 / 200));
    let project = a.project_by_name("project number 3").unwrap();
    assert_eq!(a.tasks_in(project).count(), 2 * 10);
    assert_eq!(a.capacities(), blocks);
}

#[test]
fn compaction_drops_what_edits_left_behind_and_keeps_every_reading() {
    let (mut a, _, _) = filled();
    let ids: Vec<TaskId> = a.tasks().map(|t| t.id).take(300).collect();
    for id in &ids {
        let title = a
            .add_text(&format!("Edited title of {}", id.get()))
            .unwrap();
        a.task_mut(*id).unwrap().body.title = title;
    }
    for id in ids.iter().take(100) {
        a.remove_task(*id).unwrap();
    }
    let dump = |a: &Agenda| -> Vec<String> {
        a.tasks()
            .map(|t| {
                format!(
                    "{} {} {:?} {:?} {}",
                    t.id.get(),
                    a.text(t.body.title),
                    a.ids(t.body.tags).collect::<Vec<_>>(),
                    a.reminders(t.body.reminders)
                        .iter()
                        .map(|r| r.spec)
                        .collect::<Vec<_>>(),
                    a.text(t.body.date_phrase)
                )
            })
            .chain(a.events().map(|e| {
                format!(
                    "{} {:?}",
                    a.text(e.title),
                    a.texts(e.people).collect::<Vec<_>>()
                )
            }))
            .chain(a.memos().map(|m| {
                format!(
                    "{} {:?} {}",
                    a.text(m.title),
                    a.texts(m.summary).collect::<Vec<_>>(),
                    a.model(m.model)
                )
            }))
            .chain(
                a.projects()
                    .map(|p| format!("{} {}", a.text(p.title), a.text(p.key))),
            )
            .chain(
                a.tags()
                    .map(|t| format!("{} {}", a.text(t.name), a.text(t.key))),
            )
            .collect()
    };
    let before = dump(&a);
    let used = a.footprint().used;

    let freed = a.compact();
    assert!(freed > 0, "the 300 replaced titles are garbage");
    assert_eq!(a.footprint().used, used - freed);
    assert_eq!(dump(&a), before);
    assert_eq!(a.compact(), 0, "nothing left to drop");
    assert_eq!(dump(&a), before);
    assert_eq!(
        a.zone(
            a.task(a.tasks().nth(150).unwrap().id)
                .unwrap()
                .body
                .due
                .unwrap()
                .zone
        ),
        "Europe/Berlin"
    );
}

#[test]
fn compaction_gives_each_instance_of_a_series_its_own_reminder_list() {
    let mut a = Agenda::new();
    let title = a.add_text("Water the plants").unwrap();
    let shared = a
        .add_reminders(&[Reminder::new(ReminderSpec::Before(5))])
        .unwrap();
    let body = TaskBody {
        reminders: shared,
        ..TaskBody::new(title, ProjectId::INBOX)
    };
    let first = a
        .add_task(|id| Task::new(id, body, Source::Page, ts(1)))
        .unwrap();
    let second = a
        .add_task(|id| Task::new(id, body, Source::Page, ts(1)))
        .unwrap();
    a.compact();
    let list = a.task(first).unwrap().body.reminders;
    a.reminders_mut(list)[0].state = crate::agenda::model::ReminderState::Alerted;
    let other = a.task(second).unwrap().body.reminders;
    assert_eq!(
        a.reminders(other)[0].state,
        crate::agenda::model::ReminderState::Pending
    );
}

#[test]
fn compaction_keeps_questions_and_change_records_readable() {
    let mut a = Agenda::new();
    let title = a.add_text("Call the dentist").unwrap();
    let t = a
        .add_task(|id| {
            Task::new(
                id,
                TaskBody::new(title, ProjectId::INBOX),
                Source::Page,
                ts(1),
            )
        })
        .unwrap();
    let phrase = a.add_text("the dentist task").unwrap();
    let candidates = a
        .add_items(&[crate::agenda::model::ItemRef::Task(t)])
        .unwrap();
    let question: QuestionId = a
        .add_question(|id| Question {
            id,
            memo: RecordingId::new(1).unwrap(),
            text: TextRef::EMPTY,
            pending: Pending::Reminder {
                item: crate::agenda::model::ItemRef::Task(t),
                phrase,
            },
            candidates,
            answer: None,
            asked: ts(1),
            moment: None,
        })
        .unwrap();
    let change: ChangeId = a
        .add_change(|id| ChangeRecord {
            id,
            memo: RecordingId::new(1).unwrap(),
            kind: crate::agenda::model::ChangeKind::Done,
            item: crate::agenda::model::ItemRef::Task(t),
            title,
            phrase,
            before: crate::agenda::model::Fields::Done {
                done: false,
                done_at: None,
            },
            after: crate::agenda::model::Fields::Done {
                done: true,
                done_at: Some(ts(2)),
            },
            at: ts(2),
            stamp: ts(2),
            undone: false,
        })
        .unwrap();
    a.add_text("garbage in front").unwrap();
    a.compact();
    let q = a.question(question).unwrap();
    let Pending::Reminder { phrase, .. } = q.pending else {
        unreachable!("the pending kind does not change")
    };
    assert_eq!(a.text(phrase), "the dentist task");
    assert_eq!(a.items(q.candidates).len(), 1);
    let c = a.change(change).unwrap();
    assert_eq!(
        (a.text(c.title), a.text(c.phrase)),
        ("Call the dentist", "the dentist task")
    );
}

/// What the links cost at `P_CAPACITY`. A row carries 48 B of `Option<Link>`
/// whether it is linked or not; the text of a link (id, version, href, occurrence) is in the arena.
/// `profile` is the text of one link by row kind (task, event, list): a small one (CalDAV and Google)
/// and a large one (Graph's ids and `changeKey`s).
fn link_bytes(profile: (usize, usize, usize, usize)) -> (usize, usize, usize) {
    use crate::connect::{Epoch, Link, Slot, Subject};
    let (mut a, _, _) = filled();
    let before = a.footprint();
    let blocks = a.capacities();
    let epoch = Epoch::new(0x3f9a_1c22).unwrap();
    let (id, version, href, occ) = profile;
    let mut subjects: Vec<Subject> = a.tasks().map(|t| Subject::Task(t.id)).collect();
    subjects.extend(a.events().map(|e| Subject::Event(e.id)));
    subjects.extend(a.projects().map(|p| Subject::Project(p.id)));
    for (n, subject) in subjects.iter().enumerate() {
        let slot = if matches!(subject, Subject::Event(_)) {
            Slot::Cal
        } else {
            Slot::Task
        };
        let text = |a: &mut Agenda, len: usize| {
            a.add_text(&format!("{n:08}").repeat(len / 8 + 1)[..len])
                .unwrap()
        };
        let link = Link {
            slot,
            epoch,
            id: text(&mut a, id),
            version: text(&mut a, version),
            ds: ts(5),
            href: text(&mut a, href),
            occ: text(&mut a, occ),
        };
        assert!(a.set_link(*subject, Some(link)));
    }
    let after = a.footprint();
    let grown = a
        .capacities()
        .iter()
        .zip(&blocks)
        .filter(|(n, b)| n != b)
        .count();
    assert!(grown <= 1, "only the arena grows: {grown} blocks changed");
    (
        subjects.len(),
        after.used - before.used,
        after.reserved - before.reserved,
    )
}

#[test]
fn links_at_p_capacity_cost_a_few_hundred_kilobytes_of_psram() {
    use crate::connect::Link;
    assert_eq!(std::mem::size_of::<Option<Link>>(), 48, "a row's link slot");
    let (rows, small, small_reserved) = link_bytes((24, 40, 60, 0));
    let (_, large, large_reserved) = link_bytes((152, 44, 0, 0));
    let (_, largest, _) = link_bytes((200, 60, 200, 40));
    eprintln!(
        "links at P_CAPACITY ({rows} rows): small {small} B in use ({small_reserved} reserved), \
         Graph-sized {large} B ({large_reserved} reserved), largest {largest} B; the 48 B slot in every row is \
         {} B whether linked or not",
        rows * 48
    );
    // the plan's band is 0.3 to 0.7 MB; a link at `K_CONN_LINK_MAX` on every row would be 1.6 MB
    assert!(small < 400 * 1024 && large < 650 * 1024);
    assert!(largest <= rows * crate::connect::LINK_MAX);
}
