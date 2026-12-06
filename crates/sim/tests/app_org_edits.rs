// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! Deleting an organised memo, the page's edits, a power cut at the commit and during the
//! compaction, and the agenda at `P_CAPACITY`, end to end in virtual time: the real `App`, store
//! and `nota_storage::agenda` on an in-memory card. The pure rules and the single-edit cases are
//! `app_edits.rs`.

mod common;

use common::org::{
    agenda_of, event_named, event_op, memo_op, memo_title, on_card, org_device, project_op,
    record_and_organise, reminder_minutes_before, seed, start_of, task_named, task_op, tasks_named,
    unstarted_org_device, MONDAY,
};
use common::{ask_delete, id, long, open_detail, recording_bytes, short};
use nota_core::agenda::edit::{Edit, EventForm, ProjectEdit, TaskForm};
use nota_core::agenda::journal::{apply, snapshot_lines, EndRow, Op, Record, TagRow};
use nota_core::agenda::model::{Agenda, EventId, ReminderSpec, Source, TaskId};
use nota_core::app::Screen;
use nota_core::nav::DialogKind;
use nota_core::organise::queue::{OrgState, Stored};
use nota_core::organise::schema::Round1;
use nota_core::params::{K_JOURNAL_COMPACT, P_CAPACITY, P_WEB_SYNC};
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_core::{Button, UnixSecs};
use nota_sim::model::draft::{self};
use nota_sim::{card_with, home, ms, World};
use nota_storage::{agenda, transcript, MemVfs, Persistence};

const SEEDED_AT: i64 = 1_759_000_000;

fn utc(secs: i64) -> UnixSecs {
    UnixSecs::new(secs)
}

// --- the delete of a memo with items --------------------------------------------------

/// Recordings 1 and 2; memo 1 made two tasks and an event, memo 2 too; each has its open copy.
fn two_organised_memos() -> MemVfs {
    let mut card = card_with(&[1, 2].map(|n| (n, recording_bytes(30))));
    for n in [1, 2] {
        agenda::write_result_text(&mut card, id(n), "{}").expect("an open copy");
    }
    seed(
        &mut card,
        [
            memo_op(1, &[(1, "Pay rent"), (2, "Call Ana")], &[(1, "Lunch")]),
            memo_op(2, &[(3, "Buy milk"), (4, "Send mail")], &[(2, "Dinner")]),
        ],
    );
    card
}

/// From Home to the delete dialog of the selected (newest) memo, YES said: the second question.
fn first_question_answered(world: &mut World) {
    open_detail(world);
    ask_delete(world);
    short(world, Button::A);
}

fn second_question(world: &World) -> bool {
    matches!(
        world.app.screen(),
        Screen::Dialog {
            kind: DialogKind::DeleteItems {
                tasks: 2,
                events: 1
            },
            ..
        }
    )
}

#[test]
fn no_to_the_second_question_keeps_the_items_and_yes_on_another_memo_removes_them() {
    let mut world = org_device(two_organised_memos(), MONDAY, true, false);
    assert!(world.card().contents(&agenda::result_path(id(2))).is_some());

    first_question_answered(&mut world);
    assert!(
        second_question(&world),
        "Also delete 2 tasks, 1 event? {:?}",
        world.app.screen()
    );
    assert!(on_card(&world, 2), "nothing is deleted yet");
    world.run_for(ms(300));
    short(&mut world, Button::B);
    world.run_for(ms(2_000));
    assert_eq!(world.app.screen(), Screen::Memos);
    assert!(!on_card(&world, 2), "the memo went");
    assert!(world.card().contents(&agenda::result_path(id(2))).is_none());
    let agenda = agenda_of(&world);
    assert!(agenda.memo(id(2)).is_none());
    for n in [3, 4] {
        let task = agenda.task(TaskId::new(n).unwrap()).expect("kept");
        assert_eq!(task.source, Source::Deleted, "marked source deleted");
    }
    let event = agenda.event(EventId::new(2).unwrap()).expect("kept");
    assert_eq!(event.source, Source::Deleted);

    // another memo: YES to both
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert_eq!(world.selected(), Some(1));
    ask_delete(&mut world);
    short(&mut world, Button::A);
    assert!(second_question(&world));
    world.run_for(ms(300));
    short(&mut world, Button::A);
    world.run_for(ms(2_000));
    assert!(!on_card(&world, 1));
    assert!(world.card().contents(&agenda::result_path(id(1))).is_none());
    let agenda = agenda_of(&world);
    assert!(agenda.memo(id(1)).is_none());
    for n in [1, 2] {
        assert!(agenda.task(TaskId::new(n).unwrap()).is_none(), "removed");
    }
    assert!(agenda.event(EventId::new(1).unwrap()).is_none());
    assert_eq!(agenda.tasks().len(), 2, "the kept ones stay");

    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    let agenda = agenda_of(&back);
    assert_eq!(agenda.tasks().len(), 2);
    assert_eq!(agenda.events().len(), 1);
    assert_eq!(
        agenda.task(TaskId::new(3).unwrap()).unwrap().source,
        Source::Deleted,
        "after a power cut too"
    );
}

