// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg(not(feature = "fieldlog-content"))] // with the content switch the lines gain titles: `field_day_v5.rs` sweeps those
#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The `fl=4` day of the field log: the day of `field_day.rs` with the lines of the `fieldlog`
//! feature added: the morning sets two markers and has a stack low, an alarm wake answers its
//! reminder, the evening refuses a sleep, and a fourth session falls back to the hotspot (no saved
//! network in reach) and keeps web mode on for an hour. The files they leave are the fixtures of
//! the analyser under `tools/fieldlog/tests/day4/` (`UPDATE_FIELDLOG=1 cargo test -p nota-sim
//! --features fieldlog --test field_day_v4` writes them); the `fl=3` day beside it is
//! `field_day.rs`, which a default build runs.

mod common;

use common::field::{
    finish, morning_probes, quiet_probes, run_morning_with, seeded_card, start, until_asleep, utc,
    SPOKEN, TITLE,
};
use common::org::{org_device, unstarted_org_device, MONDAY};
use common::{
    boot, chord_short, last_toast, long, net_commands, open_settings, recording_bytes, short,
    stop_web, KEY,
};
use nota_core::app::Screen;
use nota_core::fieldlog::{HeapReading, HotspotWhy, Hw, Join, Pm, PmLocks, Probes, Record};
use nota_core::params::{P_FLD_MARKS, P_FLD_POLL_AWAKE, P_SLEEP_LIST, P_SLEEP_PAUSED};
use nota_core::view::ToastKind;
use nota_core::web::HotspotReason;
use nota_core::web::NetCmd;
use nota_core::{Button, WakeReason};
use nota_sim::{card_with, ms, saved, World};
use nota_storage::fieldlog::{append_events, append_session_line, Kept};
use nota_storage::{MemVfs, Persistence};

/// The network the fourth session has saved and never finds: its name and password must reach
/// neither file.
const NET_NAME: &str = "Ember-Lounge-5G";
const NET_PASS: &str = "tulip-4321-secret";

fn fixtures() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/fieldlog/tests/day4")
}

/// `ADVANCED ›` opened on its last row, `MARK` (Settings top, the toggle on, the level).
fn open_the_mark_row(world: &mut World) {
    open_settings(world);
    // the rows above `ADVANCED ›`, `LOCK` among them (the sim tells the application the lock)
    for _ in 0..16 {
        short(world, Button::B);
    }
    long(world, Button::B);
    short(world, Button::B);
    long(world, Button::B);
    short(world, Button::B);
    short(world, Button::B);
}

/// B long on `MARK` and A short to take the toast away.
fn set_a_marker(world: &mut World, n: u8) {
    long(world, Button::B);
    assert_eq!(last_toast(world), Some(ToastKind::Mark(n)));
    short(world, Button::A);
}

/// The morning with two markers and two stack lows in its web mode (the `before_stop` of
/// `run_morning_with`).
fn morning_with_markers() -> World {
    run_morning_with(|world| {
        world.stack_free = 3_300;
        open_the_mark_row(world);
        set_a_marker(world, 1);
        world.stack_free = 2_800;
        set_a_marker(world, 2);
        world.stack_free = u32::MAX;
        assert_eq!(
            world.app.screen(),
            Screen::Settings(nota_core::settings::tree::SettingsLevel::Advanced)
        );
    })
}

fn pm() -> Pm {
    Pm {
        up_ms: 640,
        mhz: 160,
        max_mhz: 160,
        min_mhz: 80,
        light_sleep: false,
        locks: Some(PmLocks {
            cpu: 1,
            apb: 0,
            no_light_sleep: 2,
        }),
    }
}

/// What the platform measured in the morning: one codec start, the three refresh modes and the TLS
/// client of the sync session.
fn hw() -> Hw {
    let mut hw = Hw::default();
    hw.codec.note(41);
    hw.full.note(1_478);
    hw.partial.note(590);
    hw.partial.note(612);
    hw.fast.note(280);
    hw.tls.note(7_900);
    hw
}

/// Three recordings and no reminder: the fourth session's clock is past the seeded one.
fn plain_card() -> MemVfs {
    card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))))
}

