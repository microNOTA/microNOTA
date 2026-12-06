// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Helpers of the organising scenarios (the reminder and page-edit scenarios use them too): a
//! device that transcribes and organises, an agenda written to the card before the boot, and
//! readers of the agenda in memory.

use nota_core::agenda::journal::{
    BodyRow, EndRow, EventRow, MemoRow, Op, OriginRow, Outcome, ProjectRow, Record, ReminderRow,
    ReminderSpecRow, ReminderStateRow, SourceRow, TaskRow, WhenRow,
};
use nota_core::agenda::model::{Agenda, ChangeKind, Event, Task};
use nota_core::app::{Effect, Event as AppEvent};
use nota_core::date::CivilDate;
use nota_core::organise::rounds::{OrgCmd, Wire};
use nota_core::settings::ZoneName;
use nota_core::UnixSecs;
use nota_sim::{home, ms, World};
use nota_storage::{agenda, MemVfs};

use super::{boot, id, record, KEY};

/// Monday 2025-10-06 09:00 UTC.
pub const MONDAY: i64 = 1_759_741_200;
/// Thursday 2025-10-09 23:50 UTC.
pub const THURSDAY_LATE: i64 = 1_760_053_800;
/// Friday 2025-10-10 00:10 UTC.
pub const FRIDAY_EARLY: i64 = 1_760_055_000;
/// Saturday 2025-10-11 10:00 UTC.
pub const SATURDAY: i64 = 1_760_176_800;

pub fn date(y: u16, m: u8, d: u8) -> CivilDate {
    CivilDate::new(y, m, d).expect("a date")
}

/// A device with `card`, transcription on with a key, `ORGANISE` as given, the home network in
/// reach when `in_range`, and the clock reading `utc` at boot; not started yet.
pub fn unstarted_org_device(card: MemVfs, utc: i64, organise: bool, in_range: bool) -> World {
    configured(
        World::new(boot(true, true), Some(card)),
        utc,
        organise,
        in_range,
    )
}

/// The same in the time zone `zone` (its rules for the boot, its name in the settings), with
/// `ORGANISE` on and the network in reach.
pub fn unstarted_zoned_device(card: MemVfs, utc: i64, zone: &str) -> World {
    let name = ZoneName::parse(zone).expect("a zone name");
    let mut info = boot(true, true);
    info.tz = name.rule();
    let world = configured(World::new(info, Some(card)), utc, true, true);
    world.settings.clone().with_zone_text(zone);
    world
}

fn configured(mut world: World, utc: i64, organise: bool, in_range: bool) -> World {
    world.utc_at_boot = Some(UnixSecs::new(utc));
    if in_range {
        world.net.in_range = vec![home()];
    }
    world.store_latency = ms(100);
    world
        .settings
        .clone()
        .with_transcribe(true)
        .with_api_key(KEY)
        .with_organise(organise);
    world
}

/// The same, booted and settled on Home.
pub fn org_device(card: MemVfs, utc: i64, organise: bool, in_range: bool) -> World {
    let mut world = unstarted_org_device(card, utc, organise, in_range);
    world.start();
    world.run_for(ms(1_500));
    world
}

/// Appends these operations to the card's journal, numbered from 1 (a card with an agenda already in
/// it, as an earlier session left it).
pub fn seed(card: &mut MemVfs, ops: impl IntoIterator<Item = Op>) {
    for (seq, op) in (1..).zip(ops) {
        let record = Record {
            src: None,
            cmd: None,
            seq,
            at: 1_759_000_000,
            op,
        };
        agenda::append(card, &record).expect("a seed record");
    }
}

pub fn project_op(n: u32, title: &str) -> Op {
    project_with_aliases_op(n, title, &[])
}

/// A project with other names a memo may use for it.
pub fn project_with_aliases_op(n: u32, title: &str, aliases: &[&str]) -> Op {
    Op::ProjectSet {
        project: ProjectRow {
            id: n,
            title: title.to_owned(),
            description: String::new(),
            aliases: aliases.iter().map(|a| (*a).to_owned()).collect(),
            archived: false,
            order: n,
            changed: 1_759_000_000,
            parent: None,
            link: None,
        },
    }
}

/// A task of a project (not `Inbox`).
pub fn task_in_op(n: u32, title: &str, project: u32) -> Op {
    let Op::TaskSet { mut task } = task_op(n, title, None) else {
        unreachable!("a task op");
    };
    task.body.project_id = project;
    Op::TaskSet { task }
}

