// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file
#![cfg(feature = "fieldlog")]

//! The `fl=5` lines: the morning of `field_day.rs` makes the attempt lines (a refused request and
//! an answered one, for both threads), the queue line and a thread that ended under no order, and
//! the privacy sweep reads every one of them for what the user owns. The tests also cover the alarm
//! lines (planned in the morning, fired at the alarm wake, missed at a late one), the reason for
//! staying offline (nothing queued; the join that failed), the date's resolution and the hint
//! counts of the attempt line. They add the mid-session flush and the content switch's two keys.
//! The day of two mornings, twelve timer wakes and a flushed session, written to the files of
//! `tools/fieldlog/tests/day5/` (`day5content/` under the switch) that the analyser reads
//! (`UPDATE_FIELDLOG=1 cargo test -p nota-sim --features fieldlog --test field_day_v5`, then the
//! same with `--features fieldlog-content`).

mod common;

use common::field::{
    finish, morning_probes, quiet_probes, run_morning_on, run_morning_with, seeded_card,
    seeded_card_with, start, until_asleep, utc, ERROR_TEXT, SPOKEN, SUMMARY, TITLE,
};
use common::org::{project_with_aliases_op, said, unstarted_org_device, FRIDAY_EARLY, MONDAY};
use common::{boot, chord_short, id, record, KEY};
use nota_core::app::{Event, OrgEvent};
use nota_core::fieldlog::tail::Tail;
use nota_core::fieldlog::{
    standby_keys, HotspotWhy, Join, Note, QueueEv, Record, StandbyFacts, Step,
};
use nota_core::organise::schema::DateOrigin;
use nota_core::telemetry::Line;
use nota_core::{Button, UnixSecs, WakeReason};
use nota_sim::model::draft::{self, task_on};
use nota_sim::{card_with, ms, saved, World};
use nota_storage::fieldlog::{append_events, append_session_line, Kept};
use nota_storage::{MemVfs, Persistence};

/// What the user owns and no build logs: the key, the spoken text and the words of the memo, a
/// summary, the saved network.
const NEVER: [&str; 13] = [
    KEY, "12345678", SPOKEN, "Quagmire", "quokka", "tooth", "Doctor", SUMMARY, "Ocelot", NET_NAME,
    NET_PASS, "Ember", "tulip",
];

/// What only the content switch logs: a title and a service's message.
const CONTENT: [&str; 4] = [TITLE, "zebra", "Zebra", ERROR_TEXT];

const NET_NAME: &str = "Ember-Lounge-5G";
const NET_PASS: &str = "tulip-4321-secret";

fn morning_world() -> World {
    run_morning_with(|world| {
        let at = world.now().saturating_add(ms(200));
        world.schedule(at, Event::Org(OrgEvent::Ended));
        world.run_for(ms(1_000));
    })
}

fn the_session() -> (String, String) {
    finish(&mut morning_world(), MONDAY, &morning_probes())
}

/// The morning, then an alarm wake at its reminder (snoozed with A), then an alarm wake three
/// days later that finds the snoozed reminder missed.
fn the_alarm_wakes() -> (String, String) {
    let a = morning_world();
    let mut b = a
        .wake_alarm(Persistence::Synced, utc(MONDAY + 601))
        .with_field_log(
            2,
            WakeReason::Alarm,
            start("deep_sleep", MONDAY + 601, Some(MONDAY + 600), 0),
        );
    b.start();
    b.run_for(ms(1_500));
    common::short(&mut b, Button::A);
    until_asleep(&mut b);
    let (_, fired) = finish(&mut b, MONDAY + 601, &quiet_probes(Some((2_950, 31))));
    let late = MONDAY + 3 * 86_400;
    let mut c = b.wake_alarm(Persistence::Synced, utc(late)).with_field_log(
        3,
        WakeReason::Alarm,
        start("deep_sleep", late, None, 0),
    );
    c.start();
    c.run_for(ms(3_000));
    until_asleep(&mut c);
    let (_, missed) = finish(&mut c, late, &quiet_probes(Some((2_950, 31))));
    (fired, missed)
}

/// A recording made with the home network out of reach: the session's join fails.
fn the_join_that_failed() -> String {
    let mut world = unstarted_org_device(seeded_card(), MONDAY, true, false).with_field_log(
        1,
        WakeReason::PowerOn,
        start("power_on", MONDAY, None, 0),
    );
    world.start();
    world.run_for(ms(1_500));
    record(&mut world, 5);
    world.run_for(ms(60_000));
    finish(&mut world, MONDAY, &morning_probes()).1
}

