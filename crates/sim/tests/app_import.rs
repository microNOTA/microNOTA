// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! A data file imported, end to end in virtual time: the real `App`, the sim's store on
//! `nota_storage::agenda` and an in-memory card. The plan is made against the agenda in memory,
//! applied as one `import` record behind the edits in flight, and the events of what it changed
//! reach the outbox with the source `page`.

mod common;

use std::sync::Arc;

use common::org::{event_op, project_op, seed, settle, task_op, unstarted_org_device, MONDAY};
use common::{boot, KEY};
use nota_core::agenda::journal::{
    apply, BodyRow, EndRow, EventRow, Op, OriginRow, Record, ReminderRow, ReminderSpecRow,
    ReminderStateRow, SourceRow, TagRow, TaskRow, WhenRow,
};
use nota_core::agenda::model::{Agenda, Source};
use nota_core::app::Effect;
use nota_core::data::export::{front, tail, Head};
use nota_core::data::import::{read, Checked, MergePlan, Mode, Why};
use nota_core::outlet::derive::Switches;
use nota_core::outlet::line::{self, Kind};
use nota_core::outlet::settings::{OutletForm, OutletUrl};
use nota_core::outlet::wire::{EventRecord, TaskRecord};
use nota_core::settings::{UiSettings, ZoneName};
use nota_core::usage::Months;
use nota_core::web::{Ticket, WebReply};
use nota_core::{RecordingId, UnixSecs};
use nota_sim::{card_with, ms, World};
use nota_storage::outbox::OUTBOX_PATH;
use nota_storage::MemVfs;
use nota_storage::Persistence;
use serde_json::Value;

const URL: &str = "https://n8n.example.com/webhook/0123-secret-path";
const TOKEN: &str = "tok-ABCDEF-not-real";
const OTHER: &str = "nota-other";

fn started(mut world: World) -> World {
    world.start();
    world.run_for(ms(2_000));
    world.app.want_agenda();
    world.run_for(ms(1_000));
    assert!(world.app.agenda().is_some(), "the agenda is in memory");
    world
}

fn export(world: &World, device: &str) -> Vec<u8> {
    let head = Head {
        device,
        exported: Some(UnixSecs::new(MONDAY)),
    };
    let agenda = world.app.agenda().expect("an agenda");
    let mut bytes = front(&head, &world.app.export_settings(), agenda).expect("the front");
    bytes.extend(tail(&Months::new()).expect("the tail"));
    bytes
}

fn file_of(ops: Vec<Op>, device: &str) -> Checked {
    let mut a = Agenda::new();
    for (n, op) in ops.into_iter().enumerate() {
        let rec = Record {
            seq: n as u64 + 1,
            at: 1_759_000_000 + n as i64,
            src: None,
            cmd: None,
            op,
        };
        apply(&mut a, &rec).expect("the rows apply");
    }
    let head = Head {
        device,
        exported: Some(UnixSecs::new(MONDAY)),
    };
    let world_settings = ExportDefaults::settings();
    let mut bytes = front(&head, &world_settings, &a).expect("the front");
    bytes.extend(tail(&Months::new()).expect("the tail"));
    read(&bytes[..]).expect("the file reads")
}

/// The settings a file written by another device holds (the defaults).
struct ExportDefaults;

impl ExportDefaults {
    fn settings() -> nota_core::data::export::ExportSettings {
        nota_core::data::export::ExportSettings {
            zone: ZoneName::parse("UTC").ok(),
            volume: nota_core::VolumeLevel::DEFAULT,
            ui: UiSettings::DEFAULT,
            transcribe: true,
            organise: true,
            outlet: nota_core::data::export::OutletChoices::of(&OutletForm::DEFAULT),
            prices: nota_core::usage::Prices::REFERENCE,
            vocab: nota_core::vocab::Vocabulary::new(),
            connections: [None, None],
        }
    }
}

fn plan(world: &World, file: &Checked) -> MergePlan {
    world
        .app
        .import_plan(file)
        .expect("the agenda is in memory")
        .expect("a plan")
}