/// The fourth session: a power-on with the network of `NET_NAME` saved and none in reach, so web
/// mode falls back to the hotspot, kept on for an hour by a browser asking every minute.
fn web_hour() -> World {
    let mut info = boot(true, true);
    info.networks = saved(&[(NET_NAME, NET_PASS)]).unwrap();
    let mut world = World::new(info, Some(plain_card())).with_field_log(
        4,
        WakeReason::ButtonA,
        start("deep_sleep", MONDAY + 9_000, None, 0),
    );
    world.utc_at_boot = Some(utc(MONDAY + 9_000));
    world.net.in_range = Vec::new();
    world.start();
    world.run_for(ms(1_500));
    chord_short(&mut world);
    world.run_for(ms(8_000));
    assert!(matches!(
        world.app.screen(),
        Screen::Setup {
            kind: HotspotReason::Fallback,
            ..
        }
    ));
    for minute in 0..63u32 {
        let now = world.now();
        world.server.request(now);
        world.heap = HeapReading {
            free: 118_000 - minute * 300,
            largest: 64_000 - minute * 100,
            min: 95_000 - minute * 250,
        };
        world.run_for(ms(60_000));
    }
    world
}

fn hotspot_record() -> Record {
    Record::Hotspot {
        why: HotspotWhy::NoneFound,
        nets: 1,
        joins: vec![Join {
            index: 0,
            ms: 8_000,
            fail: HotspotWhy::NoneFound,
        }],
        up_ms: 9_900,
    }
}

/// The four sessions of the day and the files they leave on a card.
fn the_day() -> (MemVfs, Vec<String>, Vec<String>) {
    let mut card = MemVfs::new();
    let mut lines = Vec::new();
    let mut blocks = Vec::new();
    let mut write = |line: String, block: String, card: &mut MemVfs| {
        assert_eq!(
            append_session_line(card, &line, None).unwrap(),
            Kept::Written
        );
        assert_eq!(append_events(card, &block, None).unwrap(), Kept::Written);
        lines.push(line);
        blocks.push(block);
    };

    let mut a = morning_with_markers();
    let probes = Probes {
        pm: Some(pm()),
        hw: hw(),
        ..morning_probes()
    };
    let (line, block) = finish(&mut a, MONDAY, &probes);
    write(line, block, &mut card);

    let mut b = a
        .wake_alarm(Persistence::Synced, utc(MONDAY + 601))
        .with_field_log(
            2,
            WakeReason::Alarm,
            start("deep_sleep", MONDAY + 601, Some(MONDAY + 600), 0),
        );
    b.start();
    b.run_for(ms(1_500));
    short(&mut b, Button::A);
    until_asleep(&mut b);
    let (line, block) = finish(&mut b, MONDAY + 601, &quiet_probes(Some((2_950, 31))));
    write(line, block, &mut card);

    let mut c = b.wake(Persistence::Synced).with_field_log(
        3,
        WakeReason::ButtonA,
        start("deep_sleep", MONDAY + 7_200, Some(MONDAY + 1_002), 1),
    );
    c.start();
    c.run_for(ms(1_500));
    c.power.set_a_held(true);
    c.run_for(ms(P_SLEEP_LIST.get() + 2_000));
    c.power.set_a_held(false);
    until_asleep(&mut c);
    let (line, block) = finish(&mut c, MONDAY + 7_200, &quiet_probes(Some((1_100, 12))));
    write(line, block, &mut card);

    let mut d = web_hour();
    assert!(
        net_commands(&d).contains(&NetCmd::StartHotspot {
            reason: HotspotReason::Fallback
        }),
        "the application fell back to the hotspot"
    );
    stop_web(&mut d);
    until_asleep(&mut d);
    let mut probes = quiet_probes(Some((3_300, 40)));
    probes.records.push(hotspot_record());
    probes.pm = Some(pm());
    let (line, block) = finish(&mut d, MONDAY + 9_000, &probes);
    write(line, block, &mut card);
    (card, lines, blocks)
}

fn lines_of<'a>(block: &'a str, kind: &str) -> Vec<&'a str> {
    let needle = format!(",k={kind}");
    block.lines().filter(|l| l.contains(&needle)).collect()
}

#[test]
fn the_day_is_written_as_the_fifth_format() {
    let (_, lines, _) = the_day();
    assert_eq!(lines.len(), 4);
    for line in &lines {
        assert!(line.ends_with(",fl=5"), "{line}");
    }
}

#[test]
fn the_morning_has_the_hardware_line_and_the_other_sessions_have_none() {
    let (_, _, blocks) = the_day();
    assert_eq!(
        lines_of(&blocks[0], "hw"),
        [format!(
            "E,boot=1,up={},k=hw,codec_n=1,codec_ms=41,rf_full_n=1,rf_full_ms=1478,rf_part_n=2,rf_part_ms=612,rf_fast_n=1,rf_fast_ms=280,tls_n=1,tls_b=7900",
            awake_of(&blocks[0])
        )]
    );
    for block in &blocks[1..] {
        assert!(lines_of(block, "hw").is_empty());
    }
}