/// A power-on with a saved network that is not in reach: web mode falls back to the hotspot (the
/// lines that name networks).
fn the_network_out_of_reach() -> String {
    let mut info = boot(true, true);
    info.networks = saved(&[(NET_NAME, NET_PASS)]).unwrap();
    let card = card_with(&[]);
    let mut world = World::new(info, Some(card)).with_field_log(
        1,
        WakeReason::ButtonA,
        start("deep_sleep", MONDAY, None, 0),
    );
    world.utc_at_boot = Some(utc(MONDAY));
    world.net.in_range = Vec::new();
    world.start();
    world.run_for(ms(1_500));
    chord_short(&mut world);
    world.run_for(ms(8_000));
    let mut probes = quiet_probes(None);
    probes.records = vec![Record::Hotspot {
        why: HotspotWhy::NoneFound,
        nets: 1,
        joins: vec![Join {
            index: 0,
            ms: 8_000,
            fail: HotspotWhy::NoneFound,
        }],
        up_ms: 9_900,
    }];
    finish(&mut world, MONDAY, &probes).1
}

fn lines_of<'a>(block: &'a str, kind: &str) -> Vec<&'a str> {
    let needle = format!(",k={kind},");
    block.lines().filter(|l| l.contains(&needle)).collect()
}

fn field<'a>(line: &'a str, key: &str) -> &'a str {
    let at = format!(",{key}=");
    let from = line.find(&at).unwrap_or_else(|| panic!("{key} in {line}")) + at.len();
    line[from..].split(',').next().unwrap()
}

#[test]
fn the_session_ends_in_the_fifth_format() {
    let (line, _) = the_session();
    assert!(line.ends_with(",fl=5"), "{line}");
}

#[test]
fn every_attempt_is_a_line_the_refused_one_too() {
    let (_, block) = the_session();
    let tx = lines_of(&block, "tx");
    let attempts: Vec<&str> = tx.iter().copied().filter(|l| l.contains(",m=")).collect();
    assert!(
        attempts.iter().any(|l| field(l, "cl") == "text"),
        "{attempts:?}"
    );
    let refused: Vec<_> = attempts
        .iter()
        .filter(|l| field(l, "st") == "503")
        .collect();
    assert_eq!(refused.len(), 1, "the 503 of the morning: {attempts:?}");
    assert_eq!(field(refused[0], "cl"), "transient");
    assert_eq!(field(refused[0], "rc"), "answered");
    for (i, l) in attempts.iter().enumerate() {
        assert_eq!(field(l, "n"), (i + 1).to_string(), "numbered in order");
    }
    let org = lines_of(&block, "org");
    let rounds: Vec<&str> = org.iter().copied().filter(|l| l.contains(",r=")).collect();
    assert!(!rounds.is_empty(), "{org:?}");
    assert!(rounds.iter().all(|l| field(l, "cl") == "answer"));
    assert!(
        rounds.iter().all(|l| field(l, "tx") != "na"),
        "the body's bytes"
    );
}

#[test]
fn the_queue_line_follows_a_memo_through_both_queues() {
    let (_, block) = the_session();
    let q = lines_of(&block, "q");
    let words = |memo: &str, step: &str| -> Vec<String> {
        q.iter()
            .filter(|l| field(l, "m") == memo && field(l, "s") == step)
            .map(|l| field(l, "ev").to_string())
            .collect()
    };
    assert_eq!(words("4", "tx"), ["queued", "taken", "done"]);
    assert_eq!(words("4", "org"), ["queued", "taken", "done"]);
    assert_eq!(
        words("5", "tx"),
        ["queued", "taken", "skipped", "taken", "done"],
        "the 503 sends the memo back to the queue for a second try"
    );
}

