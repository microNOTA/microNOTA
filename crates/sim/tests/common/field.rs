// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The shared pieces of the field-log days: the morning's probes and
//! session, the quiet probes of the later sessions, the end of a session. `field_day.rs` is the
//! `fl=3` day of a default build, `field_day_v4.rs` the `fl=4` day of the feature `fieldlog`.

use super::org::{reminded, reminder_utc, said, seed, task_op, unstarted_org_device, MONDAY};
use super::{chord_long, chord_short, id, long, open_new_memo, record, recording_bytes, stop_web};
use nota_core::agenda::journal::Op;
use nota_core::app::Screen;
use nota_core::fieldlog::{
    AgendaProbe, AudioProbe, CardProbe, FirstFrame, FrameStat, HeapAt, HeapReading, HeapSteps,
    Live, MemoryProbe, Probes, Record, Stage, StartInfo, Thread, Warn,
};
use nota_core::organise::schema::DateOrigin;
use nota_core::{Button, UnixSecs, WakeReason};
use nota_sim::model::draft::{self, task_on};
use nota_sim::{card_with, ms, Reply, World};
use nota_storage::{MemVfs, Persistence};

pub const TITLE: &str = "Zebra dentist visit";
/// A service's message: logged only with the content switch.
pub const ERROR_TEXT: &str = "Overloaded pelican";
/// The summary's text, which no content switch logs.
pub const SUMMARY: &str = "Ocelot appointment notes";
pub const SPOKEN: &str = "Call Doctor Quagmire about the zebra tooth";
pub const REMINDER_TASK: &str = "Water the quokka";

pub fn utc(secs: i64) -> UnixSecs {
    UnixSecs::new(secs)
}

pub fn start(rst: &'static str, at: i64, plan: Option<i64>, restarts: u32) -> StartInfo {
    StartInfo {
        rst,
        restarts,
        alarm_plan: plan.map(utc),
        utc: Some(utc(at)),
        heap_free: Some(148_000),
        crash: Vec::new(),
    }
}

pub fn heap_steps() -> HeapSteps {
    let mut heap = HeapSteps::default();
    let reading = |free: u32, min: u32| HeapReading {
        free,
        largest: free / 2,
        min,
    };
    let web = Live::Web.bit();
    let steps = [
        (4_100, HeapAt::SessionJoin, reading(112_000, 98_000), web),
        (4_900, HeapAt::TxBegin, reading(108_000, 98_000), web),
        (9_000, HeapAt::TxEnd, reading(96_000, 52_000), web),
        (9_800, HeapAt::OrgBegin, reading(95_000, 52_000), web),
        (14_000, HeapAt::OrgEnd, reading(80_000, 41_500), web),
        (14_800, HeapAt::SessionEnd, reading(131_000, 41_500), 0),
    ];
    for (up, at, reading, live) in steps {
        heap.record(up, at, reading, None, live);
    }
    heap.record(
        21_000,
        HeapAt::Conn,
        reading(70_000, 41_500),
        Some(3),
        web | Live::Tls.bit(),
    );
    heap
}

