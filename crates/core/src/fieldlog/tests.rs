// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the field log collector, field by field, and the golden of a full line.

use super::*;
use crate::agenda::journal::{ItemRow, Op, ReminderStateRow};
use crate::app::{AudioCmd, AudioEvent, DisplayEvent, StoreEvent};
use crate::recording::{CaptureEnd, RecordingId};
use crate::settings::Ssid;
use crate::telemetry::Session;
use crate::view::{ToastKind, ToastView};

#[cfg(feature = "fieldlog")]
mod v4;
#[cfg(feature = "fieldlog")]
mod v5;
#[cfg(feature = "fieldlog-content")]
mod v5_content;

fn at(ms: u64) -> Millis {
    Millis::new(ms)
}

fn start() -> StartInfo {
    StartInfo {
        rst: "deep_sleep",
        restarts: 0,
        alarm_plan: None,
        utc: Some(UnixSecs::new(1_792_000_000)),
        heap_free: Some(150_000),
        crash: Vec::new(),
    }
}

fn session(wake: WakeReason, start: StartInfo) -> Session {
    let mut session = Session::with_field(4, wake, start);
    if let Some(field) = session.field_mut() {
        field.set_base(95);
    }
    session
}

fn press(button: Button, level: Level) -> Event {
    Event::Level(button, level)
}

fn done() -> Event {
    Event::Display(DisplayEvent::Done)
}

fn finish(s: &mut Session, probes: &Probes) -> crate::telemetry::Finished {
    s.finish(
        at(30_000),
        Some(UnixSecs::new(1_792_000_030)),
        30_095,
        Some(3_950),
        Some(90),
        probes,
    )
}

fn tail_of(s: &mut Session, probes: &Probes) -> (crate::fieldlog::tail::Tail, String) {
    let finished = finish(s, probes);
    (
        finished.line.field.expect("a field log"),
        finished.block.expect("a block"),
    )
}

#[test]
fn a_release_is_timed_from_the_event_to_the_picture() {
    let mut s = session(WakeReason::ButtonA, start());
    s.event(at(1_000), &press(Button::A, Level::Pressed));
    s.event(at(1_100), &press(Button::A, Level::Released));
    s.effect(at(1_100), &Effect::Render);
    s.event(at(1_700), &done());
    s.event(at(5_000), &press(Button::B, Level::Released));
    s.effect(at(5_000), &Effect::Render);
    s.event(at(6_200), &done());
    let (tail, _) = tail_of(&mut s, &Probes::default());
    assert_eq!(tail.get("g_rel_a"), Some("1/600/600"));
    assert_eq!(tail.get("g_rel_b"), Some("1/1200/1200"));
    assert_eq!(tail.get("g_hold"), Some("0/na/na"));
}

#[test]
fn a_press_that_draws_nothing_is_forgotten_before_the_next_picture() {
    let mut s = session(WakeReason::ButtonA, start());
    s.event(at(1_000), &press(Button::A, Level::Released));
    s.event(at(9_000), &done());
    let (tail, _) = tail_of(&mut s, &Probes::default());
    assert_eq!(tail.get("g_rel_a"), Some("0/na/na"));
}

#[test]
fn a_tick_while_a_button_is_down_is_a_hold() {
    let mut s = session(WakeReason::ButtonA, start());
    s.event(at(1_000), &press(Button::B, Level::Pressed));
    s.event(at(1_800), &Event::Tick);
    s.effect(at(1_800), &Effect::Render);
    s.event(at(2_300), &done());
    s.event(at(2_400), &press(Button::B, Level::Released));
    s.event(at(2_500), &Event::Tick);
    let (tail, _) = tail_of(&mut s, &Probes::default());
    assert_eq!(tail.get("g_hold"), Some("1/500/500"));
}

#[test]
fn the_start_of_a_capture_is_timed_from_the_press_that_asked() {
    let mut s = session(WakeReason::ButtonA, start());
    s.event(at(1_000), &press(Button::A, Level::Released));
    s.effect(
        at(1_000),
        &Effect::Audio(AudioCmd::StartCapture {
            id: RecordingId::FIRST,
        }),
    );
    s.event(at(1_450), &Event::Audio(AudioEvent::CaptureStarted));
    s.event(at(9_000), &Event::Audio(AudioEvent::CaptureStarted));
    let (tail, _) = tail_of(&mut s, &Probes::default());
    assert_eq!(tail.get("rec_lat"), Some("1/450/450"));
}