/// A project under another one.
pub fn sub_project_op(n: u32, title: &str, parent: u32) -> Op {
    let Op::ProjectSet { mut project } = project_with_aliases_op(n, title, &[]) else {
        unreachable!("a project op");
    };
    project.parent = Some(parent);
    Op::ProjectSet { project }
}

fn body(title: &str, due: Option<(&str, Option<&str>)>) -> BodyRow {
    BodyRow {
        title: title.to_owned(),
        description: String::new(),
        project_id: 1,
        labels: vec![],
        priority: 0,
        due_date: due.map(|(d, _)| d.to_owned()),
        due_time: due.and_then(|(_, t)| t).map(str::to_owned),
        zone: due.map(|_| "UTC".to_owned()),
        date_phrase: String::new(),
        date_origin: OriginRow::Unknown,
        reminders: vec![],
    }
}

/// An open task made on the page, with the date (and time) it is due.
pub fn task_op(n: u32, title: &str, due: Option<(&str, Option<&str>)>) -> Op {
    Op::TaskSet {
        task: task_row(n, title, due, SourceRow::Page),
    }
}

fn task_row(n: u32, title: &str, due: Option<(&str, Option<&str>)>, source: SourceRow) -> TaskRow {
    TaskRow {
        id: n,
        body: body(title, due),
        done: false,
        done_at: None,
        series: None,
        source,
        created: 1_759_000_000,
        changed: 1_759_000_000,
        remote_id: String::new(),
        link: None,
    }
}

/// An event made on the page, `minutes` long.
pub fn event_op(n: u32, title: &str, day: &str, time: &str, minutes: u32) -> Op {
    Op::EventSet {
        event: event_row(n, title, day, time, minutes, SourceRow::Page),
    }
}

fn event_row(
    n: u32,
    title: &str,
    day: &str,
    time: &str,
    minutes: u32,
    source: SourceRow,
) -> EventRow {
    EventRow {
        id: n,
        title: title.to_owned(),
        start_date: Some(day.to_owned()),
        start_time: Some(time.to_owned()),
        zone: Some("UTC".to_owned()),
        end: EndRow::Length(minutes),
        place: String::new(),
        people: vec![],
        notes: String::new(),
        reminders: vec![],
        date_phrase: String::new(),
        date_origin: OriginRow::Unknown,
        source,
        created: 1_759_000_000,
        changed: 1_759_000_000,
        remote_id: String::new(),
        link: None,
    }
}

/// A memo's result as an earlier session committed it: it made the tasks (id, title) and the
/// events (id, title), all in Inbox with no date.
pub fn memo_op(memo: u32, tasks: &[(u32, &str)], events: &[(u32, &str)]) -> Op {
    let made = SourceRow::Memo(memo);
    let outcome = Outcome {
        tasks: tasks
            .iter()
            .map(|&(n, title)| task_row(n, title, None, made))
            .collect(),
        events: events
            .iter()
            .map(|&(n, title)| event_row(n, title, "2025-10-20", "10:00", 30, made))
            .collect(),
        ..Outcome::default()
    };
    Op::Commit {
        memo: MemoRow {
            memo,
            title: format!("Memo {memo}"),
            summary: vec![],
            labels: vec![],
            people: vec![],
            projects: vec![],
            tasks: tasks.iter().map(|t| t.0).collect(),
            events: events.iter().map(|e| e.0).collect(),
            changes: vec![],
            notes: vec![],
            model: "test-model".to_owned(),
            schema: 2,
            at: 1_759_000_000,
            usage: None,
        },
        outcome,
    }
}

/// A reminder at a date and time of the item's own zone (UTC in these seeds), not yet alerted.
pub fn reminder_utc(date: &str, time: &str) -> ReminderRow {
    ReminderRow {
        spec: ReminderSpecRow::At(WhenRow {
            date: date.to_owned(),
            time: Some(time.to_owned()),
            zone: "UTC".to_owned(),
        }),
        state: ReminderStateRow::Pending,
        o: false,
    }
}

/// A reminder this many minutes before the item's time.
pub fn reminder_minutes_before(minutes: u32) -> ReminderRow {
    ReminderRow {
        spec: ReminderSpecRow::Before(minutes),
        state: ReminderStateRow::Pending,
        o: false,
    }
}

/// The seed task or event with these reminders.
pub fn reminded(op: Op, reminders: Vec<ReminderRow>) -> Op {
    match op {
        Op::TaskSet { mut task } => {
            task.body.reminders = reminders;
            Op::TaskSet { task }
        }
        Op::EventSet { mut event } => {
            event.reminders = reminders;
            Op::EventSet { event }
        }
        other => other,
    }
}