#[test]
fn a_long_a_on_the_second_question_leaves_the_memo_and_its_items() {
    let mut world = org_device(two_organised_memos(), MONDAY, true, false);
    first_question_answered(&mut world);
    assert!(second_question(&world));
    world.run_for(ms(300));
    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert!(on_card(&world, 2));
    assert!(agenda_of(&world).memo(id(2)).is_some());
    assert_eq!(agenda_of(&world).tasks().len(), 4);
}

// --- edits of the page ----------------------------------------------------------------

fn ticket(n: u32) -> Ticket {
    Ticket::new(n)
}

/// A page request, answered within `P_WEB_SYNC`.
fn request(world: &mut World, n: u32, event: WebEvent) -> WebReply {
    let sent = world.now();
    world.request(event);
    world.run_for(P_WEB_SYNC);
    let replies = world.replies.entries_snapshot();
    let reply = replies
        .iter()
        .find(|r| r.item.0 == ticket(n))
        .unwrap_or_else(|| panic!("no reply to ticket {n}"));
    assert!(
        reply.at.get() - sent.get() < P_WEB_SYNC.get(),
        "the reply took {} ms",
        reply.at.get() - sent.get()
    );
    reply.item.1
}

fn task_form(title: &str) -> TaskForm {
    TaskForm {
        title: title.to_owned(),
        description: String::new(),
        project: 1,
        tags: vec![],
        priority: 0,
        due_date: None,
        due_time: None,
        reminders: vec![],
        done: false,
    }
}

fn edit(n: u32, edit: Edit) -> WebEvent {
    WebEvent::Edit {
        ticket: ticket(n),
        edit: Box::new(edit),
    }
}

/// A task in the second project and tags to rename, an event to move, a project to merge.
fn page_card() -> MemVfs {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    let mut lawn = task_op(1, "Water the lawn", None);
    if let Op::TaskSet { task } = &mut lawn {
        task.body.project_id = 3;
    }
    seed(
        &mut card,
        [
            project_op(2, "Kitchen"),
            project_op(3, "Garden"),
            Op::TagSet {
                tag: TagRow {
                    id: 1,
                    title: "errand".to_owned(),
                    changed: SEEDED_AT,
                },
            },
            lawn,
            event_op(1, "Lunch with Anna", "2025-10-10", "12:00", 60),
        ],
    );
    card
}

