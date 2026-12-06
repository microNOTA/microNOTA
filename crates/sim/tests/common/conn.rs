// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Helpers of the connectors' session scenarios: a device with a Tasks row and/or a Calendar row connected to the sim's
//! `FakeRemote`, the state of a connection on the card, and the readers of what both sides hold.

use nota_core::agenda::journal::{LinkRow, Op};
use nota_core::connect::conv::{RemoteFields, RemoteItem, RemoteRef};
use nota_core::connect::{ConnSettings, ConnState, Epoch, Kind, ListChoice, Slot};
use nota_core::time::UnixSecs;
use nota_sim::{ms, World};
use nota_storage::{conn, MemVfs};

use super::org::{agenda_of, seed, unstarted_zoned_device, MONDAY};
use super::{record, starts};

pub const EPOCH: u32 = 0x3f9a_1c22;
/// When the device last synced what the scenarios link, and its own change after that.
pub const SYNCED: i64 = 1_759_000_000;
pub const EDITED: i64 = 1_759_500_000;

pub fn epoch() -> Epoch {
    Epoch::new(EPOCH).expect("an epoch")
}

pub fn settings(kind: Kind) -> ConnSettings {
    let mut s = ConnSettings::new(kind, epoch());
    if kind == Kind::CalDav {
        s.url = "https://dav.example.com/".to_owned();
        s.user = "me".to_owned();
    }
    s
}

/// The Inbox list and, if asked, one for project 2; an OAuth kind's calendar is chosen (a row without a choice does not sync).
pub fn state(kind: Kind, read: Option<i64>) -> ConnState {
    let mut state = ConnState::new(kind, epoch(), UnixSecs::new(SYNCED));
    if kind.is_oauth() {
        state.cal = Some(nota_core::connect::Chosen {
            id: "primary".to_owned(),
            name: "Primary".to_owned(),
        });
    }
    state.lists.push(ListChoice {
        id: "L-default".to_owned(),
        name: "Tasks".to_owned(),
        project: 1,
        default: true,
        cursor: None,
    });
    if let Some(at) = read {
        state.read_done(UnixSecs::new(at));
    }
    state
}

/// A device that transcribes, with a saved zone (UTC), the rows given, their states on the card and `ops` in its agenda;
/// started and settled.
pub fn device(
    ops: impl IntoIterator<Item = Op>,
    rows: [Option<(Kind, Option<ConnState>)>; 2],
) -> World {
    device_with(ops, rows, false)
}

/// The same with the outlet on (URL and token set) when `outlet`.
pub fn device_with(
    ops: impl IntoIterator<Item = Op>,
    rows: [Option<(Kind, Option<ConnState>)>; 2],
    outlet: bool,
) -> World {
    device_set(ops, rows, outlet, &|_, _| {})
}

/// The same, and `tweak` changes each row's settings (the address, the user, the label) before the device starts.
pub fn device_set(
    ops: impl IntoIterator<Item = Op>,
    rows: [Option<(Kind, Option<ConnState>)>; 2],
    outlet: bool,
    tweak: &dyn Fn(Slot, &mut ConnSettings),
) -> World {
    device_zoned(ops, rows, outlet, "UTC", tweak)
}

/// The same in the zone `zone`.
pub fn device_zoned(
    ops: impl IntoIterator<Item = Op>,
    rows: [Option<(Kind, Option<ConnState>)>; 2],
    outlet: bool,
    zone: &str,
    tweak: &dyn Fn(Slot, &mut ConnSettings),
) -> World {
    let mut card: MemVfs = nota_sim::card_with(&[]);
    let mut ops: Vec<Op> = ops.into_iter().collect();
    ops.extend(inbox_link(&rows));
    seed(&mut card, ops);
    for slot in Slot::ALL {
        if let Some((_, Some(state))) = &rows[usize::from(slot.number()) - 1] {
            conn::save(&mut card, slot, state).expect("a state on the card");
        }
    }
    let mut world = unstarted_zoned_device(card, MONDAY, zone);
    world.settings.clone().with_organise(false);
    if outlet {
        world
            .settings
            .clone()
            .with_outlet(&super::outlet::form())
            .with_outlet_token(super::outlet::TOKEN);
    }
    for slot in Slot::ALL {
        if let Some((kind, _)) = &rows[usize::from(slot.number()) - 1] {
            let mut row = settings(*kind);
            tweak(slot, &mut row);
            world.conn_settings[usize::from(slot.number()) - 1] = Some(row);
        }
    }
    world.start();
    world.run_for(ms(3_000));
    world
}

/// The link of the Inbox project to the list the Tasks row says is its own, as the first sync leaves it: the Tasks row reads each
/// list on its own and a list's tasks are those of the projects linked to it.
fn inbox_link(rows: &[Option<(Kind, Option<ConnState>)>; 2]) -> Option<Op> {
    use nota_core::agenda::journal::{LinkSetRow, SubjectRow};
    let (_, state) = rows[usize::from(Slot::Task.number()) - 1].as_ref()?;
    let list = state.as_ref()?.lists.iter().find(|l| l.project == 1)?;
    Some(Op::LinkSet {
        c: Slot::Task.number(),
        e: epoch(),
        rows: vec![LinkSetRow {
            subject: SubjectRow::Project(1),
            id: list.id.clone(),
            v: String::new(),
            ds: SYNCED,
            h: String::new(),
            o: String::new(),
        }],
    })
}

/// A recording whose transcription makes the session that gives the connectors their turn.
pub fn session(world: &mut World) {
    record(world, 3);
    world.run_for(ms(240_000));
}

