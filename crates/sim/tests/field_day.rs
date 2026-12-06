// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg(not(feature = "fieldlog"))] // with the feature the day is `field_day_v4.rs` (`fl=4`)
#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! A day of the field log in virtual time: three sessions of the real `App` with the field log fed
//! the way the executor feeds it. The morning records and organises a memo, plays one, runs web
//! mode, loses and finds the card and fails a request; an alarm wakes the device for a reminder;
//! the evening has a refused sleep. The files they leave are the golden fixtures of the analyser
//! (`tools/fieldlog/tests/day/`; `UPDATE_FIELDLOG=1 cargo test -p nota-sim --test field_day`
//! rewrites them).

mod common;

use common::field::{
    finish, morning_probes, quiet_probes, run_morning, seeded_card, start, until_asleep, utc,
    SPOKEN, TITLE,
};
use common::org::{org_device, unstarted_org_device, MONDAY};
use common::{short, KEY};
use nota_core::fieldlog::{
    crumbs::{self, Ring},
    Probes, StartInfo, Tag,
};
use nota_core::params::{P_SLEEP_LIST, P_SLEEP_PAUSED};
use nota_core::{Button, WakeReason};
use nota_sim::{ms, World};
use nota_storage::fieldlog::{append_events, append_session_line, Kept};
use nota_storage::{MemVfs, Persistence};

fn fixtures() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/fieldlog/tests/day")
}

/// The three sessions of the day and the files they leave on a card.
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

    let mut a = run_morning();
    let (line, block) = finish(&mut a, MONDAY, &morning_probes());
    write(line, block, &mut card);

    let asleep = a;
    let mut b = asleep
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
    (card, lines, blocks)
}

#[test]
fn the_morning_leaves_the_numbers_a_day_of_use_needs() {
    let (_, lines, blocks) = the_day();
    let morning = &lines[0];
    for needle in [
        "wake=power_on",
        "rst=power_on",
        "end=idle",
        "rec_n=2",
        "play_n=1",
        "web_n=1",
        "card_out=1",
        "card_in=1",
        "alarm_next=1759741800",
        "vf_Home=",
        "hp_n=7,hp_drop=0",
        "fl=3",
    ] {
        assert!(morning.contains(needle), "{needle} not in {morning}");
    }
    assert!(
        morning.contains("tx_n=1") && morning.contains("org_n=1"),
        "{morning}"
    );
    assert!(blocks[0].contains("k=bat,what=rec,mv="), "{}", blocks[0]);
    assert!(blocks[0].contains("k=card,what=out"), "{}", blocks[0]);
}

#[test]
fn the_wake_stages_and_the_heap_steps_are_in_the_morning_block() {
    let (_, _, blocks) = the_day();
    let block = &blocks[0];
    let wake = block
        .lines()
        .find(|l| l.contains("k=wake"))
        .expect("a wake line");
    for needle in [
        "main=96,gate=148,nvs=187,bootrun=236,card=301,list=560,agenda=2220,ui=312,prepared=389,",
        "scene=603,handed=640,done=2118,render_us=91000,present_ms=1478,wave_ms=1250",
    ] {
        assert!(wake.contains(needle), "{needle} not in {wake}");
    }
    let heap: Vec<&str> = block.lines().filter(|l| l.contains("k=heap")).collect();
    assert_eq!(heap.len(), 7, "{block}");
    assert!(heap[0].contains("at=sess_join,free=112000,largest=56000,min=98000"));
    assert!(
        heap[4].contains("at=org_end") && heap[4].ends_with("min=41500"),
        "{}",
        heap[4]
    );
    assert!(heap[6].ends_with("min=41500,conn=3"), "{}", heap[6]);
    assert!(
        !block.contains("live="),
        "no step reached a new low: {block}"
    );
    let order = |k: &str| block.find(k).expect(k);
    assert!(order("k=wake") < order("k=heap"));
    assert!(
        !blocks[1].contains("k=heap"),
        "a session that took no step has none"
    );
}

#[test]
fn the_alarm_wake_is_compared_with_its_alarm_and_the_alert_is_answered() {
    let (_, lines, blocks) = the_day();
    let alarm = &lines[1];
    for needle in [
        "wake=alarm",
        "alarm_off_s=1",
        "unexp=0",
        "alerts=1",
        "alert_later=1",
        "fl_b=2950,fl_ms=31",
    ] {
        assert!(alarm.contains(needle), "{needle} not in {alarm}");
    }
    assert!(
        blocks[1].contains("k=alert,outcome=later,press_ms="),
        "{}",
        blocks[1]
    );
}