#[test]
fn the_page_makes_a_task_with_a_reminder_moves_an_event_merges_projects_renames_a_tag() {
    let mut world = org_device(page_card(), MONDAY, true, false);

    let new_task = TaskForm {
        project: 2,
        priority: 2,
        due_date: Some("2025-10-07".to_owned()),
        due_time: Some("10:00".to_owned()),
        reminders: vec![reminder_minutes_before(30)],
        ..task_form("Buy paint")
    };
    assert_eq!(
        request(&mut world, 1, edit(1, Edit::NewTask(new_task))),
        WebReply::SavedAs(2)
    );
    let paint = task_named(&world, "Buy paint").expect("it is on the device");
    assert_eq!(
        paint.body.due.map(|w| w.date.to_string()).as_deref(),
        Some("2025-10-07")
    );
    assert_eq!(
        agenda_of(&world).reminders(paint.body.reminders)[0].spec,
        ReminderSpec::Before(30)
    );
    assert_eq!(
        world.alarm,
        Some(utc(MONDAY + 25 * 3_600 - 30 * 60)),
        "the alarm follows within the same request"
    );

    let lunch = event_named(&world, "Lunch with Anna").unwrap();
    let moved = EventForm {
        title: "Lunch with Anna and Ben".to_owned(),
        start_date: Some("2025-10-10".to_owned()),
        start_time: Some("13:00".to_owned()),
        end: EndRow::Length(60),
        place: "The cafe".to_owned(),
        people: vec!["Anna".to_owned(), "Ben".to_owned()],
        notes: String::new(),
        reminders: vec![],
    };
    let reply = request(
        &mut world,
        2,
        edit(
            2,
            Edit::Event {
                id: lunch.id,
                seen: lunch.changed,
                form: moved,
            },
        ),
    );
    assert_eq!(reply, WebReply::Saved);
    let lunch = event_named(&world, "Lunch with Anna and Ben").expect("the event is on the device");
    assert_eq!(start_of(&lunch).unwrap().1.as_deref(), Some("13:00"));

    let projects = agenda_of(&world).projects().len();
    world
        .commit(Op::ProjectMerge {
            from: 3,
            into: 2,
            alias: false,
        })
        .expect("accepted");
    world.run_for(P_WEB_SYNC);
    assert_eq!(agenda_of(&world).projects().len(), projects - 1);
    let lawn = task_named(&world, "Water the lawn").unwrap();
    assert_eq!(lawn.body.project.get(), 2, "its tasks moved along");

    world
        .commit(Op::TagSet {
            tag: TagRow {
                id: 1,
                title: "errands".to_owned(),
                changed: MONDAY + 120,
            },
        })
        .expect("accepted");
    world.run_for(P_WEB_SYNC);
    let names: Vec<String> = agenda_of(&world)
        .tags()
        .map(|t| agenda_of(&world).text(t.name).to_owned())
        .collect();
    assert_eq!(names, ["errands"]);

    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    assert!(
        task_named(&back, "Buy paint").is_some(),
        "all of it is on the card"
    );
    assert!(event_named(&back, "Lunch with Anna and Ben").is_some());
    assert_eq!(agenda_of(&back).projects().len(), projects - 1);
    assert_eq!(
        back.alarm,
        Some(utc(MONDAY + 25 * 3_600 - 30 * 60)),
        "the alarm is found again from the card"
    );
    assert_eq!(agenda_of(&back).tags().len(), 1);
}

/// The page adds an alias, the device refuses another project's name, a merge that keeps the name
/// leaves the alias on the project that stays, and the page reads it back.
#[test]
fn the_page_adds_an_alias_and_a_merge_keeps_the_merged_name() {
    let mut world = org_device(page_card(), MONDAY, true, false);
    let project = |world: &World, name: &str| {
        let a = agenda_of(world);
        a.project_by_name(name).expect("a project")
    };
    let (kitchen, garden) = (project(&world, "Kitchen"), project(&world, "Garden"));
    let seen = |world: &World, id| agenda_of(world).project(id).expect("project").changed;
    let alias = |text: &str, id, seen| {
        Edit::Project(ProjectEdit::AddAlias {
            id,
            seen,
            alias: text.to_owned(),
        })
    };
    let first = alias("The galley", kitchen, seen(&world, kitchen));
    let reply = request(&mut world, 1, edit(1, first));
    assert_eq!(reply, WebReply::Saved);
    assert_eq!(project(&world, "the GALLEY"), kitchen);
    let second = alias("garden", kitchen, seen(&world, kitchen));
    let reply = request(&mut world, 2, edit(2, second));
    assert_eq!(reply, WebReply::Failed, "another project's name is refused");
    assert_eq!(agenda_of(&world).aliases(kitchen).count(), 1);

    let merge = Edit::Project(ProjectEdit::Merge {
        id: kitchen,
        seen: seen(&world, kitchen),
        into: garden,
        alias: true,
    });
    assert_eq!(request(&mut world, 3, edit(3, merge)), WebReply::Saved);
    let agenda = agenda_of(&world);
    assert!(agenda.project(kitchen).is_none());
    assert_eq!(
        agenda.aliases(garden).collect::<Vec<_>>(),
        ["Kitchen", "The galley"]
    );
    assert_eq!(project(&world, "kitchen"), garden);
}