fn apply_plan(world: &mut World, plan: MergePlan, settings: bool, n: u32) -> Option<WebReply> {
    world
        .app
        .import_apply(Arc::new(plan), settings, Some(Ticket::new(n)))
        .expect("the plan is not stale");
    settle(world);
    world.reply_to(Ticket::new(n))
}

fn form() -> OutletForm {
    OutletForm {
        on: true,
        url: Some(OutletUrl::parse(URL).unwrap()),
        switches: Switches::ALL,
        transcripts: true,
        audio: false,
        pull: true,
    }
}

// --- a used device exports, is reset, set up, and imports ---------------------------------

fn berlin(date: &str, time: Option<&str>) -> WhenRow {
    WhenRow {
        date: date.to_owned(),
        time: time.map(str::to_owned),
        zone: "Europe/Berlin".to_owned(),
    }
}

fn body(title: &str, project: u32, labels: Vec<u32>, due: Option<(&str, &str)>) -> BodyRow {
    BodyRow {
        title: title.to_owned(),
        description: format!("about {title}"),
        project_id: project,
        labels,
        priority: 3,
        due_date: due.map(|(d, _)| d.to_owned()),
        due_time: due.map(|(_, t)| t.to_owned()),
        zone: due.map(|_| "Europe/Berlin".to_owned()),
        date_phrase: String::new(),
        date_origin: OriginRow::Explicit,
        reminders: vec![ReminderRow {
            spec: ReminderSpecRow::Before(30),
            state: ReminderStateRow::Pending,
            o: false,
        }],
    }
}

fn task(id: u32, title: &str, project: u32, labels: Vec<u32>, due: Option<(&str, &str)>) -> Op {
    Op::TaskSet {
        task: TaskRow {
            id,
            body: body(title, project, labels, due),
            done: false,
            done_at: None,
            series: None,
            source: SourceRow::Page,
            created: 1_759_000_000,
            changed: 1_759_000_000,
            remote_id: String::new(),
            link: None,
        },
    }
}

fn dentist() -> Op {
    Op::EventSet {
        event: EventRow {
            id: 1,
            title: "Dentist".to_owned(),
            start_date: Some("2026-11-20".to_owned()),
            start_time: Some("09:30".to_owned()),
            zone: Some("Europe/Berlin".to_owned()),
            end: EndRow::Until {
                date: "2026-11-20".to_owned(),
                time: Some("10:15".to_owned()),
            },
            place: "Main Street 4".to_owned(),
            people: vec!["Dr. Kim".to_owned()],
            notes: "bring the card".to_owned(),
            reminders: vec![ReminderRow {
                spec: ReminderSpecRow::At(berlin("2026-11-20", Some("08:00"))),
                state: ReminderStateRow::Pending,
                o: false,
            }],
            date_phrase: String::new(),
            date_origin: OriginRow::Explicit,
            source: SourceRow::Page,
            created: 1_759_000_000,
            changed: 1_759_000_000,
            remote_id: "uid-9".to_owned(),
            link: None,
        },
    }
}

fn used_device() -> MemVfs {
    let mut card = card_with(&[]);
    seed(
        &mut card,
        [
            project_op(2, "Work"),
            Op::TagSet {
                tag: TagRow {
                    id: 1,
                    title: "urgent".to_owned(),
                    changed: 1_759_000_000,
                },
            },
            task(
                1,
                "Send the invoice",
                2,
                vec![1],
                Some(("2026-11-20", "15:00")),
            ),
            task(2, "Water the plants", 1, vec![], None),
            dentist(),
        ],
    );
    card
}