/// The sessions that ran.
pub fn sessions(world: &World) -> usize {
    starts(world)
}

pub fn fields(title: &str) -> RemoteFields {
    RemoteFields {
        list: Some("L-default".to_owned()),
        title: title.to_owned(),
        ..RemoteFields::default()
    }
}

pub fn item(id: &str, v: &str, title: &str) -> RemoteItem {
    RemoteItem::new(RemoteRef::new(id, v), fields(title))
}

/// A task of the agenda linked to remote item `id`, version `v`.
pub fn linked(n: u32, title: &str, id: &str, v: &str, changed: i64) -> Op {
    let Op::TaskSet { mut task } = super::org::task_op(n, title, None) else {
        panic!("a task op");
    };
    task.changed = changed;
    task.link = Some(LinkRow {
        c: Slot::Task.number(),
        e: epoch(),
        id: id.to_owned(),
        v: v.to_owned(),
        ds: SYNCED,
        h: String::new(),
        o: String::new(),
    });
    Op::TaskSet { task }
}

/// The titles of the tasks, sorted.
pub fn titles(world: &World) -> Vec<String> {
    let agenda = agenda_of(world);
    let mut titles: Vec<String> = agenda
        .tasks()
        .map(|t| agenda.text(t.body.title).to_owned())
        .collect();
    titles.sort();
    titles
}

/// The titles of the other side's live items, sorted.
pub fn remote_titles(world: &World, slot: Slot) -> Vec<String> {
    let remote = &world.remotes[usize::from(slot.number()) - 1];
    let mut titles: Vec<String> = remote
        .ids()
        .into_iter()
        .filter_map(|id| remote.fields(id).map(|f| f.title.clone()))
        .collect();
    titles.sort();
    titles
}

/// The state on the card.
pub fn stored(world: &mut World, slot: Slot, kind: Kind) -> Option<ConnState> {
    use nota_core::connect::{ConnEvent, ConnStore};
    match world.store_conn(&ConnStore::Load {
        slot,
        settings: settings(kind),
    }) {
        ConnEvent::Loaded {
            state: Ok(state), ..
        } => Some(*state),
        _ => None,
    }
}

/// Starts the recording whose transcription makes the session, as `session` does, but does not run time on: the caller
/// steps the world event by event ([`World::step`]).
pub fn recorded(world: &mut World) {
    record(world, 3);
}

/// Cuts the power after the `k`-th event that follows `recorded` (all the events of 240 virtual seconds), starts the device
/// again on the same card, with the same other side, and runs one more session. `None`: the world had no `k`-th event.
pub fn cut_and_run_again(mut world: World, k: usize) -> Option<World> {
    recorded(&mut world);
    let limit = world.now().saturating_add(ms(240_000));
    for _ in 0..k {
        if !world.step(limit) {
            return None;
        }
    }
    let mut back = world.reboot(nota_storage::Persistence::Synced);
    back.net.in_range = vec![nota_sim::home()];
    back.store_latency = ms(100);
    back.start();
    back.run_for(ms(3_000));
    session(&mut back);
    Some(back)
}

/// How many events a whole session takes, and between which the connector's conversation lies (first and last event after
/// which an order to the `tx` thread had been asked for).
pub fn span_of_phase(mut world: World) -> (usize, usize, usize) {
    use nota_core::app::Effect;
    recorded(&mut world);
    let limit = world.now().saturating_add(ms(240_000));
    let conn = |w: &World| {
        w.asked()
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    Effect::Tx(nota_core::transcribe::session::TxCmd::Conn(_))
                )
            })
            .count()
    };
    let (mut steps, mut first, mut last, mut seen) = (0, None, 0, 0);
    while world.step(limit) {
        steps += 1;
        let now = conn(&world);
        if now > seen {
            first.get_or_insert(steps);
            last = steps;
            seen = now;
        }
    }
    (steps, first.unwrap_or(steps), last)
}

/// An event of the other side starting at `hour`:00 UTC on 2025-10-`day` (the scenarios run on Monday 2025-10-06) for an hour.
pub fn event_fields(title: &str, day: u8, hour: u8) -> RemoteFields {
    use nota_core::connect::conv::When;
    use nota_core::date::{CivilDate, Clock};
    let at = |hour: u8| When {
        date: CivilDate::new(2025, 10, day).expect("a day"),
        time: Clock::new(hour, 0),
        zone: Some("UTC".to_owned()),
    };
    RemoteFields {
        title: title.to_owned(),
        start: Some(at(hour)),
        end: Some(at(hour + 1)),
        ..RemoteFields::default()
    }
}

/// The titles of the events, sorted.
pub fn event_titles(world: &World) -> Vec<String> {
    let agenda = agenda_of(world);
    let mut titles: Vec<String> = agenda
        .events()
        .map(|e| agenda.text(e.title).to_owned())
        .collect();
    titles.sort();
    titles
}

/// Event `n` of a long calendar: one of 80 days from 2025-10-07 on, at an hour of the day, for an hour.
pub fn event_in(n: usize) -> RemoteFields {
    use nota_core::connect::conv::When;
    use nota_core::date::{CivilDate, Clock};
    let day = CivilDate::new(2025, 10, 7)
        .and_then(|d| d.add_days((n % 80) as i64))
        .expect("a day");
    let at = |hour: u8| When {
        date: day,
        time: Clock::new(hour, 0),
        zone: Some("UTC".to_owned()),
    };
    let hour = 6 + ((n / 80) % 12) as u8;
    RemoteFields {
        title: format!("Event {n:04}"),
        start: Some(at(hour)),
        end: Some(at(hour + 1)),
        ..RemoteFields::default()
    }
}