/// The page puts `Garden` under `Kitchen` through the real app and journal; the device refuses a
/// second level, `Inbox` and a second edit with the old stamp; the card still holds the nesting
/// after a restart, and the page takes it out again.
#[test]
fn the_page_puts_a_project_under_a_parent_and_the_nesting_survives_a_restart() {
    let mut world = org_device(page_card(), MONDAY, true, false);
    let find = |world: &World, name: &str| agenda_of(world).project_by_name(name).expect("project");
    let (kitchen, garden) = (find(&world, "Kitchen"), find(&world, "Garden"));
    let seen = |world: &World, id| agenda_of(world).project(id).expect("project").changed;
    let under = |id, seen, parent| Edit::Project(ProjectEdit::SetParent { id, seen, parent });
    let first = under(garden, seen(&world, garden), Some(kitchen));
    assert_eq!(request(&mut world, 1, edit(1, first)), WebReply::Saved);
    assert_eq!(agenda_of(&world).parent_of(garden), Some(kitchen));

    let stale = under(garden, utc(1), None);
    assert_eq!(
        request(&mut world, 2, edit(2, stale)),
        WebReply::ChangedSince
    );
    let deeper = under(kitchen, seen(&world, kitchen), Some(garden));
    assert_eq!(
        request(&mut world, 3, edit(3, deeper)),
        WebReply::Failed,
        "one level"
    );
    let inbox = nota_core::agenda::model::ProjectId::INBOX;
    let into_inbox = under(kitchen, seen(&world, kitchen), Some(inbox));
    assert_eq!(
        request(&mut world, 4, edit(4, into_inbox)),
        WebReply::Failed
    );
    assert_eq!(agenda_of(&world).parent_of(kitchen), None);

    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(1_500));
    assert_eq!(
        agenda_of(&back).parent_of(garden),
        Some(kitchen),
        "on the card"
    );
    let out = under(garden, seen(&back, garden), None);
    assert_eq!(request(&mut back, 5, edit(5, out)), WebReply::Saved);
    assert_eq!(agenda_of(&back).parent_of(garden), None);
}

#[test]
fn a_save_of_a_task_the_device_changed_in_between_is_refused_with_changed_since() {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    seed(&mut card, [task_op(1, "Call the dentist", None)]);
    let mut world = org_device(card, MONDAY, true, true);
    let seen = task_named(&world, "Call the dentist").unwrap().changed;

    world.model.script(
        id(4),
        1,
        [Round1 {
            changes: vec![draft::change(
                nota_core::organise::schema::ChangeKind::Done,
                "the dentist call",
            )],
            ..draft::round1("Dentist call")
        }],
    );
    world
        .model
        .script(id(4), 2, [draft::follow_up([draft::clear(0, 1)])]);
    record_and_organise(&mut world, 4, "The dentist call is done");
    let task = task_named(&world, "Call the dentist").unwrap();
    assert!(task.done, "the voice changed it");
    assert!(task.changed > seen);

    let stale = Edit::Task {
        id: task.id,
        seen,
        form: TaskForm {
            title: "Call the dentist back".to_owned(),
            ..task_form("")
        },
    };
    let before = world.card().snapshot();
    assert_eq!(
        request(&mut world, 1, edit(1, stale)),
        WebReply::ChangedSince,
    );
    assert_eq!(
        world.card().snapshot(),
        before,
        "never overwritten silently"
    );
    assert!(task_named(&world, "Call the dentist").unwrap().done);

    let fresh = Edit::Task {
        id: task.id,
        seen: task.changed,
        form: TaskForm {
            title: "Call the dentist back".to_owned(),
            done: true,
            ..task_form("")
        },
    };
    assert_eq!(request(&mut world, 2, edit(2, fresh)), WebReply::Saved);
    let task =
        task_named(&world, "Call the dentist back").expect("saved with the values it showed");
    assert!(task.done);
}