/// The `awake_ms` of the block's `S,` head, which is the `up` of a line written at the close.
fn awake_of(block: &str) -> String {
    let head = block.lines().next().expect("a block has a head");
    let at = head.find("awake_ms=").expect("the head has awake_ms");
    head[at + 9..].to_string()
}

#[test]
fn the_morning_has_a_timeline_two_markers_and_the_stack_lows() {
    let (_, lines, blocks) = the_day();
    let block = &blocks[0];
    assert_eq!(
        lines_of(block, "mark").len(),
        2,
        "two markers: {}",
        lines_of(block, "mark").join("\n")
    );
    assert!(block.contains(",k=mark,n=1\n") && block.contains(",k=mark,n=2\n"));
    let tl = lines_of(block, "tl");
    assert!(tl.len() >= 3, "{tl:?}");
    assert!(tl[0].contains(",s=0:v.Home;"), "{}", tl[0]);
    let all = tl.join("\n");
    for word in [
        "g.BL",
        "g.BS",
        "g.AS",
        "g.CL",
        "v.Settings",
        "v.Toast/Settings",
    ] {
        assert!(all.contains(word), "{word} not in the timeline");
    }
    let end = tl.last().unwrap();
    assert!(
        end.contains("end=1,n=") && end.ends_with(",drop=0"),
        "{end}"
    );
    let stk = lines_of(block, "stk");
    assert_eq!(stk.len(), 2, "{stk:?}");
    assert!(
        stk[0].contains("thr=app,free=3300,ev=a_down,v=WebReady"),
        "{}",
        stk[0]
    );
    assert!(stk[1].contains("free=2800"), "{}", stk[1]);
    for needle in ["mark_n=2", "stk_n=2", "poll_n=", "tl_drop=0"] {
        assert!(lines[0].contains(needle), "{needle} in {}", lines[0]);
    }
    assert!(
        block.contains("k=pm,mhz=160,max=160,min=80,ls=0,cpu=1,apb=0,nols=2"),
        "{block}"
    );
}

#[test]
fn the_alarm_wake_answers_its_reminder_after_the_alarm_time() {
    let (_, lines, blocks) = the_day();
    let rem = lines_of(&blocks[1], "rem");
    assert_eq!(rem.len(), 1, "{rem:?}");
    let line = rem[0];
    assert!(
        line.contains(",plan=1759741800,shown_up="),
        "the alarm of the reminder's moment: {line}"
    );
    assert!(line.contains(",woke=alarm,outcome=later"), "{line}");
    let off: i64 = line
        .split(',')
        .find_map(|f| f.strip_prefix("off_ms="))
        .and_then(|v| v.parse().ok())
        .unwrap();
    assert!(
        (1_000..3_000).contains(&off),
        "shown {off} ms after the alarm: {line}"
    );
    assert!(lines[1].contains("alerts=1,"), "{}", lines[1]);
}

#[test]
fn the_fallback_and_an_hour_of_web_mode_leave_their_lines() {
    let (_, lines, blocks) = the_day();
    let block = &blocks[3];
    assert_eq!(
        lines_of(block, "hot"),
        ["E,boot=4,up=9900,k=hot,why=none_found,nets=1,j=0:8000:none_found"]
    );
    // the lines that went out in mid-session are in the world's own card file, not here: the
    // session's last block holds the rest, and `poll_n` counts them all
    let counted: usize = lines[3]
        .split(',')
        .find_map(|f| f.strip_prefix("poll_n="))
        .and_then(|v| v.parse().ok())
        .unwrap();
    let hour = usize::try_from(3_600_000 / P_FLD_POLL_AWAKE.get()).unwrap();
    assert!(
        (hour..hour + 60).contains(&counted),
        "an hour of web mode at the poll period: {counted}"
    );
    let polls = lines_of(block, "poll");
    assert!(!polls.is_empty() && polls.len() <= counted);
    assert!(
        polls[0].contains(",k=poll,free=102400,largest=58800,min=82000,mv=3912,mhz=80,st=app:2000"),
        "the heap goes down over the hour: {}",
        polls[0]
    );
    assert!(block.contains("k=pm,mhz=160,"), "{block}");
    assert!(
        block.contains("v.Setup"),
        "the timeline shows the fallback screen"
    );
}