/// A memo set aside in transcription, put back by hand with `RETRY` on the device: the one `k=q ev=back`
/// line, with the sweep over it.
#[test]
fn retry_is_a_back_line_and_says_nothing_the_user_owns() {
    use nota_core::transcribe::answer::{Class, NetKind};
    use nota_core::transcribe::state::{Reason, Stored, StoredState};
    use nota_storage::transcript;
    let mut card = card_with(&[(1, common::recording_bytes(5))]);
    let reason = Reason::Transient(Class::Net(NetKind::Timeout));
    let line = Stored::new(StoredState::SetAside(reason), None, "");
    transcript::write_state(&mut card, common::id(1), &line).expect("a state line");
    let mut world = unstarted_org_device(card, MONDAY, true, true).with_field_log(
        1,
        WakeReason::PowerOn,
        start("power_on", MONDAY, None, 0),
    );
    world.start();
    world.run_for(ms(1_500));
    common::open_detail(&mut world);
    common::short(&mut world, Button::B);
    common::long(&mut world, Button::B);
    world.run_for(ms(1_000));
    let (line, block) = finish(&mut world, MONDAY, &morning_probes());
    let back: Vec<_> = lines_of(&block, "q")
        .into_iter()
        .filter(|l| field(l, "ev") == "back")
        .collect();
    assert_eq!(back.len(), 1, "{block}");
    assert_eq!((field(back[0], "s"), field(back[0], "m")), ("tx", "1"));
    for needle in NEVER {
        assert!(
            !block.contains(needle) && !line.contains(needle),
            "{needle}"
        );
    }
}

#[test]
fn a_thread_that_ends_under_no_order_is_a_line() {
    let (_, block) = the_session();
    let ended: Vec<_> = lines_of(&block, "org")
        .into_iter()
        .filter(|l| l.contains(",cl=ended,"))
        .collect();
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!(field(ended[0], "m"), "na");
}

#[test]
fn the_alarm_is_planned_in_the_morning_and_fired_at_its_wake() {
    let (_, block) = the_session();
    let planned: Vec<_> = lines_of(&block, "alm")
        .into_iter()
        .filter(|l| field(l, "ev") == "planned")
        .collect();
    assert!(planned.len() >= 2, "{planned:?}");
    assert!(planned.iter().all(|l| field(l, "for") == "1759741800"));
    assert_eq!(field(planned[0], "at"), MONDAY.to_string(), "{planned:?}");
    let (fired, _) = the_alarm_wakes();
    let fired = lines_of(&fired, "alm")
        .into_iter()
        .filter(|l| field(l, "ev") == "fired")
        .collect::<Vec<_>>();
    assert_eq!(fired.len(), 1, "{fired:?}");
    assert_eq!(field(fired[0], "for"), "1759741800");
    let at: i64 = field(fired[0], "at").parse().unwrap();
    assert!((MONDAY + 601..MONDAY + 610).contains(&at), "{fired:?}");
}

#[test]
fn a_reminder_found_late_is_a_missed_line() {
    let (_, missed) = the_alarm_wakes();
    let lines: Vec<_> = lines_of(&missed, "alm")
        .into_iter()
        .filter(|l| field(l, "ev") == "missed")
        .collect();
    assert_eq!(lines.len(), 1, "{missed}");
    let plan: i64 = field(lines[0], "for").parse().unwrap();
    assert!(
        plan > MONDAY + 600 && plan < MONDAY + 3 * 86_400,
        "{lines:?}"
    );
    assert!(!missed.contains("k=alm,ev=fired"), "no tone for a late one");
}

#[test]
fn a_trigger_that_stays_offline_says_why() {
    let (_, block) = the_session();
    let off = lines_of(&block, "off");
    assert!(
        off.iter().any(|l| field(l, "why") == "nothing"),
        "the wake with an empty queue: {off:?}"
    );
    let failed = the_join_that_failed();
    let off = lines_of(&failed, "off");
    assert!(
        off.iter().any(|l| field(l, "why") == "join"),
        "the join that failed: {off:?}\n{failed}"
    );
}

#[test]
fn each_item_leaves_a_date_line_and_each_attempt_its_hint_counts() {
    let (_, block) = the_session();
    let date = lines_of(&block, "date");
    assert_eq!(date.len(), 1, "{date:?}");
    assert_eq!(
        (
            field(date[0], "m"),
            field(date[0], "kind"),
            field(date[0], "off")
        ),
        ("4", "rel", "1")
    );
    let attempts: Vec<_> = lines_of(&block, "tx")
        .into_iter()
        .filter(|l| l.contains(",m="))
        .collect();
    assert!(!attempts.is_empty());
    for l in attempts {
        assert_eq!(
            (
                field(l, "hp"),
                field(l, "hv"),
                field(l, "hj"),
                field(l, "ha")
            ),
            ("2", "0", "0", "0"),
            "{l}"
        );
    }
}