// --- a power cut at the commit ----------------------------------------------------

/// Memo 1 transcribed and waiting to be organised.
fn memo_waiting() -> MemVfs {
    let mut card = card_with(&[(1, recording_bytes(30))]);
    transcript::write_transcript(&mut card, id(1), "Send the invoice").expect("a transcript");
    agenda::write_org_state(&mut card, id(1), &agenda::org_line(Stored::Queued, None))
        .expect("a state line");
    card
}

fn invoice() -> Round1 {
    Round1 {
        tasks: vec![draft::task("Send the invoice")],
        ..draft::round1("Invoice")
    }
}

/// The device online with memo 1 waiting; once the model has been asked, the card dies after `cut`
/// more state changes (the answer arrives later and is committed into whatever is left).
fn commit_run(cut: usize, torn: bool) -> (World, bool) {
    let mut world = unstarted_org_device(memo_waiting(), MONDAY + 600, true, true);
    world.model.script(id(1), 1, [invoice()]);
    world.start();
    while world.model.requests().is_empty() {
        assert!(world.now() < ms(120_000), "the model was never asked");
        world.run_for(ms(250));
    }
    world.card().cut_power_after(cut, torn);
    world.run_for(ms(300_000));
    let finished = !world.card().is_dead();
    (world, finished)
}

#[test]
fn a_power_cut_while_a_result_is_written_leaves_no_result_or_the_whole_one() {
    let (mut none, mut whole, mut cuts) = (0, 0, 0);
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 200, "the commit never finished");
            cuts += 1;
            let (world, finished) = commit_run(cut, torn);
            for keep in [Persistence::Synced, Persistence::Written] {
                let mut raw = world.card().reboot(keep);
                let folded = agenda::load_folded(&mut raw)
                    .expect("the master copy is whole")
                    .0
                    .agenda;
                let committed = folded.memo(id(1)).is_some();
                assert_eq!(
                    folded.tasks().len(),
                    usize::from(committed),
                    "the result and its task together or not at all (cut {cut}, torn {torn}, {keep:?})"
                );
                if committed {
                    whole += 1;
                } else {
                    none += 1;
                }

                let mut back = world.reboot(keep);
                back.utc_at_boot = Some(utc(MONDAY + 1_200));
                back.net.in_range = vec![home()];
                back.store_latency = ms(100);
                back.model.script(id(1), 1, [invoice()]);
                back.start();
                back.run_for(ms(300_000));
                assert_eq!(
                    tasks_named(&back, "Send the invoice").len(),
                    1,
                    "organised once, never twice or not at all (cut {cut}, torn {torn}, {keep:?})"
                );
                assert_eq!(memo_title(&back, 1).as_deref(), Some("Invoice"));
                assert_eq!(back.app.org().state(id(1)), OrgState::Organised);
                assert_eq!(
                    back.model.requests().len(),
                    usize::from(!committed),
                    "from the stored transcript, and only when nothing was committed"
                );
            }
            if finished {
                eprintln!("COMMIT cuts {cut} torn {torn}");
                break;
            }
        }
    }
    assert!(
        none > 0 && whole > 0,
        "both outcomes were seen: {none} / {whole}"
    );
    assert!(
        cuts >= 20,
        "a cut at every state change of the commit: {cuts}"
    );
}