#[test]
fn a_refused_sleep_is_counted_and_the_restart_before_it_is_carried() {
    let (_, lines, blocks) = the_day();
    let evening = &lines[2];
    assert!(
        evening.contains("refused=2") && evening.contains("restarts=1"),
        "{evening}"
    );
    assert!(evening.contains("end=idle"), "{evening}");
    assert!(blocks[2].contains("k=refuse,n=2"), "{}", blocks[2]);
}

#[test]
fn the_press_to_picture_times_are_measured_in_the_morning() {
    let (_, lines, _) = the_day();
    let line = &lines[0];
    let field = |key: &str| -> String {
        line.split(',')
            .find_map(|f| f.strip_prefix(&format!("{key}=")))
            .unwrap_or_else(|| panic!("{key} in {line}"))
            .to_string()
    };
    let rel_a = field("g_rel_a");
    let n: u32 = rel_a.split('/').next().unwrap().parse().unwrap();
    assert!(n >= 1, "{rel_a}");
    assert_ne!(field("rec_lat"), "0/na/na");
    assert_ne!(field("ag_ms"), "na");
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
    for needle in [
        KEY, "12345678", TITLE, SPOKEN, "Quagmire", "quokka", "zebra", "Zebra", "dentist",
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

/// The idle audit with the field log on: the same effects and timers, and no work of its own.
#[test]
fn the_field_log_changes_nothing_the_device_does() {
    let run = |field: bool| {
        let mut world = org_device_with(field);
        world.run_for(ms(2 * P_SLEEP_LIST.get().max(P_SLEEP_PAUSED.get())));
        let effects = world.asked();
        (
            effects,
            world.sleeps.clone(),
            world.frames.len(),
            world.app.next_deadline(),
        )
    };
    assert_eq!(run(true), run(false));
}

fn org_device_with(field: bool) -> World {
    if !field {
        return org_device(seeded_card(), MONDAY, true, true);
    }
    let mut world = unstarted_org_device(seeded_card(), MONDAY, true, true).with_field_log(
        1,
        WakeReason::PowerOn,
        start("power_on", MONDAY, None, 0),
    );
    world.start();
    world.run_for(ms(1_500));
    world
}

#[test]
fn a_crash_is_reported_with_its_breadcrumbs_at_the_next_start() {
    let mut ring = Ring::zeroed();
    ring.reset();
    for (i, tag) in [
        Tag::BtnADown,
        Tag::BtnAUp,
        Tag::FxRender,
        Tag::FxAgendaAppend,
    ]
    .into_iter()
    .enumerate()
    {
        ring.push(tag, 1_000 + i as u32 * 40);
    }
    let crash = crumbs::crash_lines(5, "task_wdt", &ring, None);
    let mut world = unstarted_org_device(seeded_card(), MONDAY, true, true).with_field_log(
        6,
        WakeReason::Reset,
        StartInfo {
            crash,
            ..start("task_wdt", MONDAY, None, 0)
        },
    );
    world.start();
    world.run_for(ms(1_500));
    let (_, block) = finish(&mut world, MONDAY, &Probes::default());
    let lines: Vec<&str> = block.lines().collect();
    assert_eq!(
        lines[0],
        "CRASH|boot=5,rst=task_wdt,ring=valid,total=4,dump=none"
    );
    assert_eq!(
        lines[1],
        "CRUMBS|1000:a_down 1040:a_up 1080:fx_render 1120:fx_agenda_append"
    );
    assert!(lines[2].starts_with("S,boot=6,"));
}

/// Without the feature `fieldlog` a session writes the `fl=3` format and none of the lines of field
/// log v4 (`field_day_v4.rs` has the day with them).
#[test]
fn a_product_build_writes_no_line_of_the_fourth_format() {
    let (_, lines, blocks) = the_day();
    for line in &lines {
        assert!(line.ends_with(",fl=3"), "{line}");
        for key in ["tl_n=", "tl_drop=", "mark_n=", "poll_n=", "stk_n="] {
            assert!(!line.contains(key), "{key} in {line}");
        }
    }
    for block in &blocks {
        for kind in ["tl", "rem", "hot", "pm", "hp", "poll", "mark", "stk"] {
            assert!(
                !block.contains(&format!(",k={kind},")) && !block.contains(&format!(",k={kind}\n")),
                "k={kind} in {block}"
            );
        }
    }
}