#[test]
fn nothing_the_user_owns_reaches_either_file() {
    let (card, ..) = the_day();
    let telem =
        String::from_utf8(card.contents(nota_core::card_path!("TELEM.TXT")).unwrap()).unwrap();
    let events = String::from_utf8(
        card.contents(nota_core::card_path!("LOG/FLD_0001.LOG"))
            .unwrap(),
    )
    .unwrap();
    assert!(
        events.contains("k=hot,") && events.contains("k=tl,"),
        "the sweep covers the v4 lines"
    );
    for needle in [
        KEY, "12345678", TITLE, SPOKEN, "Quagmire", "quokka", "zebra", "Zebra", "dentist",
        NET_NAME, NET_PASS, "Ember", "tulip",
    ] {
        assert!(!telem.contains(needle), "{needle} in TELEM.TXT");
        assert!(!events.contains(needle), "{needle} in FLD_0001.LOG");
    }
    assert!(!telem.contains("ssid") && !events.contains("ssid"));
    for text in [&telem, &events] {
        assert!(text.is_ascii());
        assert!(text.lines().all(|l| l.len() < 3_000), "a line is too long");
    }
}

#[test]
fn the_files_are_the_analysers_fixtures() {
    let (card, ..) = the_day();
    let telem = card.contents(nota_core::card_path!("TELEM.TXT")).unwrap();
    let events = card
        .contents(nota_core::card_path!("LOG/FLD_0001.LOG"))
        .unwrap();
    let dir = fixtures();
    if std::env::var_os("UPDATE_FIELDLOG").is_some() {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("TELEM.TXT"), &telem).unwrap();
        std::fs::write(dir.join("FLD_0001.LOG"), &events).unwrap();
    }
    assert_eq!(
        telem,
        std::fs::read(dir.join("TELEM.TXT")).expect("run with UPDATE_FIELDLOG=1 once"),
        "TELEM.TXT"
    );
    assert_eq!(
        events,
        std::fs::read(dir.join("FLD_0001.LOG")).expect("run with UPDATE_FIELDLOG=1 once"),
        "FLD_0001.LOG"
    );
}

#[test]
fn a_hundred_presses_of_mark_write_p_fld_marks_markers() {
    let mut world = unstarted_org_device(seeded_card(), MONDAY, true, true).with_field_log(
        1,
        WakeReason::PowerOn,
        start("power_on", MONDAY, None, 0),
    );
    world.start();
    world.run_for(ms(1_500));
    open_the_mark_row(&mut world);
    for n in 1..=P_FLD_MARKS as u8 {
        set_a_marker(&mut world, n);
    }
    long(&mut world, Button::B);
    assert_eq!(
        last_toast(&world),
        Some(ToastKind::Mark(P_FLD_MARKS as u8)),
        "the number stops at the limit"
    );
    let (line, block) = finish(&mut world, MONDAY, &Probes::default());
    assert_eq!(lines_of(&block, "mark").len(), P_FLD_MARKS);
    assert!(line.contains(&format!(",mark_n={P_FLD_MARKS},")), "{line}");
    assert!(!block.contains("k=mark,n=100"));
}

/// The idle audit with the field log on: the same effects and timers, and no work of its own (the
/// heap timer's stand-in changes nothing the device does).
#[test]
fn the_field_log_changes_nothing_the_device_does() {
    let run = |field: bool| {
        let mut world =
            if field {
                let mut world = unstarted_org_device(seeded_card(), MONDAY, true, true)
                    .with_field_log(1, WakeReason::PowerOn, start("power_on", MONDAY, None, 0));
                world.start();
                world.run_for(ms(1_500));
                world
            } else {
                org_device(seeded_card(), MONDAY, true, true)
            };
        world.run_for(ms(2 * P_SLEEP_LIST.get().max(P_SLEEP_PAUSED.get())));
        (
            world.asked(),
            world.sleeps.clone(),
            world.frames.len(),
            world.app.next_deadline(),
        )
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn the_poll_lines_stop_when_the_device_sleeps() {
    let mut world = unstarted_org_device(seeded_card(), MONDAY, true, true).with_field_log(
        1,
        WakeReason::PowerOn,
        start("power_on", MONDAY, None, 0),
    );
    world.start();
    world.run_for(ms(1_500));
    world.run_for(ms(100_000));
    until_asleep(&mut world);
    let (_, block) = finish(&mut world, MONDAY, &Probes::default());
    let slept_at = world.sleeps[0].0.get() + 95;
    for line in lines_of(&block, "poll") {
        let up: u64 = line
            .split(',')
            .find_map(|f| f.strip_prefix("up="))
            .and_then(|v| v.parse().ok())
            .unwrap();
        assert!(up <= slept_at, "a poll line after the sleep: {line}");
    }
}