#[test]
fn the_agenda_load_is_timed_between_the_ask_and_the_answer() {
    let mut s = session(WakeReason::ButtonA, start());
    s.effect(
        at(2_000),
        &Effect::Store(StoreCmd::Agenda(AgendaStore::Load)),
    );
    let loaded = StoreEvent::AgendaLoaded {
        agenda: crate::app::LoadedAgenda::new(crate::agenda::model::Agenda::new()),
        seq: 0,
        journal_len: 0,
    };
    s.event(at(11_500), &Event::Store(loaded));
    let (tail, _) = tail_of(&mut s, &Probes::default());
    assert_eq!(tail.get("ag_ms"), Some("9500"));
}

#[test]
fn the_sleep_request_gives_the_reason_the_wait_and_the_alarm() {
    let mut s = session(WakeReason::ButtonA, start());
    s.event(at(100), &Event::SleepRefused);
    s.sleep(
        at(29_000),
        SleepReason::Idle,
        Some(UnixSecs::new(1_792_086_400)),
    );
    let (tail, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(tail.get("end"), Some("idle"));
    assert_eq!(tail.get("sw_ms"), Some("1000"));
    assert_eq!(tail.get("refused"), Some("1"));
    assert_eq!(tail.get("alarm_next"), Some("1792086400"));
    assert!(block.contains("k=refuse,n=1"), "{block}");
    let mut quiet = session(WakeReason::ButtonA, start());
    let (tail, _) = tail_of(&mut quiet, &Probes::default());
    assert_eq!(
        (tail.get("end"), tail.get("alarm_next")),
        (Some("none"), Some("na"))
    );
}

#[test]
fn an_alarm_wake_is_compared_with_the_alarm_that_was_armed() {
    let plan = UnixSecs::new(1_792_000_000 - 4);
    let mut on_time = session(
        WakeReason::Alarm,
        StartInfo {
            alarm_plan: Some(plan),
            ..start()
        },
    );
    let (tail, _) = tail_of(&mut on_time, &Probes::default());
    assert_eq!(
        (tail.get("alarm_off_s"), tail.get("unexp")),
        (Some("4"), Some("0"))
    );
    let late = StartInfo {
        alarm_plan: Some(UnixSecs::new(1_792_000_000 - 900)),
        ..start()
    };
    let (tail, _) = tail_of(&mut session(WakeReason::Alarm, late), &Probes::default());
    assert_eq!(
        (tail.get("alarm_off_s"), tail.get("unexp")),
        (Some("900"), Some("1"))
    );
    let (tail, _) = tail_of(&mut session(WakeReason::Alarm, start()), &Probes::default());
    assert_eq!(
        (tail.get("alarm_off_s"), tail.get("unexp")),
        (Some("na"), Some("1"))
    );
    let (tail, _) = tail_of(
        &mut session(WakeReason::ButtonA, start()),
        &Probes::default(),
    );
    assert_eq!(
        (tail.get("alarm_off_s"), tail.get("unexp")),
        (Some("na"), Some("0"))
    );
}

#[test]
fn a_battery_point_follows_a_recording_and_the_lowest_voltage_is_kept() {
    let mut s = session(WakeReason::ButtonA, start());
    s.battery_at(at(500), &[2_000; 21], false);
    s.event(
        at(20_000),
        &Event::Audio(AudioEvent::CaptureFinished {
            id: RecordingId::FIRST,
            samples: 160_000,
            end: CaptureEnd::User,
            kept: true,
        }),
    );
    s.battery_at(at(20_100), &[1_950; 21], false);
    s.battery_at(at(20_200), &[1_960; 21], false);
    let (tail, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(tail.get("vmin"), Some("3900"));
    assert_eq!(tail.get("pct"), Some("90"));
    assert_eq!(tail.get("rec_n"), Some("1"));
    assert_eq!(block.matches("k=bat").count(), 1, "{block}");
    assert!(block.contains("up=20195,k=bat,what=rec,mv=3900"), "{block}");
}

#[test]
fn the_first_rest_reading_of_a_session_is_marked_and_no_other_is() {
    let mut s = session(WakeReason::ButtonA, start());
    s.battery_at(at(500), &[1_990; 21], false);
    s.battery_at(at(2_600), &[2_003; 21], true);
    s.battery_at(at(5_000), &[2_001; 21], true);
    s.battery_at(at(6_000), &[2_002; 21], false);
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(block.matches("k=bat").count(), 1, "{block}");
    assert!(block.contains("up=2695,k=bat,what=rest,mv=4006"), "{block}");
}

#[test]
fn a_rest_reading_after_a_recording_keeps_the_points_name() {
    let mut s = session(WakeReason::ButtonA, start());
    s.event(
        at(20_000),
        &Event::Audio(AudioEvent::CaptureFinished {
            id: RecordingId::FIRST,
            samples: 160_000,
            end: CaptureEnd::User,
            kept: true,
        }),
    );
    s.battery_at(at(22_100), &[2_000; 21], true);
    s.battery_at(at(24_100), &[2_000; 21], true);
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(block.matches("k=bat").count(), 2, "{block}");
    assert!(block.contains("k=bat,what=rec,mv=4000"), "{block}");
    assert!(block.contains("k=bat,what=rest,mv=4000"), "{block}");
}

fn reminder_view() -> ViewModel {
    ViewModel::Reminder(crate::view::ReminderView {
        event: false,
        title: "Buy milk".to_string(),
        at: None,
        date: None,
        minute: None,
        place: None,
        position: (1, 1),
        chrome: crate::view::Chrome {
            battery: crate::BatteryReading::none(),
            web: None,
            rail: crate::Rail::Expanded,
            glyph: crate::transcribe::session::Glyph::ABSENT,
        },
    })
}

fn reminder_record(state: ReminderStateRow) -> Box<crate::agenda::journal::Record> {
    Box::new(crate::agenda::journal::Record {
        seq: 1,
        at: 0,
        src: Some(crate::agenda::journal::Src::Device),
        cmd: None,
        op: Op::Reminder {
            item: ItemRow::Task(1),
            index: 0,
            state,
        },
    })
}

#[test]
fn a_reminder_alert_is_timed_to_the_first_press_and_counted_by_its_outcome() {
    let mut s = session(
        WakeReason::Alarm,
        StartInfo {
            alarm_plan: Some(UnixSecs::new(1_792_000_000)),
            ..start()
        },
    );
    let alert = reminder_view();
    s.shown(at(1_500), &alert);
    s.shown(at(1_600), &alert);
    s.event(at(4_000), &press(Button::A, Level::Pressed));
    s.event(at(4_100), &press(Button::A, Level::Released));
    s.effect(
        at(4_100),
        &Effect::Store(StoreCmd::Agenda(AgendaStore::Append(reminder_record(
            ReminderStateRow::Snoozed(9),
        )))),
    );
    s.effect(
        at(4_200),
        &Effect::Store(StoreCmd::Agenda(AgendaStore::Append(reminder_record(
            ReminderStateRow::Dismissed,
        )))),
    );
    let (tail, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(tail.get("alerts"), Some("1"));
    assert_eq!(tail.get("alert_later"), Some("1"));
    assert_eq!(tail.get("alert_dismissed"), Some("0"));
    assert_eq!(tail.get("alert_none"), Some("0"));
    assert!(
        block.contains("k=alert,outcome=later,press_ms=2500"),
        "{block}"
    );
}

#[test]
fn an_alert_that_nobody_answered_is_counted_as_none() {
    let mut s = session(WakeReason::Alarm, start());
    s.shown(at(1_500), &reminder_view());
    let (tail, _) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        (tail.get("alerts"), tail.get("alert_none")),
        (Some("1"), Some("1"))
    );
}

#[test]
fn screens_toasts_and_dialogs_are_counted_by_name_not_by_what_they_hold() {
    use crate::view::{DialogView, Subject};
    let mut s = session(WakeReason::ButtonA, start());
    let home = ViewModel::Unsupported;
    s.shown(at(10), &home);
    s.shown(at(20), &home);
    let toast = ViewModel::Toast {
        under: Box::new(ViewModel::Unsupported),
        toast: ToastView {
            kind: ToastKind::SetupJoinFailed(Ssid::parse("SecretNet").unwrap()),
            countdown: None,
        },
    };
    s.shown(at(30), &toast);
    s.shown(at(40), &toast);
    s.shown(at(50), &home);
    let dialog = ViewModel::Dialog(DialogView {
        kind: crate::nav::DialogKind::Delete,
        subject: Subject {
            id: RecordingId::FIRST,
            recorded_at: None,
            tz: crate::tz::UTC,
        },
        length_secs: 5,
        item: Some("Buy milk".to_string()),
        under: Box::new(home),
    });
    s.shown(at(60), &dialog);
    let (tail, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(tail.get("scr_Unsupported"), Some("2"));
    assert_eq!(tail.get("scr_Toast/Unsupported"), Some("1"));
    assert_eq!(tail.get("toast_setup_join_failed"), Some("1"));
    assert_eq!(tail.get("dlg_delete"), Some("1"));
    let all = format!("{}{block}", tail);
    assert!(!all.contains("SecretNet") && !all.contains("Buy milk"));
}

fn probes() -> Probes {
    let mut heap = HeapSteps::default();
    heap.record(
        9_000,
        HeapAt::SessionJoin,
        HeapReading {
            free: 90_000,
            largest: 60_000,
            min: 80_000,
        },
        None,
        Live::Web.bit(),
    );
    heap.record(
        14_000,
        HeapAt::TxBegin,
        HeapReading {
            free: 50_000,
            largest: 30_000,
            min: 39_000,
        },
        None,
        Live::Web.bit() | Live::Tx.bit() | Live::Tls.bit(),
    );
    Probes {
        memory: MemoryProbe {
            heap_free: Some(120_000),
            heap_min: Some(39_000),
            psram_free: Some(7_000_000),
        },
        stacks: vec![
            (Thread::App, 2_100),
            (Thread::Store, 300),
            (Thread::App, 1_900),
            (Thread::Ui, 4_000),
        ],
        frames: vec![FrameStat {
            name: "Home".to_string(),
            n: 3,
            render_max_us: 52_000,
            render_sum_us: 90_000,
            first_render_us: 52_000,
            later_max_us: 21_000,
            present_max_ms: 610,
            present_sum_ms: 1_700,
            full: 1,
            partial: 2,
        }],
        audio: AudioProbe {
            captures: 1,
            overruns: 0,
            pool_low: Some(5),
            write_max_ms: 44,
            stall: [100, 20, 3, 1, 0, 0],
            plays: 1,
            underruns: 2,
        },
        card: CardProbe {
            mounts: 1,
            mount_ms_max: 41,
            mount_fail: 0,
            read_err: 0,
            write_err: 1,
            other_err: 0,
            wrote_b: 5_120_000,
            free_mib: Some(7_100),
        },
        agenda: AgendaProbe {
            load_ms: Some(80),
            snapshot_b: Some(2_000),
            journal_b: Some(900),
        },
        slow: Some(("agenda_load", 80)),
        records: vec![
            Record::Radio {
                reason: "sync",
                join_ms: Some(2_900),
                rssi: Some(-61),
                tries: 1,
                on_s: 24,
                fail: "ok",
                up_ms: 9_000,
            },
            Record::ClockSync {
                offset_ms: Some(-1_250),
                up_ms: 9_100,
            },
            Record::Tx {
                bytes: 265_000,
                ms: 4_100,
                class: "ok",
                #[cfg(feature = "fieldlog-content")]
                err: None,
                up_ms: 14_000,
            },
            Record::Tx {
                bytes: 100,
                ms: 900,
                class: "transient",
                #[cfg(feature = "fieldlog-content")]
                err: Some("Slow down, please".to_string()),
                up_ms: 15_000,
            },
            Record::Org {
                round: 1,
                ms: 4_500,
                class: "ok",
                tokens_in: 800,
                tokens_out: 120,
                #[cfg(feature = "fieldlog-content")]
                err: None,
                up_ms: 20_000,
            },
        ],
        records_dropped: Default::default(),
        warns: vec![Warn {
            target: "firmware::store",
            error: false,
            up_ms: 12_000,
            msg: "card slow, 300 ms".to_string(),
        }],
        warns_dropped: 2,
        prev_write: Some((412, 38)),
        lost: 0,
        stages: vec![
            (Stage::Main, 95),
            (Stage::Gate, 140),
            (Stage::Card, 410),
            (Stage::Scene, 900),
            (Stage::Handed, 1_020),
            (Stage::Done, 2_110),
        ],
        first_frame: Some(FirstFrame {
            render_us: 52_000,
            present_ms: 1_090,
            wave_ms: 900,
        }),
        heap,
        #[cfg(feature = "fieldlog")]
        pm: None,
        #[cfg(feature = "fieldlog")]
        hw: Default::default(),
    }
}

#[test]
fn the_threads_numbers_become_fields_and_threshold_lines() {
    let mut s = session(WakeReason::ButtonA, start());
    let (tail, block) = tail_of(&mut s, &probes());
    assert_eq!(tail.get("heap0"), Some("150000"));
    assert_eq!(tail.get("heap1"), Some("120000"));
    assert_eq!(tail.get("heapmin"), Some("39000"));
    assert_eq!(tail.get("psram1"), Some("7000000"));
    assert_eq!(tail.get("stk_app"), Some("1900"));
    assert_eq!(tail.get("stk_store"), Some("300"));
    assert_eq!(tail.get("stk_net"), None);
    assert_eq!(tail.get("v_Home"), Some("3/52000/90000/610/1700/1/2"));
    assert_eq!(tail.get("slow"), Some("agenda_load:80"));
    assert_eq!(tail.get("stall"), Some("100/20/3/1/0/0"));
    assert_eq!(tail.get("wr_err"), Some("1"));
    assert_eq!(tail.get("radio_n"), Some("1"));
    assert_eq!(tail.get("radio_s"), Some("24"));
    assert_eq!(tail.get("tx_n"), Some("2"));
    assert_eq!(tail.get("tx_fail"), Some("1"));
    assert_eq!(
        (tail.get("org_n"), tail.get("tok_in"), tail.get("tok_out")),
        (Some("1"), Some("800"), Some("120"))
    );
    assert_eq!(
        (tail.get("warn_n"), tail.get("warn_drop")),
        (Some("1"), Some("2"))
    );
    assert_eq!(
        (tail.get("fl_b"), tail.get("fl_ms")),
        (Some("412"), Some("38"))
    );
    assert!(
        block.contains("k=thr,what=render,name=Home,v=21000,limit=20000"),
        "{block}"
    );
    assert!(
        !block.contains("v=52000"),
        "a Home first frame under 65 ms: {block}"
    );
    assert!(
        block.contains("k=thr,what=heap,name=internal,v=39000,limit=40960"),
        "{block}"
    );
    assert!(
        block.contains("k=thr,what=stack,name=store,v=300,limit=512"),
        "{block}"
    );
    assert!(
        block.contains("up=9000,k=radio,reason=sync,join_ms=2900,rssi=-61,tries=1,on_s=24,fail=ok"),
        "{block}"
    );
    assert!(block.contains("k=sync,off_ms=-1250"), "{block}");
    assert!(
        block.contains("k=tx,bytes=265000,ms=4100,class=ok"),
        "{block}"
    );
    assert!(
        block.contains("k=org,round=1,ms=4500,class=ok,ti=800,to=120"),
        "{block}"
    );
    assert!(
        block.contains("k=warn,lvl=w,t=firmware::store,m=card slow; 300 ms"),
        "{block}"
    );
}

fn view(name: &str, n: u32, first_us: u32, later_max_us: u32) -> FrameStat {
    FrameStat {
        name: name.to_string(),
        n,
        render_max_us: first_us.max(later_max_us),
        render_sum_us: u64::from(first_us) + u64::from(later_max_us),
        first_render_us: first_us,
        later_max_us,
        ..FrameStat::default()
    }
}

fn render_lines(frames: Vec<FrameStat>) -> Vec<String> {
    let mut s = session(WakeReason::ButtonA, start());
    let mut p = probes();
    p.frames = frames;
    let (_, block) = tail_of(&mut s, &p);
    block
        .lines()
        .filter(|l| l.contains("k=thr,what=render"))
        .map(|l| l.split("k=thr,").last().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn the_first_frame_of_home_has_65_ms_and_every_other_frame_has_20() {
    // Home drawn first in the session is the first frame of a start.
    assert!(render_lines(vec![view("Home", 3, 58_000, 12_000)]).is_empty());
    assert_eq!(
        render_lines(vec![view("Home", 3, 70_000, 12_000)]),
        ["what=render,name=Home,v=70000,limit=65000"]
    );
    assert_eq!(
        render_lines(vec![view("Home", 3, 58_000, 25_000)]),
        ["what=render,name=Home,v=25000,limit=20000"]
    );
    assert_eq!(
        render_lines(vec![view("Home", 3, 70_000, 25_000)]),
        [
            "what=render,name=Home,v=70000,limit=65000",
            "what=render,name=Home,v=25000,limit=20000"
        ]
    );
}

#[test]
fn a_home_that_came_after_another_screen_or_another_screens_first_frame_keeps_20_ms() {
    assert_eq!(
        render_lines(vec![view("Reminder", 2, 124_000, 4_000)]),
        ["what=render,name=Reminder,v=124000,limit=20000"]
    );
    assert_eq!(
        render_lines(vec![
            view("Recording", 4, 9_000, 9_000),
            view("Home", 2, 40_000, 5_000)
        ]),
        ["what=render,name=Home,v=40000,limit=20000"]
    );
    assert!(render_lines(vec![view("Home", 1, 65_000, 0)]).is_empty());
    assert_eq!(
        render_lines(vec![view("Home", 1, 65_001, 0)]),
        ["what=render,name=Home,v=65001,limit=65000"]
    );
}

#[test]
fn the_first_frame_of_a_view_is_apart_from_the_later_ones() {
    let mut s = session(WakeReason::ButtonA, start());
    let (tail, _) = tail_of(&mut s, &probes());
    assert_eq!(tail.get("vf_Home"), Some("52000"));
    assert_eq!(tail.get("hp_n"), Some("2"));
    let keys: Vec<&str> = tail.0.iter().map(|(k, _)| k.as_str()).collect();
    let v = keys.iter().position(|k| *k == "v_Home");
    assert_eq!(keys.iter().position(|k| *k == "vf_Home"), v.map(|v| v + 1));
}

#[test]
fn the_block_has_the_wake_stages_then_the_heap_steps() {
    let mut s = session(WakeReason::ButtonA, start());
    let (_, block) = tail_of(&mut s, &probes());
    let wake = block
        .lines()
        .find(|l| l.contains("k=wake"))
        .expect("a wake line");
    assert_eq!(
        wake,
        "E,boot=4,up=30095,k=wake,main=95,gate=140,nvs=na,bootrun=na,card=410,list=na,agenda=na,\
         ui=na,prepared=na,scene=900,handed=1020,done=2110,render_us=52000,present_ms=1090,wave_ms=900"
    );
    let heap: Vec<&str> = block.lines().filter(|l| l.contains("k=heap")).collect();
    assert_eq!(heap.len(), 2, "{block}");
    assert_eq!(
        heap[0],
        "E,boot=4,up=9000,k=heap,at=sess_join,free=90000,largest=60000,min=80000"
    );
    assert_eq!(
        heap[1],
        "E,boot=4,up=14000,k=heap,at=tx_begin,free=50000,largest=30000,min=39000,live=web+tx+tls"
    );
    let at = |needle: &str| block.find(needle).expect(needle);
    assert!(at("k=wake") < at("k=heap,at=sess_join"));
    assert!(block.ends_with('\n'));
}

#[test]
fn a_session_that_stamped_no_stage_has_no_wake_line() {
    let mut s = session(WakeReason::ButtonA, start());
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert!(
        !block.contains("k=wake") && !block.contains("k=heap"),
        "{block}"
    );
}

#[test]
fn the_block_with_every_new_item_at_its_limit_stays_within_its_bound() {
    let mut s = session(WakeReason::ButtonA, start());
    for i in 0..LINES_MAX as u64 + 36 {
        s.event(at(i), &Event::SleepRefused);
    }
    let mut heap = HeapSteps::default();
    for i in 0..200u32 {
        heap.record(
            i,
            HeapAt::Conn,
            HeapReading {
                free: 60_000,
                largest: 30_000,
                min: if i % 4 == 0 { 30_000 - i } else { 60_000 },
            },
            Some(4),
            Live::Web.bit() | Live::Tls.bit(),
        );
    }
    let probes = Probes {
        stages: Stage::ALL.iter().map(|s| (*s, 4_000_000_000)).collect(),
        first_frame: Some(FirstFrame {
            render_us: u32::MAX,
            present_ms: u32::MAX,
            wave_ms: u32::MAX,
        }),
        heap,
        ..Probes::default()
    };
    let (tail, block) = tail_of(&mut s, &probes);
    let lines = block.lines().count();
    assert!(
        lines <= 1 + LINES_MAX + 1 + HEAP_STEPS_MAX + HEAP_LOW_MAX,
        "{lines} lines"
    );
    assert!(
        block.len() <= 96 + TEXT_MAX + 320 + (HEAP_STEPS_MAX + HEAP_LOW_MAX) * 150,
        "{} B",
        block.len()
    );
    assert_eq!(
        (tail.get("hp_n"), tail.get("fl_drop")),
        (Some("64"), Some("36"))
    );
    let ram: usize = tail.get("fl_ram").and_then(|v| v.parse().ok()).unwrap_or(0);
    assert!(ram <= 4_096 + TEXT_MAX, "{ram} bytes");
}

#[test]
fn a_clean_session_has_no_threshold_lines() {
    let mut s = session(WakeReason::ButtonA, start());
    let clean = Probes {
        memory: MemoryProbe {
            heap_free: Some(120_000),
            heap_min: Some(60_000),
            psram_free: None,
        },
        stacks: vec![(Thread::App, 2_000)],
        ..Probes::default()
    };
    let (_, block) = tail_of(&mut s, &clean);
    assert!(!block.contains("k=thr"), "{block}");
}

#[test]
fn a_long_awake_time_is_a_finding_unless_the_device_was_busy() {
    let mut idle = session(WakeReason::ButtonA, start());
    let long = idle.finish(
        at(1_000_000),
        None,
        1_000_095,
        None,
        None,
        &Probes::default(),
    );
    assert!(long.block.unwrap_or_default().contains("k=thr,what=awake"));
    let mut web = session(WakeReason::ButtonA, start());
    web.web(at(0), Some(crate::web::WebIcon::Web));
    let busy = web.finish(
        at(1_000_000),
        None,
        1_000_095,
        None,
        None,
        &Probes::default(),
    );
    assert!(!busy.block.unwrap_or_default().contains("k=thr,what=awake"));
}

/// The data file's upload is one `k=upload` line of numbers and a class word.
#[test]
fn an_upload_is_one_line_of_numbers() {
    let mut s = session(WakeReason::ButtonA, start());
    s.sleep(at(29_000), SleepReason::Idle, None);
    let mut p = probes();
    p.records.push(Record::Upload {
        bytes: 527_000,
        of: 527_400,
        ms: 68_700,
        gap_ms: 10_000,
        reads: 140,
        wait_ms: 66_000,
        ps: "min",
        rssi: Some(-42),
        class: "io",
        up_ms: 19_000,
    });
    p.records.push(Record::UploadWait {
        at: 120_000,
        ms: 9_997,
        up_ms: 18_000,
    });
    let finished = finish(&mut s, &p);
    let block = finished.block.unwrap_or_default();
    assert!(
        block.contains(
            "up=19000,k=upload,bytes=527000,of=527400,ms=68700,gap_ms=10000,reads=140,\
             wait_ms=66000,ps=min,rssi=-42,class=io"
        ),
        "{block}"
    );
    assert!(
        block.contains("up=18000,k=upload_wait,at=120000,ms=9997"),
        "{block}"
    );
}

#[test]
fn the_golden_line_keeps_the_old_fields_and_ends_with_the_version() {
    let mut s = session(WakeReason::ButtonA, start());
    s.event(at(100), &press(Button::A, Level::Released));
    s.effect(at(100), &Effect::Render);
    s.event(at(700), &done());
    s.sleep(at(29_000), SleepReason::Idle, None);
    let finished = finish(&mut s, &probes());
    let mut plain = Session::new(4, WakeReason::ButtonA);
    plain.event(at(700), &done());
    let old = plain
        .line(
            at(30_000),
            Some(UnixSecs::new(1_792_000_030)),
            30_095,
            Some(3_950),
        )
        .to_string();
    let line = finished.line.to_string();
    assert!(line.starts_with(&old), "{line}");
    assert!(line.ends_with(&format!(",fl={VERSION}")), "{line}");
    let expected = "T,boot=4,wake=button_a,utc=1792000030,awake_ms=30095,vbat_start=na,vbat_end=3950,rec_s=0,play_s=0,\
web_home_s=0,web_ap_s=0,req=0,net=0,tx=0,wake_short=0,frame_ms=795,cap_ms=na,\
rst=deep_sleep,end=idle,sw_ms=1000,refused=0,restarts=0,alarm_plan=na,alarm_next=none,alarm_off_s=na,unexp=0,\
vmin=3950,pct=90,heap0=150000,heap1=120000,heapmin=39000,psram1=7000000,\
stk_ui=4000,stk_app=1900,stk_store=300,v_Home=3/52000/90000/610/1700/1/2,vf_Home=52000,\
g_rel_a=1/600/600,g_rel_b=0/na/na,g_hold=0/na/na,rec_lat=0/na/na,ag_ms=80,ag_snap_b=2000,ag_jrnl_b=900,slow=agenda_load:80,\
cap_n=1,cap_over=0,pool_low=5,wr_max_ms=44,stall=100/20/3/1/0/0,under=2,\
mount_n=1,mount_ms=41,mount_fail=0,card_out=0,card_in=0,free_mib=7100,wr_b=5120000,rd_err=0,wr_err=1,io_err=0,\
radio_n=1,radio_s=24,radio_fail=0,tx_n=2,tx_fail=1,org_n=1,org_fail=0,tok_in=800,tok_out=120,\
rec_n=0,play_n=0,del_n=0,web_n=0,alerts=0,alert_later=0,alert_done=0,alert_dismissed=0,alert_none=0,\
warn_n=1,warn_drop=2,";
    // the keys of `fl=4` come before `fl_ev`: no screen was shown in this session
    let v4 = if cfg!(feature = "fieldlog") {
        "tl_n=0,tl_drop=0,mark_n=0,poll_n=0,stk_n=0,"
    } else {
        ""
    };
    let expected = format!("{expected}{v4}fl_ev=9,fl_drop=0,fl_ram=");
    assert!(line.starts_with(&expected), "{line}");
    // `fl=5` adds `flush=` after `fl_lost` (and `drop=` when something was dropped)
    let v5 = if cfg!(feature = "fieldlog") {
        "flush=0,"
    } else {
        ""
    };
    assert!(
        line.contains(&format!(
            ",hp_n=2,hp_drop=0,fl_b=412,fl_ms=38,fl_lost=0,{v5}fl={VERSION}"
        )),
        "{line}"
    );
}

#[test]
fn the_block_starts_with_the_crash_lines_then_the_session_header() {
    let crash = vec![
        "CRASH|boot=3,rst=panic,ring=valid,total=2,dump=none".to_string(),
        "CRUMBS|5:a_up".to_string(),
    ];
    let mut s = session(
        WakeReason::PowerOn,
        StartInfo {
            rst: "panic",
            crash,
            ..start()
        },
    );
    let (tail, block) = tail_of(&mut s, &Probes::default());
    let lines: Vec<&str> = block.lines().collect();
    assert_eq!(
        lines[0],
        "CRASH|boot=3,rst=panic,ring=valid,total=2,dump=none"
    );
    assert_eq!(lines[1], "CRUMBS|5:a_up");
    assert_eq!(
        lines[2],
        "S,boot=4,utc=1792000030,wake=power_on,awake_ms=30095"
    );
    assert_eq!(tail.get("rst"), Some("panic"));
}

#[test]
fn the_event_lines_are_bounded_and_the_drops_are_counted() {
    let mut s = session(WakeReason::ButtonA, start());
    for i in 0..LINES_MAX as u64 + 36 {
        s.event(at(i), &Event::SleepRefused);
    }
    let (tail, block) = tail_of(&mut s, &Probes::default());
    let events = block.lines().filter(|l| l.starts_with("E,")).count();
    assert_eq!(events, LINES_MAX);
    assert_eq!(tail.get("fl_ev"), Some(LINES_MAX.to_string().as_str()));
    assert_eq!(tail.get("fl_drop"), Some("36"));
    assert!(block.len() < TEXT_MAX + 100);
}

#[test]
fn the_logger_holds_at_most_four_kib() {
    let mut s = session(WakeReason::ButtonA, start());
    let ram = s.field_mut().map_or(0, |f| f.ram());
    // a `fieldlog` build's event buffer is K_FLD_EVENTS lines in PSRAM
    let budget = 4_096 + TEXT_MAX - 2_048;
    assert!(ram <= budget, "{ram} bytes");
}

#[test]
fn a_session_without_a_field_log_is_the_old_line() {
    let mut plain = Session::new(1, WakeReason::ButtonA);
    let finished = plain.finish(at(10), None, 105, None, Some(50), &probes());
    assert!(finished.block.is_none());
    assert!(finished.line.field.is_none());
    assert!(finished.line.to_string().ends_with("frame_ms=na,cap_ms=na"));
}

#[test]
fn the_card_events_are_counted_and_logged() {
    let mut s = session(WakeReason::ButtonA, start());
    s.event(at(100), &Event::Store(StoreEvent::CardLost));
    s.event(at(900), &Event::Store(StoreEvent::CardAppeared));
    s.event(
        at(950),
        &Event::Store(StoreEvent::Deleted(RecordingId::FIRST)),
    );
    let (tail, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        (tail.get("card_out"), tail.get("card_in"), tail.get("del_n")),
        (Some("1"), Some("1"), Some("1"))
    );
    assert!(
        block.contains("up=195,k=card,what=out") && block.contains("up=995,k=card,what=in"),
        "{block}"
    );
}

#[test]
fn the_reset_words_cover_the_chips_reasons() {
    assert_eq!(reset_word(1), "power_on");
    assert_eq!(reset_word(4), "panic");
    assert_eq!(reset_word(8), "deep_sleep");
    assert_eq!(reset_word(0), "unknown");
    assert!(
        is_crash("panic") && is_crash("task_wdt") && !is_crash("deep_sleep") && !is_crash("sw")
    );
}

#[test]
fn a_warning_message_is_cut_and_loses_its_separators() {
    let long = format!("a,b\nc{}", "x".repeat(300));
    let clean = crate::fieldlog::tail::clean_message(&long);
    assert_eq!(clean.chars().count(), crate::fieldlog::tail::WARN_CHARS);
    assert!(clean.starts_with("a;b;cxx"));
}