/// A project with an alias on the card: every attempt line counts the project and the alias, and
/// neither word is in the log.
#[test]
fn a_projects_alias_is_counted_in_the_attempt_line_and_never_named() {
    const PROJECT: &str = "Harborlight";
    const ALIAS: &str = "Lantern desk";
    let card = seeded_card_with(vec![project_with_aliases_op(2, PROJECT, &[ALIAS])]);
    let mut world = run_morning_on(card, |_| {});
    let (line, block) = finish(&mut world, MONDAY, &morning_probes());
    let attempts: Vec<_> = lines_of(&block, "tx")
        .into_iter()
        .filter(|l| l.contains(",m="))
        .collect();
    assert!(!attempts.is_empty(), "{block}");
    for l in attempts {
        assert_eq!(
            (
                field(l, "hp"),
                field(l, "hv"),
                field(l, "hj"),
                field(l, "ha")
            ),
            ("2", "0", "1", "1"),
            "{l}"
        );
    }
    for needle in NEVER.iter().chain(&[PROJECT, ALIAS, "Harbor", "Lantern"]) {
        assert!(
            !block.contains(needle) && !line.contains(needle),
            "{needle}"
        );
    }
}

/// A recording at 00:10 whose task is due "tomorrow": the date line says the word, where the day
/// landed (today, off 0), that the small hours moved it and that a question was raised for it
/// (`q=1`).
#[test]
fn a_memo_in_the_small_hours_says_that_its_date_moved() {
    let mut world = unstarted_org_device(seeded_card(), FRIDAY_EARLY, true, true).with_field_log(
        1,
        WakeReason::PowerOn,
        start("power_on", FRIDAY_EARLY, None, 0),
    );
    world.start();
    world.run_for(ms(1_500));
    said(&mut world, 4, SPOKEN);
    let mut memo = draft::round1(TITLE);
    memo.tasks = vec![task_on(TITLE, "2025-10-11", None, DateOrigin::Tomorrow)];
    world.model.script(id(4), 1, [memo]);
    record(&mut world, 5);
    world.run_for(ms(60_000));
    let (line, block) = finish(&mut world, FRIDAY_EARLY, &morning_probes());
    let date = lines_of(&block, "date");
    assert_eq!(date.len(), 1, "{date:?}");
    assert_eq!(
        (
            field(date[0], "kind"),
            field(date[0], "off"),
            field(date[0], "sh"),
            field(date[0], "q")
        ),
        ("tomorrow", "0", "1", "1"),
        "{}",
        date[0]
    );
    for needle in NEVER {
        assert!(
            !block.contains(needle) && !line.contains(needle),
            "{needle}"
        );
    }
}

#[test]
fn the_sweep_finds_what_the_build_may_log_and_nothing_else() {
    let (line, block) = the_session();
    let (fired, missed) = the_alarm_wakes();
    let failed = the_join_that_failed();
    let hotspot = the_network_out_of_reach();
    let all = [&block, &fired, &missed, &failed, &hotspot];
    for kind in ["tx", "org", "q", "alm", "off", "date"] {
        assert!(
            !lines_of(&block, kind).is_empty(),
            "no {kind} line to sweep"
        );
    }
    assert!(hotspot.contains(",k=hot,"), "no hotspot line to sweep");
    for needle in NEVER {
        for events in all {
            assert!(!events.contains(needle), "{needle} in the events");
        }
        assert!(!line.contains(needle), "{needle} in the session line");
    }
    for needle in CONTENT {
        assert!(!line.contains(needle), "{needle} in the session line");
        // without the switch no line holds a title or a message; with it, the ones below
        #[cfg(not(feature = "fieldlog-content"))]
        for events in all {
            assert!(!events.contains(needle), "{needle} in the events");
        }
    }
    #[cfg(not(feature = "fieldlog-content"))]
    for events in all {
        assert!(
            !events.contains("ttl=") && !events.contains("err="),
            "{events}"
        );
    }
    for events in all {
        assert!(events.is_ascii());
        assert!(
            events.lines().all(|l| l.len() < 3_000),
            "a line is too long"
        );
    }
}