#[test]
fn a_used_device_exports_is_reset_and_imports_its_file_back() {
    // the used device: a zone, settings of every kind and a secret of every kind
    let ui = UiSettings {
        invert: true,
        tutorial_seen: true,
        ..UiSettings::DEFAULT
    };
    let mut choices = form();
    choices.switches = Switches::ALL.with(nota_core::outlet::wire::EventKind::MemoRecorded, false);
    choices.transcripts = false;
    choices.audio = true;
    choices.pull = false;
    let a = unstarted_org_device(used_device(), MONDAY, true, false);
    a.settings
        .clone()
        .with_zone_text("Europe/Berlin")
        .with_volume(3)
        .with_ui(&ui)
        .with_outlet(&choices)
        .with_outlet_token(TOKEN)
        .with_vocab_text("Anneliese\nMüller");
    // booted from the flash, as the next boot is (a first start uses the boot info as given)
    let a = started(a.reboot(Persistence::Synced));
    assert!(
        a.app.export_settings().ui.invert,
        "the device runs with its settings"
    );
    let file = export(&a, a.app.export_device());
    let text = String::from_utf8(file.clone()).expect("JSON");
    for secret in [KEY, TOKEN, "0123-secret-path", "n8n.example.com"] {
        assert!(!text.contains(secret), "the file holds {secret}");
    }

    // the reset device, set up again: an empty card, no settings, a clock
    let mut b = World::new(boot(true, true), Some(card_with(&[])));
    b.utc_at_boot = Some(UnixSecs::new(MONDAY));
    b.store_latency = ms(100);
    let mut b = started(b);
    assert!(b.settings.stored_zone_text().is_none() && b.settings.stored_api_key().is_none());

    let checked = read(&file[..]).expect("the file reads");
    let restore = plan(&b, &checked);
    assert_eq!(restore.mode(), Mode::Restore);
    assert_eq!(apply_plan(&mut b, restore, true, 1), Some(WebReply::Saved));

    // tasks, events, projects and tags are back
    let (ag_a, ag_b) = (a.app.agenda().unwrap(), b.app.agenda().unwrap());
    assert_eq!(ag_b.tasks().len(), 2);
    for t in ag_a.tasks() {
        let back = ag_b.task(t.id).expect("the task is back");
        assert_eq!(TaskRecord::of(ag_b, back), TaskRecord::of(ag_a, t));
    }
    for e in ag_a.events() {
        let back = ag_b.event(e.id).expect("the event is back");
        assert_eq!(EventRecord::of(ag_b, back), EventRecord::of(ag_a, e));
    }
    let names =
        |a: &Agenda| -> Vec<String> { a.projects().map(|p| a.text(p.title).to_owned()).collect() };
    assert_eq!(names(ag_b), names(ag_a));
    assert_eq!(ag_b.tags().len(), 1);

    // the non-secret settings are back, stored, and no secret is
    assert_eq!(
        b.settings.stored_zone_text().as_deref(),
        Some("Europe/Berlin")
    );
    let (kept, restored) = (a.app.export_settings(), b.app.export_settings());
    assert_eq!(restored.zone, kept.zone);
    assert_eq!(restored.volume, kept.volume);
    assert_eq!(restored.ui, kept.ui);
    assert_eq!(restored.prices, kept.prices);
    assert_eq!(kept.vocab.words(), ["Anneliese", "Müller"]);
    assert_eq!(restored.vocab, kept.vocab, "the list comes back");
    assert_eq!(
        b.settings.stored_vocab_text().as_deref(),
        Some("Anneliese\nMüller"),
        "and is stored"
    );
    assert_eq!(restored.outlet.switches, kept.outlet.switches);
    assert!(restored.ui.invert && b.settings.stored_ui().invert == Some(1));
    let (stored, stored_a) = (b.settings.stored_outlet(), a.settings.stored_outlet());
    assert_eq!(stored.switches, stored_a.switches);
    assert!(stored.url.is_none() && stored.on != Some(1));
    assert!(b.app.outlet().form.url.is_none() && !b.app.outlet().form.on);
    assert!(
        !b.app.outlet().form.transcripts && b.app.outlet().form.audio && !b.app.outlet().form.pull,
        "the outlet's choices, not its address"
    );
    assert_eq!(
        b.settings.stored_api_key(),
        None,
        "the key is asked for again"
    );
    assert_eq!(b.settings.stored_outlet_token(), None, "the token too");
    assert_eq!(
        b.settings.stored_wifi_blob().map(|b| b.len()),
        a.settings.stored_wifi_blob().map(|b| b.len())
    );
    assert_eq!(b.settings.stored_pwh(), None);
    for effect in b.asked() {
        if let Effect::PersistSettings(change) = effect {
            let shown = format!("{change:?}");
            assert!(!shown.contains(TOKEN) && !shown.contains(KEY) && !shown.contains("secret"));
        }
    }
}