// --- a power cut during the compaction -------------------------------------------

/// A journal past `K_JOURNAL_COMPACT`: 1.5 KB tasks, one per record.
fn big_journal() -> MemVfs {
    let mut card = card_with(&[(1, recording_bytes(30))]);
    let mut n = 1;
    while agenda::journal_len(&mut card).expect("size") <= K_JOURNAL_COMPACT.get() {
        let mut op = task_op(n, &format!("Task {n}"), None);
        if let Op::TaskSet { task } = &mut op {
            task.body.description = "x".repeat(1_500);
        }
        seed_one(&mut card, u64::from(n), op);
        n += 1;
    }
    card
}

fn seed_one(card: &mut MemVfs, seq: u64, op: Op) {
    let record = Record {
        src: None,
        cmd: None,
        seq,
        at: SEEDED_AT,
        op,
    };
    agenda::append(card, &record).expect("a seed record");
}

fn text_of(agenda: &Agenda) -> String {
    snapshot_lines(agenda, 0)
        .collect::<Result<String, _>>()
        .expect("a snapshot")
}

#[test]
fn a_power_cut_during_the_compaction_loses_nothing_and_the_next_boot_finishes_it() {
    let seeded = big_journal();
    let (folded, len) = agenda::load_folded(&mut seeded.clone()).expect("folded");
    assert!(len > K_JOURNAL_COMPACT.get());
    let (baseline, tasks) = (text_of(&folded.agenda), folded.agenda.tasks().len());

    let (mut completed, mut cuts) = (0, 0);
    for torn in [false, true] {
        for cut in 0.. {
            assert!(cut < 400, "the compaction never finished");
            cuts += 1;
            let mut world =
                unstarted_org_device(seeded.reboot(Persistence::Written), MONDAY, true, false);
            world.card().cut_power_after(cut, torn);
            world.start();
            world.run_for(ms(10_000));
            let finished = !world.card().is_dead();
            for keep in [Persistence::Synced, Persistence::Written] {
                let mut raw = world.card().reboot(keep);
                let (kept, _) = agenda::load_folded(&mut raw).expect("whole after the cut");
                assert_eq!(
                    text_of(&kept.agenda),
                    baseline,
                    "the same agenda (cut {cut}, torn {torn}, {keep:?})"
                );

                let mut back = world.reboot(keep);
                back.start();
                back.run_for(ms(10_000));
                assert_eq!(agenda_of(&back).tasks().len(), tasks);
                assert_eq!(text_of(agenda_of(&back)), baseline);
                assert_eq!(back.app.journal_len(), 0, "the next boot finished it");
            }
            if finished {
                eprintln!("COMPACT cuts {cut} torn {torn}");
                completed += 1;
                break;
            }
        }
    }
    assert_eq!(completed, 2);
    assert!(
        cuts >= 100,
        "a cut at every state change of the compaction: {cuts}"
    );
}

// --- the agenda at P_CAPACITY ----------------------------------------------------

/// `P_CAPACITY` of everything: 100 projects, 200 tags, 1 000 memos with 2 tasks and an event each
/// (2 000 tasks, 1 000 events), a recording behind each memo, as a snapshot.
fn capacity_card() -> MemVfs {
    let mut agenda = Agenda::new();
    let mut seq = 0;
    let mut put = |op: Op| {
        seq += 1;
        let record = Record {
            src: None,
            cmd: None,
            seq,
            at: SEEDED_AT,
            op,
        };
        apply(&mut agenda, &record).expect("it fits P_CAPACITY");
    };
    for p in 2..=P_CAPACITY.projects + 1 {
        put(project_op(p, &format!("Project {p}")));
    }
    for t in 1..=P_CAPACITY.tags {
        put(Op::TagSet {
            tag: TagRow {
                id: t,
                title: format!("tag {t}"),
                changed: SEEDED_AT,
            },
        });
    }
    for n in 1..=P_CAPACITY.memos {
        let (a, b) = (
            format!("Task {} of memo {n}", 2 * n - 1),
            format!("Task {} of memo {n}", 2 * n),
        );
        put(memo_op(
            n,
            &[(2 * n - 1, &a), (2 * n, &b)],
            &[(n, &format!("Event of memo {n}"))],
        ));
    }
    let recordings: Vec<(u32, u64)> = (1..=P_CAPACITY.memos).map(|n| (n, 3_200)).collect();
    let mut card = card_with(&recordings);
    agenda::compact(&mut card, &agenda, seq).expect("a snapshot");
    card
}