#[test]
fn a_long_session_hands_its_lines_to_the_card_while_awake() {
    const FLD: &str = nota_core::card_path!("LOG/FLD_0001.LOG");
    let mut world = run_morning_with(|world| {
        let now = world.now();
        let notes: Vec<Note> = (5_001..=5_300)
            .map(|memo| Note::Queue {
                step: Step::Tx,
                memo,
                ev: QueueEv::Queued,
            })
            .collect();
        world
            .field
            .as_mut()
            .expect("a field log")
            .notes(now, &notes);
        world.run_for(ms(1_000));
    });
    let on_card = String::from_utf8(world.card().contents(FLD).expect("a flushed file")).unwrap();
    assert!(on_card.lines().all(|l| l.starts_with("E,")), "lines only");
    let handed = lines_of(&on_card, "q").len();
    assert!(
        handed >= 256,
        "{handed} lines went to the card before the end"
    );
    let (line, block) = finish(&mut world, MONDAY, &morning_probes());
    let mine = |text: &str| {
        lines_of(text, "q")
            .iter()
            .filter(|l| {
                field(l, "m")
                    .parse::<u32>()
                    .is_ok_and(|m| (5_001..=5_300).contains(&m))
            })
            .count()
    };
    assert_eq!(
        mine(&on_card) + mine(&block),
        300,
        "nothing lost, nothing twice"
    );
    assert!(line.contains(",flush=1,"), "{line}");
    assert!(!line.contains(",drop="), "{line}");
}

/// The folder of the day's files: with the content switch the lines carry titles and messages, so
/// that day is a second set.
fn fixtures() -> std::path::PathBuf {
    let dir = if cfg!(feature = "fieldlog-content") {
        "day5content"
    } else {
        "day5"
    };
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/fieldlog/tests")
        .join(dir)
}

/// The line of a timer wake as the board writes it (`standby_wake`): the old fields, then
/// `rst unexp fl`, the keys of `standby_keys`, `build` and `fc`.
fn timer_line(
    boot: u32,
    at: i64,
    mv: u16,
    drift_ms: Option<i64>,
    alarm: Option<i64>,
    next: Option<i64>,
) -> String {
    let secs = |s: i64| UnixSecs::new(s);
    let facts = StandbyFacts {
        drift_ms,
        alarm: alarm.map(secs),
        next: next.map(secs),
        utc: Some(secs(at)),
    };
    let mut line = Line::standby(boot, Some(secs(at)), 140, Some(mv));
    let mut pairs = vec![
        ("rst".to_string(), "deep_sleep".to_string()),
        ("unexp".to_string(), "0".to_string()),
        ("fl".to_string(), "5".to_string()),
    ];
    pairs.extend(standby_keys(&facts));
    pairs.push(("build".to_string(), "day5".to_string()));
    pairs.push((
        "fc".to_string(),
        u8::from(cfg!(feature = "fieldlog-content")).to_string(),
    ));
    line.field = Some(Tail(pairs));
    line.to_string()
}

/// A session that queues three hundred memos for the transcription: its lines pass the flush
/// limit, so the world's card holds the first of them before the session ends.
fn the_flushed_session(boot: u32, at: i64) -> (String, String, String) {
    const FLD: &str = nota_core::card_path!("LOG/FLD_0001.LOG");
    let mut world = unstarted_org_device(seeded_card(), at, false, false).with_field_log(
        boot,
        WakeReason::ButtonA,
        start("deep_sleep", at, None, 0),
    );
    world.start();
    world.run_for(ms(1_500));
    let now = world.now();
    let notes: Vec<Note> = (5_001..=5_300)
        .map(|memo| Note::Queue {
            step: Step::Tx,
            memo,
            ev: QueueEv::Queued,
        })
        .collect();
    world
        .field
        .as_mut()
        .expect("a field log")
        .notes(now, &notes);
    common::short(&mut world, Button::B);
    world.run_for(ms(1_000));
    let flushed = String::from_utf8(world.card().contents(FLD).expect("a flushed block")).unwrap();
    until_asleep(&mut world);
    let (line, block) = finish(&mut world, at, &quiet_probes(Some((2_950, 31))));
    (line, flushed, block)
}

fn put(card: &mut MemVfs, line: &str, flushed: &str, block: &str) {
    assert_eq!(
        append_session_line(card, line, None).unwrap(),
        Kept::Written
    );
    if !flushed.is_empty() {
        assert_eq!(append_events(card, flushed, None).unwrap(), Kept::Written);
    }
    assert_eq!(append_events(card, block, None).unwrap(), Kept::Written);
}