// --- the merge, its counts, its events ----------------------------------------------------

fn dentist_with_reference() -> Op {
    let mut op = event_op(1, "Dentist", "2025-10-20", "09:00", 30);
    if let Op::EventSet { event } = &mut op {
        event.remote_id = "uid-9".to_owned();
    }
    op
}

fn lines(card: &MemVfs) -> Vec<(Kind, Value)> {
    let Some(bytes) = card.contents(OUTBOX_PATH) else {
        return Vec::new();
    };
    String::from_utf8(bytes)
        .expect("text")
        .split_inclusive('\n')
        .map(|text| {
            let (_, entry) = line::decode(text).expect("a whole line");
            (entry.kind, serde_json::from_str(&entry.json).expect("JSON"))
        })
        .collect()
}

fn merging_device() -> World {
    let mut card = card_with(&[]);
    seed(
        &mut card,
        [
            project_op(2, "Work"),
            task_op(1, "Buy milk", None),
            dentist_with_reference(),
        ],
    );
    let world = unstarted_org_device(card, MONDAY, false, false);
    world.settings.clone().with_outlet(&form());
    started(world)
}

fn other_devices_file() -> Checked {
    let mut dentist = event_op(7, "Dentist moved", "2025-10-21", "11:30", 45);
    let mut report = task_op(5, "Write the report", None);
    if let Op::EventSet { event } = &mut dentist {
        event.remote_id = "uid-9".to_owned();
        event.changed = 1_759_000_500;
    }
    if let Op::TaskSet { task } = &mut report {
        task.body.project_id = 2;
    }
    file_of(
        vec![
            project_op(2, "Research"),
            task_op(1, "buy milk", None),
            report,
            dentist,
        ],
        OTHER,
    )
}

#[test]
fn the_preview_names_one_skipped_two_added_and_one_updated_and_the_merge_does_exactly_that() {
    let mut world = merging_device();
    let before: Vec<u32> = world
        .app
        .agenda()
        .unwrap()
        .tasks()
        .map(|t| t.id.get())
        .collect();
    let plan = plan(&world, &other_devices_file());
    assert_eq!(plan.mode(), Mode::Merge);
    let (added, updated) = (plan.added(), plan.updated());
    assert_eq!((added.tasks, added.projects, added.total()), (1, 1, 2));
    assert_eq!((updated.events, updated.total()), (1, 1));
    let skipped: Vec<_> = plan.skipped().collect();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].title, "buy milk");
    assert_eq!(skipped[0].why, Why::Listed);

    let seq = world.app.agenda_seq();
    assert_eq!(
        apply_plan(&mut world, plan, false, 1),
        Some(WebReply::Saved)
    );
    assert_eq!(world.app.agenda_seq(), seq + 1, "one journal record");

    let a = world.app.agenda().unwrap();
    let mut titles: Vec<String> = a.tasks().map(|t| a.text(t.body.title).to_owned()).collect();
    titles.sort();
    assert_eq!(titles, ["Buy milk", "Write the report"]);
    assert!(
        a.tasks().any(|t| before.contains(&t.id.get())),
        "the old task is still there"
    );
    assert_eq!(a.events().len(), 1, "the event was updated, not added");
    let event = a.events().next().unwrap();
    assert_eq!(a.text(event.title), "Dentist moved");
    assert_eq!(event.id.get(), 1);
    assert!(a.project_by_name("Research").is_some());
    let report = a
        .tasks()
        .find(|t| a.text(t.body.title) == "Write the report")
        .unwrap();
    assert_eq!(report.id.get(), 2, "a new id on this list");
    assert_eq!(
        a.project(report.body.project).map(|p| a.text(p.title)),
        Some("Research")
    );

    // The events of what changed, source page, nothing for what was left out
    let kinds = lines(world.card());
    let tasks: Vec<_> = kinds
        .iter()
        .filter(|(k, _)| *k == Kind::TaskChanged)
        .collect();
    let events: Vec<_> = kinds
        .iter()
        .filter(|(k, _)| *k == Kind::EventChanged)
        .collect();
    assert_eq!(tasks.len(), 1, "{tasks:?}");
    assert_eq!(tasks[0].1["op"], "created");
    assert_eq!(tasks[0].1["source"], "page");
    assert_eq!(tasks[0].1["data"]["title"], "Write the report");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].1["op"], "changed");
    assert_eq!(events[0].1["source"], "page");
    assert_eq!(events[0].1["data"]["ref"], "uid-9");
}