pub fn agenda_of(world: &World) -> &Agenda {
    world.app.agenda().expect("the agenda is in memory")
}

pub fn title_of(world: &World, task: &Task) -> String {
    agenda_of(world).text(task.body.title).to_owned()
}

pub fn task_named(world: &World, title: &str) -> Option<Task> {
    agenda_of(world)
        .tasks()
        .find(|t| title_of(world, t) == title)
        .copied()
}

/// Every task with this title (a series has one per date), by id.
pub fn tasks_named(world: &World, title: &str) -> Vec<Task> {
    agenda_of(world)
        .tasks()
        .filter(|t| title_of(world, t) == title)
        .copied()
        .collect()
}

pub fn event_named(world: &World, title: &str) -> Option<Event> {
    agenda_of(world)
        .events()
        .find(|e| agenda_of(world).text(e.title) == title)
        .copied()
}

/// The date and time a task is due, as text.
pub fn due_of(task: &Task) -> Option<(CivilDate, Option<String>)> {
    task.body
        .due
        .map(|w| (w.date, w.clock.map(|c| c.to_string())))
}

pub fn start_of(event: &Event) -> Option<(CivilDate, Option<String>)> {
    event
        .start
        .map(|w| (w.date, w.clock.map(|c| c.to_string())))
}

pub fn memo_title(world: &World, n: u32) -> Option<String> {
    let memo = agenda_of(world).memo(id(n))?;
    Some(agenda_of(world).text(memo.title).to_owned())
}

/// The requests the application sent to the model: `(job, round, wire)`.
pub fn org_sends(world: &World) -> Vec<(u32, u8, Wire)> {
    world
        .asked()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Org(OrgCmd::Send {
                job, round, wire, ..
            }) => Some((job.number(), round, wire)),
            _ => None,
        })
        .collect()
}

pub fn org_ended(world: &World) -> usize {
    world
        .asked()
        .iter()
        .filter(|e| matches!(e, Effect::Org(OrgCmd::End)))
        .count()
}

/// What the transcription service hears for memo `n`.
pub fn said(world: &mut World, n: u32, text: &str) {
    world
        .service
        .script(id(n), [nota_sim::Reply::Text(text.to_owned())]);
}

/// The change records of the agenda, oldest first: `(memo, kind, undone)`.
pub fn changes_of(world: &World) -> Vec<(u32, ChangeKind, bool)> {
    agenda_of(world)
        .changes()
        .map(|c| (c.memo.number(), c.kind, c.undone))
        .collect()
}

/// A new memo of 5 s, heard as `text`, organised in a session that ends by itself.
pub fn record_and_organise(world: &mut World, n: u32, text: &str) {
    said(world, n, text);
    record(world, 5);
    world.run_for(ms(120_000));
}

/// Lets the application run the job it was just given (a device call outside a button press).
pub fn settle(world: &mut World) {
    world.schedule(world.now(), AppEvent::Tick);
    world.run_for(ms(2_000));
}

/// The same device after a deep-sleep wake some time later, `utc0` being the clock reading at the
/// first boot: the card and the settings carry over, the network is in reach, the scripts of the
/// service and the model are empty. Started and settled on Home.
pub fn woken_later(world: &World, utc0: i64) -> World {
    let mut back = world.wake(nota_storage::Persistence::Synced);
    back.utc_at_boot = Some(UnixSecs::new(
        utc0 + (world.now().get() / 1000) as i64 + 3_600,
    ));
    back.net.in_range = vec![home()];
    back.store_latency = ms(100);
    back.start();
    // the press that woke it is released
    back.play(&nota_sim::Script::new().up(nota_core::Button::A));
    back.run_for(ms(1_500));
    back
}

/// `ANSWER` on a question, `secs` seconds of speech heard as `text`, stopped with a long A. The
/// answer recording is number `n`.
pub fn answer_by_voice(
    world: &mut World,
    question: nota_core::agenda::model::QuestionId,
    n: u32,
    text: &str,
    secs: u64,
) {
    said(world, n, text);
    world
        .answer_question(question)
        .expect("the question is answered");
    world.run_for(ms(1_500));
    world.run_for(ms(secs * 1_000));
    world.press(nota_core::Button::A, ms(700));
    world.run_for(ms(1_500));
}

pub fn on_card(world: &World, n: u32) -> bool {
    world
        .card()
        .contents(&format!("{}/R{n:07}.WAV", nota_core::card_root!()))
        .is_some()
}

/// The memo list: recording numbers, newest first.
pub fn listed(world: &World) -> Vec<u32> {
    world.app.list().ids().iter().map(|i| i.number()).collect()
}