/// The day: the morning (boot 1), the reminder's alarm wake (2), twelve timer wakes through the
/// afternoon and night (3 to 14, the clock off by more than a second from the eighth, a
/// reminder uncovered at the sixth), the next morning's wake that finds the snoozed reminder
/// missed (15), a recording whose join fails (16) and a session whose lines were flushed to
/// the card before its end (17). The files they leave on a card: `TELEM.TXT` and `FLD_0001.LOG`.
fn the_day() -> MemVfs {
    let mut card = MemVfs::new();
    let mut a = morning_world();
    let (line, block) = finish(&mut a, MONDAY, &morning_probes());
    put(&mut card, &line, "", &block);
    let mut b = a
        .wake_alarm(Persistence::Synced, utc(MONDAY + 601))
        .with_field_log(
            2,
            WakeReason::Alarm,
            start("deep_sleep", MONDAY + 601, Some(MONDAY + 600), 0),
        );
    b.start();
    b.run_for(ms(1_500));
    common::short(&mut b, Button::A);
    until_asleep(&mut b);
    let (line, block) = finish(&mut b, MONDAY + 601, &quiet_probes(Some((2_950, 31))));
    put(&mut card, &line, "", &block);
    let drift = [
        None,
        Some(420),
        Some(380),
        Some(-310),
        Some(450),
        Some(400),
        Some(2_150),
        Some(2_120),
        Some(2_190),
        Some(2_160),
        Some(2_210),
        Some(2_230),
    ];
    for (i, drift_ms) in drift.into_iter().enumerate() {
        let at = MONDAY + 700 + 7_200 * (i as i64 + 1);
        let mv = 3_990 - 4 * i as u16;
        let next = (i == 3).then_some(at - 600);
        let alarm = (i < 3).then_some(MONDAY + 1_800);
        let timer = timer_line(3 + i as u32, at, mv, drift_ms, alarm, next);
        assert_eq!(
            append_session_line(&mut card, &timer, None).unwrap(),
            Kept::Written
        );
    }
    let late = MONDAY + 26 * 3_600;
    let mut c = b.wake_alarm(Persistence::Synced, utc(late)).with_field_log(
        15,
        WakeReason::Alarm,
        start("deep_sleep", late, None, 0),
    );
    c.start();
    c.run_for(ms(3_000));
    until_asleep(&mut c);
    let (line, block) = finish(&mut c, late, &quiet_probes(Some((2_950, 31))));
    put(&mut card, &line, "", &block);
    let tried = late + 3_600;
    let mut d = unstarted_org_device(seeded_card(), tried, true, false).with_field_log(
        16,
        WakeReason::ButtonA,
        start("deep_sleep", tried, None, 0),
    );
    d.start();
    d.run_for(ms(1_500));
    record(&mut d, 5);
    d.run_for(ms(60_000));
    let (line, block) = finish(&mut d, tried, &morning_probes());
    put(&mut card, &line, "", &block);
    let (line, flushed, block) = the_flushed_session(17, tried + 3_600);
    put(&mut card, &line, &flushed, &block);
    card
}

#[test]
fn the_files_are_the_analysers_fixtures() {
    let card = the_day();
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

/// With the switch: the title is on the organiser's lines and the message on the wire lines,
/// and in no other kind of line.
#[cfg(feature = "fieldlog-content")]
#[test]
fn with_the_switch_only_the_title_and_the_message_are_added() {
    let (_, block) = the_session();
    for (key, text) in [("ttl", TITLE), ("err", ERROR_TEXT)] {
        let with: Vec<&str> = block
            .lines()
            .filter(|l| l.contains(&format!(",{key}=\"")))
            .collect();
        assert!(!with.is_empty(), "no {key} in\n{block}");
        assert!(
            with.iter()
                .any(|l| l.contains(&format!("{key}=\"{text}\""))),
            "{with:?}"
        );
        assert!(
            with.iter()
                .all(|l| l.contains(",k=tx,") || l.contains(",k=org,")),
            "{with:?}"
        );
    }
    let ttl = lines_of(&block, "org")
        .into_iter()
        .any(|l| l.contains(&format!("ttl=\"{TITLE}\"")));
    assert!(ttl, "round 1's title on an org attempt line");
    assert!(!block.contains(SUMMARY));
}