#[test]
fn the_agenda_at_p_capacity_loads_whole_keeps_every_item_and_refuses_one_more_without_loss() {
    let mut world = org_device(capacity_card(), MONDAY, true, false);
    world.run_for(ms(5_000));
    let agenda = agenda_of(&world);
    let c = P_CAPACITY;
    assert_eq!(agenda.memos().len(), c.memos as usize);
    assert_eq!(agenda.tasks().len(), c.tasks as usize, "no loss");
    assert_eq!(agenda.events().len(), c.events as usize);
    assert_eq!(
        agenda.projects().len(),
        c.projects as usize + 1,
        "Inbox is not counted"
    );
    assert_eq!(agenda.tags().len(), c.tags as usize);
    let slots = agenda.slots();
    assert_eq!(
        (slots.memos, slots.tasks, slots.events),
        (0, 0, 0),
        "it is full"
    );
    assert!(task_named(&world, "Task 1 of memo 1").is_some());
    assert!(task_named(&world, "Task 2000 of memo 1000").is_some());

    // the screens the device has are built at capacity: Home, the menu, a list of 1 000 memos and a
    // detail (the agenda screens' views are in `app_views.rs`)
    let frames = world.frames.len();
    common::open_memos(&mut world);
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_eq!(world.app.list().ids().len(), c.memos as usize);
    long(&mut world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
    assert!(world.frames.len() > frames + 2, "every screen drew");

    // a page task beyond the limit is refused and nothing is lost; an existing task still saves
    let refused = request(
        &mut world,
        1,
        edit(1, Edit::NewTask(task_form("One too many"))),
    );
    assert_ne!(refused, WebReply::Saved, "refused, not stored");
    assert_eq!(agenda_of(&world).tasks().len(), c.tasks as usize);
    let first = task_named(&world, "Task 1 of memo 1").unwrap();
    let saved = request(
        &mut world,
        2,
        edit(
            2,
            Edit::Task {
                id: first.id,
                seen: first.changed,
                form: task_form("Task 1 of memo 1, renamed"),
            },
        ),
    );
    assert_eq!(saved, WebReply::Saved);

    let mut back = world.reboot(Persistence::Synced);
    back.start();
    back.run_for(ms(5_000));
    let agenda = agenda_of(&back);
    assert_eq!(agenda.tasks().len(), c.tasks as usize);
    assert_eq!(agenda.memos().len(), c.memos as usize);
    assert!(task_named(&back, "Task 1 of memo 1, renamed").is_some());
}

#[test]
fn a_memo_organised_into_a_full_agenda_loses_nothing_and_creates_nothing() {
    let mut world = org_device(capacity_card(), MONDAY, true, true);
    world.run_for(ms(5_000));
    world.model.script(
        id(1001),
        1,
        [Round1 {
            tasks: vec![draft::task("One too many")],
            ..draft::round1("The 1001st memo")
        }],
    );
    record_and_organise(&mut world, 1001, "One task too many");
    let c = P_CAPACITY;
    let agenda = agenda_of(&world);
    assert_eq!(agenda.memos().len(), c.memos as usize, "nothing dropped");
    assert_eq!(agenda.tasks().len(), c.tasks as usize);
    assert!(
        task_named(&world, "One too many").is_none(),
        "and nothing beyond the limit"
    );
    assert!(memo_title(&world, 1001).is_none());
    assert_ne!(world.app.org().state(id(1001)), OrgState::Organised);
    assert!(on_card(&world, 1001), "the recording is kept");
}