#[test]
fn a_plan_made_before_the_list_changed_is_not_applied() {
    let mut world = merging_device();
    let stale = Arc::new(plan(&world, &other_devices_file()));
    let task = world.app.agenda().unwrap().tasks().next().unwrap().id;
    world.app.edit_task_done(task, true).expect("queued");
    settle(&mut world);
    assert!(
        world.app.import_apply(stale, false, None).is_err(),
        "the list changed, preview again"
    );

    // a plan that was current when asked for, behind an edit that is queued first
    let current = Arc::new(self::plan(&world, &other_devices_file()));
    world.app.edit_task_done(task, false).expect("queued");
    world
        .app
        .import_apply(current, false, Some(Ticket::new(2)))
        .expect("current when asked");
    settle(&mut world);
    assert_eq!(world.reply_to(Ticket::new(2)), Some(WebReply::ChangedSince));
    let a = world.app.agenda().unwrap();
    assert!(
        a.tasks()
            .all(|t| a.text(t.body.title) != "Write the report"),
        "nothing of the stale plan was written"
    );
    assert!(!a.task(task).unwrap().done, "the edit before it was saved");
}

#[test]
fn a_restore_asks_nothing_of_the_memos_it_does_not_have() {
    let a = unstarted_org_device(card_with(&[]), MONDAY, false, false);
    a.settings.clone().with_zone_text("UTC");
    let mut world = started(a);
    let file = file_of(
        vec![
            project_op(2, "Work"),
            Op::TaskSet {
                task: {
                    let Op::TaskSet { mut task } = task_op(3, "From a memo", None) else {
                        unreachable!()
                    };
                    task.source = SourceRow::Memo(7);
                    task
                },
            },
        ],
        "nota-other-device",
    );
    let restore = plan(&world, &file);
    assert_eq!(restore.mode(), Mode::Restore);
    assert_eq!(
        apply_plan(&mut world, restore, false, 1),
        Some(WebReply::Saved)
    );
    let a = world.app.agenda().unwrap();
    let task = a.tasks().next().unwrap();
    assert_eq!(task.id.get(), 3, "the id is kept");
    assert_eq!(task.source, Source::Deleted);
    assert!(a.next_ids().task > 3);
    assert!(RecordingId::new(7).is_some());
}

// --- the page's event ----------------------------------------------------------

#[test]
fn the_pages_import_event_queues_the_plan_and_answers_saved_or_changed_since() {
    use nota_core::web::{KeptPlan, WebEvent};

    let mut world = merging_device();
    let first = Arc::new(plan(&world, &other_devices_file()));
    world.request(WebEvent::Import {
        ticket: Ticket::new(11),
        plan: KeptPlan(first.clone()),
        settings: false,
    });
    settle(&mut world);
    assert_eq!(world.reply_to(Ticket::new(11)), Some(WebReply::Saved));
    {
        let a = world.app.agenda().unwrap();
        assert!(
            a.tasks()
                .any(|t| a.text(t.body.title) == "Write the report"),
            "the plan's task is on the list"
        );
    }

    // the same plan again is stale: the agenda has moved on (answered when it is asked)
    world.request(WebEvent::Import {
        ticket: Ticket::new(12),
        plan: KeptPlan(first),
        settings: false,
    });
    settle(&mut world);
    assert_eq!(
        world.reply_to(Ticket::new(12)),
        Some(WebReply::ChangedSince)
    );
    let a = world.app.agenda().unwrap();
    let reports = a
        .tasks()
        .filter(|t| a.text(t.body.title) == "Write the report")
        .count();
    assert_eq!(reports, 1, "nothing was written twice");
}