/// What the platform would hand over after the morning's session.
pub fn morning_probes() -> Probes {
    Probes {
        stages: vec![
            (Stage::Main, 96),
            (Stage::Gate, 148),
            (Stage::Nvs, 187),
            (Stage::BootRun, 236),
            (Stage::Card, 301),
            (Stage::Ui, 312),
            (Stage::Prepared, 389),
            (Stage::List, 560),
            (Stage::Scene, 603),
            (Stage::Handed, 640),
            (Stage::Done, 2_118),
            (Stage::Agenda, 2_220),
        ],
        first_frame: Some(FirstFrame {
            render_us: 91_000,
            present_ms: 1_478,
            wave_ms: 1_250,
        }),
        heap: heap_steps(),
        #[cfg(feature = "fieldlog")]
        pm: None,
        #[cfg(feature = "fieldlog")]
        hw: Default::default(),
        memory: MemoryProbe {
            heap_free: Some(131_000),
            heap_min: Some(41_500),
            psram_free: Some(7_400_000),
        },
        stacks: vec![
            (Thread::Main, 3_900),
            (Thread::Ui, 5_100),
            (Thread::App, 4_200),
            (Thread::Store, 6_000),
            (Thread::Net, 2_500),
            (Thread::Tx, 6_800),
            (Thread::Org, 6_500),
        ],
        frames: vec![
            frame("Home", 9, 14_000, 52_000, 590, 3_900, 1, 8),
            frame("MemoDetail", 3, 31_000, 84_000, 640, 1_900, 0, 3),
        ],
        audio: AudioProbe {
            captures: 1,
            overruns: 0,
            pool_low: Some(9),
            write_max_ms: 36,
            stall: [210, 14, 2, 1, 0, 0],
            plays: 1,
            underruns: 0,
        },
        card: CardProbe {
            mounts: 2,
            mount_ms_max: 43,
            mount_fail: 0,
            read_err: 0,
            write_err: 0,
            other_err: 1,
            wrote_b: 160_000,
            free_mib: Some(7_000),
        },
        agenda: AgendaProbe {
            load_ms: Some(95),
            snapshot_b: Some(1_800),
            journal_b: Some(2_400),
        },
        slow: Some(("agenda_load", 95)),
        records: vec![
            Record::Radio {
                reason: "session",
                join_ms: Some(3_100),
                rssi: Some(-58),
                tries: 1,
                on_s: 41,
                fail: "ok",
                up_ms: 52_000,
            },
            Record::ClockSync {
                offset_ms: Some(-840),
                up_ms: 52_100,
            },
            Record::Tx {
                bytes: 160_044,
                ms: 3_700,
                class: "text",
                #[cfg(feature = "fieldlog-content")]
                err: Some(ERROR_TEXT.to_string()),
                up_ms: 53_000,
            },
            Record::Org {
                round: 1,
                ms: 4_600,
                class: "answer",
                tokens_in: 910,
                tokens_out: 130,
                #[cfg(feature = "fieldlog-content")]
                err: Some(ERROR_TEXT.to_string()),
                up_ms: 58_000,
            },
            Record::Radio {
                reason: "web",
                join_ms: None,
                rssi: None,
                tries: 3,
                on_s: 12,
                fail: "not_found",
                up_ms: 95_000,
            },
        ],
        records_dropped: Default::default(),
        warns: vec![Warn {
            target: "firmware::store",
            error: false,
            up_ms: 71_000,
            msg: "card probe failed, retrying".to_string(),
        }],
        warns_dropped: 0,
        prev_write: None,
        lost: 0,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn frame(
    name: &str,
    n: u32,
    max: u32,
    sum: u64,
    pmax: u32,
    psum: u64,
    full: u32,
    part: u32,
) -> FrameStat {
    FrameStat {
        name: name.to_string(),
        n,
        render_max_us: max,
        render_sum_us: sum,
        first_render_us: max,
        later_max_us: if n > 1 { max / 2 } else { 0 },
        present_max_ms: pmax,
        present_sum_ms: psum,
        full,
        partial: part,
    }
}

pub fn quiet_probes(prev: Option<(u32, u32)>) -> Probes {
    Probes {
        memory: MemoryProbe {
            heap_free: Some(140_000),
            heap_min: Some(55_000),
            psram_free: Some(7_500_000),
        },
        stacks: vec![(Thread::App, 4_000), (Thread::Ui, 5_000)],
        frames: vec![frame("Reminder", 1, 18_000, 18_000, 600, 600, 1, 0)],
        prev_write: prev,
        ..Probes::default()
    }
}

pub fn seeded_card() -> MemVfs {
    seeded_card_with(Vec::new())
}

/// The card of `seeded_card` with these operations before its task.
pub fn seeded_card_with(first: Vec<Op>) -> MemVfs {
    let mut card = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    let task = reminded(
        task_op(1, REMINDER_TASK, None),
        vec![reminder_utc("2025-10-06", "09:10")],
    );
    seed(&mut card, first.into_iter().chain([task]));
    card
}

pub fn morning() -> World {
    morning_on(seeded_card())
}

pub fn morning_on(card: MemVfs) -> World {
    let world = unstarted_org_device(card, MONDAY, true, true).with_field_log(
        1,
        WakeReason::PowerOn,
        start("power_on", MONDAY, None, 0),
    );
    let mut world = world;
    world.start();
    world.run_for(ms(1_500));
    world
}

pub fn memo_draft() -> nota_core::organise::schema::Round1 {
    let mut memo = draft::round1(TITLE);
    memo.summary = vec![SUMMARY.into()];
    memo.tasks = vec![task_on(TITLE, "2025-10-07", None, DateOrigin::Relative)];
    memo
}

/// The morning: record and organise, play, the card gone and back, a failed request, web mode,
/// then the idle sleep. No pause is as long as the sleep time, so the device stays awake.
pub fn run_morning() -> World {
    run_morning_with(|_| {})
}

/// The same, with `before_stop` run while web mode is still on (the `fl=4` day sets its markers).
pub fn run_morning_with(before_stop: impl FnOnce(&mut World)) -> World {
    run_morning_on(seeded_card(), before_stop)
}

/// The same on this card.
pub fn run_morning_on(card: MemVfs, before_stop: impl FnOnce(&mut World)) -> World {
    let mut world = morning_on(card);
    said(&mut world, 4, SPOKEN);
    world.model.script(id(4), 1, [memo_draft()]);
    record(&mut world, 5);
    world.run_for(ms(10_000));
    open_new_memo(&mut world);
    long(&mut world, Button::B);
    world.run_for(ms(4_000));
    chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    world.remove_card();
    world.run_for(ms(6_000));
    let card = world.card().reboot(Persistence::Synced);
    world.insert_card(card);
    world.run_for(ms(12_000));
    world.service.script(
        id(5),
        [Reply::Transient {
            status: 503,
            retry_after: None,
        }],
    );
    record(&mut world, 3);
    world.run_for(ms(12_000));
    chord_short(&mut world);
    world.run_for(ms(15_000));
    before_stop(&mut world);
    stop_web(&mut world);
    until_asleep(&mut world);
    world
}

/// Runs on until the device has gone to sleep (the session ends there).
pub fn until_asleep(world: &mut World) {
    for _ in 0..120 {
        if !world.sleeps.is_empty() {
            return;
        }
        world.run_for(ms(1_000));
    }
    panic!("the device did not go to sleep");
}

/// The end of a session: the line and the block, `utc0` being the clock reading at the boot.
pub fn finish(world: &mut World, utc0: i64, probes: &Probes) -> (String, String) {
    let now = world.now();
    let utc = utc0 + (now.get() / 1000) as i64;
    let session = world.field.as_mut().expect("a field log");
    let finished = session.finish(
        now,
        Some(UnixSecs::new(utc)),
        now.get() + 95,
        Some(3_960),
        Some(90),
        probes,
    );
    (finished.line.to_string(), finished.block.expect("a block"))
}
