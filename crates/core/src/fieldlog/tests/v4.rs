// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Field log v4 (feature `fieldlog`): the timeline's format and bounds, the marker, the stack-low line, the reminder line, the hotspot and PM lines, the keys
//! of `fl=4`.

use super::*;
use crate::fieldlog::{HotspotWhy, Hw, Join, Pm, PmLocks, Timeline};
use crate::gesture::{Gesture, GestureKind, Target};
use crate::params::{K_STK_LOW_BELOW, K_STK_LOW_LINES, P_FLD_TIMELINE};

fn lines_of<'a>(block: &'a str, kind: &str) -> Vec<&'a str> {
    let needle = format!(",k={kind}");
    block.lines().filter(|l| l.contains(&needle)).collect()
}

fn mark_view(n: u8) -> ViewModel {
    ViewModel::Toast {
        toast: ToastView::new(ToastKind::Mark(n)),
        under: Box::new(ViewModel::Hello),
    }
}

#[test]
fn the_version_is_five_with_the_feature() {
    assert_eq!(VERSION, 5);
    assert_eq!(LINES_MAX, crate::params::K_FLD_EVENTS);
}

#[test]
fn the_timeline_lists_screens_and_gestures_with_their_gaps() {
    let mut t = Timeline::new();
    t.screen(1_000, "Home");
    t.gesture(1_200, Target::B, GestureKind::Long);
    t.screen(1_900, "Menu");
    t.gesture(2_000, Target::Chord, GestureKind::Short);
    t.gesture(2_100, Target::A, GestureKind::Short);
    t.screen(2_600, "Home");
    assert_eq!(
        t.text(4),
        "E,boot=4,up=1000,k=tl,i=0,s=0:v.Home;200:g.BL;700:v.Menu;100:g.CS;100:g.AS;500:v.Home\n\
         E,boot=4,up=2600,k=tl,end=1,n=6,drop=0\n"
    );
    assert_eq!(t.text_len(4), t.text(4).len());
    assert_eq!(
        Timeline::new().text(4),
        "",
        "a session with none writes nothing"
    );
}

#[test]
fn the_timeline_keeps_p_fld_timeline_entries_and_counts_the_rest() {
    let mut t = Timeline::new();
    for i in 0..P_FLD_TIMELINE as u64 + 5 {
        t.gesture(i * 10, Target::A, GestureKind::Short);
    }
    assert_eq!((t.len(), t.dropped()), (P_FLD_TIMELINE, 5));
    let text = t.text(4);
    let tl: Vec<&str> = text.lines().collect();
    assert_eq!(tl.len(), P_FLD_TIMELINE / 32 + 1);
    assert!(tl[0].starts_with("E,boot=4,up=0,k=tl,i=0,s=0:g.AS;10:g.AS;"));
    assert!(tl[7].contains(",i=224,"), "{}", tl[7]);
    assert_eq!(tl[7].matches(";").count(), 31, "32 entries a line");
    assert_eq!(
        tl[8],
        format!("E,boot=4,up=2550,k=tl,end=1,n={P_FLD_TIMELINE},drop=5")
    );
}

#[test]
fn many_screen_names_are_kept_as_other_beyond_the_table() {
    let mut t = Timeline::new();
    for i in 0..70 {
        t.screen(i, &format!("Screen{i}"));
    }
    let text = t.text(1);
    assert!(text.contains(":v.Screen63"), "{text}");
    assert!(text.contains(":v.other;"), "{text}");
    assert!(!text.contains("Screen64"), "{text}");
}

#[test]
fn a_session_writes_its_screens_and_gestures_as_the_timeline() {
    let mut s = session(WakeReason::ButtonA, start());
    s.shown(at(700), &ViewModel::Hello);
    s.gestures(
        at(900),
        &[Gesture {
            target: Target::B,
            kind: GestureKind::Short,
            pressed_at: at(800),
        }],
    );
    s.shown(at(1_000), &mark_view(1));
    let (tail, block) = tail_of(&mut s, &Probes::default());
    let tl = lines_of(&block, "tl");
    assert_eq!(
        tl[0],
        "E,boot=4,up=795,k=tl,i=0,s=0:v.Hello;200:g.BS;100:v.Toast/Hello"
    );
    assert!(tl[1].ends_with("end=1,n=3,drop=0"), "{}", tl[1]);
    assert_eq!(
        (tail.get("tl_n"), tail.get("tl_drop")),
        (Some("3"), Some("0"))
    );
    let at = |needle: &str| block.find(needle).expect(needle);
    assert!(at("S,boot") < at("k=tl"), "after the header");
}

#[test]
fn the_console_mirror_hands_over_each_line_once_and_only_when_asked() {
    let mut s = session(WakeReason::ButtonA, start());
    s.shown(at(500), &mark_view(1));
    assert_eq!(s.field_mut().unwrap().take_mirror(), "", "off by default");
    s.field_mut().unwrap().set_mirror(true);
    s.shown(at(1_000), &mark_view(2));
    let field = s.field_mut().unwrap();
    assert_eq!(field.take_mirror(), "E,boot=4,up=1095,k=mark,n=2\n");
    assert_eq!(field.take_mirror(), "", "taken once");
    field.set_mirror(false);
    s.shown(at(3_000), &mark_view(3));
    assert_eq!(s.field_mut().unwrap().take_mirror(), "");
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "mark").len(),
        3,
        "the RAM copy is the record"
    );
}

#[test]
fn a_marker_is_written_once_with_its_number() {
    let mut s = session(WakeReason::ButtonA, start());
    s.shown(at(1_000), &mark_view(1));
    s.shown(at(1_200), &mark_view(1));
    s.shown(at(3_000), &mark_view(2));
    let (tail, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "mark"),
        ["E,boot=4,up=1095,k=mark,n=1", "E,boot=4,up=3095,k=mark,n=2"]
    );
    assert_eq!(tail.get("mark_n"), Some("2"));
    assert_eq!(
        tail.get("toast_mark"),
        Some("1"),
        "the toast is counted by name"
    );
}

#[test]
fn the_stack_line_is_a_new_low_under_the_floor_with_its_event_and_screen() {
    let mut s = session(WakeReason::ButtonA, start());
    s.shown(at(500), &ViewModel::Hello);
    s.event(at(1_000), &press(Button::A, Level::Pressed));
    s.app_stack_free(at(1_000), K_STK_LOW_BELOW);
    s.app_stack_free(at(1_010), 3_000);
    s.app_stack_free(at(1_020), 3_500);
    s.app_stack_free(at(1_030), 3_000);
    s.event(at(2_000), &press(Button::A, Level::Released));
    s.app_stack_free(at(2_000), 2_400);
    let (tail, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "stk"),
        [
            "E,boot=4,up=1105,k=stk,thr=app,free=3000,ev=a_down,v=Hello",
            "E,boot=4,up=2095,k=stk,thr=app,free=2400,ev=a_up,v=Hello"
        ]
    );
    assert_eq!(tail.get("stk_n"), Some("2"));
}

#[test]
fn the_stack_line_stops_after_k_stk_low_lines() {
    let mut s = session(WakeReason::ButtonA, start());
    for i in 0..K_STK_LOW_LINES as u32 + 10 {
        s.app_stack_free(at(1_000 + u64::from(i)), 3_000 - i);
    }
    let (tail, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(lines_of(&block, "stk").len(), K_STK_LOW_LINES);
    assert_eq!(
        tail.get("stk_n"),
        Some(K_STK_LOW_LINES.to_string().as_str())
    );
}

fn append(state: ReminderStateRow) -> Effect {
    Effect::Store(StoreCmd::Agenda(AgendaStore::Append(reminder_record(
        state,
    ))))
}

#[test]
fn the_reminder_line_compares_the_alarm_with_the_alert_and_names_the_answer() {
    let mut s = session(
        WakeReason::Alarm,
        StartInfo {
            alarm_plan: Some(UnixSecs::new(1_791_999_999)),
            ..start()
        },
    );
    s.shown(at(1_500), &reminder_view());
    s.effect(at(4_100), &append(ReminderStateRow::Snoozed(9)));
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "rem"),
        ["E,boot=4,up=4195,k=rem,plan=1791999999,shown_up=1595,off_ms=2500,woke=alarm,outcome=later"]
    );
}

#[test]
fn a_reminder_shown_while_awake_has_no_plan_and_an_unanswered_one_says_none() {
    let mut s = session(WakeReason::ButtonA, start());
    s.shown(at(1_500), &reminder_view());
    s.shown(at(2_500), &ViewModel::Hello);
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert_eq!(
        lines_of(&block, "rem"),
        ["E,boot=4,up=30095,k=rem,plan=na,shown_up=1595,off_ms=na,woke=awake,outcome=none"]
    );
}

#[test]
fn only_the_first_alert_of_an_alarm_wake_is_the_alarms() {
    let mut s = session(
        WakeReason::Alarm,
        StartInfo {
            alarm_plan: Some(UnixSecs::new(1_792_000_000)),
            ..start()
        },
    );
    s.shown(at(1_500), &reminder_view());
    s.effect(at(2_000), &append(ReminderStateRow::Dismissed));
    s.shown(at(2_100), &ViewModel::Hello);
    s.shown(at(9_000), &reminder_view());
    s.effect(at(9_500), &append(ReminderStateRow::Dismissed));
    let (_, block) = tail_of(&mut s, &Probes::default());
    let rem = lines_of(&block, "rem");
    assert!(
        rem[0].contains("woke=alarm,outcome=dismissed"),
        "{}",
        rem[0]
    );
    assert!(
        rem[1].contains("plan=na,shown_up=9095,off_ms=na,woke=awake,outcome=dismissed"),
        "{}",
        rem[1]
    );
}

#[test]
fn the_hotspot_line_names_the_reason_and_the_networks_by_index() {
    let mut s = session(WakeReason::ButtonA, start());
    let probes = Probes {
        records: vec![
            Record::Hotspot {
                why: HotspotWhy::NoneFound,
                nets: 2,
                joins: vec![
                    Join {
                        index: 0,
                        ms: 8_000,
                        fail: HotspotWhy::Timeout,
                    },
                    Join {
                        index: 1,
                        ms: 3_100,
                        fail: HotspotWhy::WrongPassword,
                    },
                ],
                up_ms: 5_000,
            },
            Record::Hotspot {
                why: HotspotWhy::NoSaved,
                nets: 0,
                joins: Vec::new(),
                up_ms: 9_000,
            },
        ],
        ..Probes::default()
    };
    let (_, block) = tail_of(&mut s, &probes);
    assert_eq!(
        lines_of(&block, "hot"),
        [
            "E,boot=4,up=5000,k=hot,why=none_found,nets=2,j=0:8000:timeout;1:3100:wrong_password",
            "E,boot=4,up=9000,k=hot,why=no_saved,nets=0,j=-"
        ]
    );
}

#[test]
fn the_reasons_have_the_words_of_the_plan() {
    let words = [
        HotspotWhy::NoSaved,
        HotspotWhy::NoneFound,
        HotspotWhy::WrongPassword,
        HotspotWhy::Refused,
        HotspotWhy::Timeout,
        HotspotWhy::NoAddress,
    ]
    .map(HotspotWhy::word);
    assert_eq!(
        words,
        [
            "no_saved",
            "none_found",
            "wrong_password",
            "refused",
            "timeout",
            "no_address"
        ]
    );
}

#[test]
fn the_pm_line_has_the_clock_the_configuration_and_the_locks() {
    let pm = |locks| Pm {
        up_ms: 640,
        mhz: 80,
        max_mhz: 160,
        min_mhz: 80,
        light_sleep: false,
        locks,
    };
    let mut s = session(WakeReason::ButtonA, start());
    let probes = Probes {
        pm: Some(pm(Some(PmLocks {
            cpu: 1,
            apb: 0,
            no_light_sleep: 2,
        }))),
        ..Probes::default()
    };
    let (_, block) = tail_of(&mut s, &probes);
    assert_eq!(
        lines_of(&block, "pm"),
        ["E,boot=4,up=640,k=pm,mhz=80,max=160,min=80,ls=0,cpu=1,apb=0,nols=2"]
    );
    let mut s = session(WakeReason::ButtonA, start());
    let probes = Probes {
        pm: Some(pm(None)),
        ..Probes::default()
    };
    let (_, block) = tail_of(&mut s, &probes);
    assert_eq!(
        lines_of(&block, "pm"),
        ["E,boot=4,up=640,k=pm,mhz=80,max=160,min=80,ls=0,cpu=?,apb=?,nols=?"]
    );
    let (_, none) = tail_of(
        &mut session(WakeReason::ButtonA, start()),
        &Probes::default(),
    );
    assert!(lines_of(&none, "pm").is_empty());
}

#[test]
fn the_keys_of_the_fourth_format_come_before_the_version() {
    let mut s = session(WakeReason::ButtonA, start());
    let (tail, _) = tail_of(&mut s, &Probes::default());
    let keys: Vec<&str> = tail.0.iter().map(|(k, _)| k.as_str()).collect();
    let at = |k: &str| keys.iter().position(|x| *x == k).expect(k);
    for key in ["tl_n", "tl_drop", "mark_n", "poll_n", "stk_n"] {
        assert!(at("warn_drop") < at(key) && at(key) < at("fl_ev"), "{key}");
    }
    assert_eq!(keys.last(), Some(&"fl"));
}

const DUMP_HEAD: &str = "Lock stats:\nName            Type            Arg    Active  \n";

#[test]
fn the_locks_are_counted_by_type_from_esp_pm_dump_locks() {
    let dump = format!(
        "{DUMP_HEAD}{}",
        [
            "rtos0           CPU_FREQ_MAX    0      0       ",
            "ui              CPU_FREQ_MAX    0      2       ",
            "sdmmc           APB_FREQ_MAX    0      1       ",
            "lock@0x3fc9e1b8 APB_FREQ_MAX    0      0       ",
            "i2s_tx          NO_LIGHT_SLEEP  0      1       ",
            "wifi            NO_LIGHT_SLEEP  0      3       ",
            "i2s_rx          NO_LIGHT_SLEEP  0      1       ",
            "",
        ]
        .join("\n")
    );
    assert_eq!(
        PmLocks::parse(&dump),
        Some(PmLocks {
            cpu: 1,
            apb: 1,
            no_light_sleep: 3,
        })
    );
    assert_eq!(PmLocks::parse(DUMP_HEAD), Some(PmLocks::default()));
}

#[test]
fn a_dump_it_cannot_read_gives_no_locks() {
    for bad in [
        "",
        "Lock stats:\n",
        "something else\nName Type Arg Active\n",
        &format!("{DUMP_HEAD}ui              CPU_FREQ_MAX    0      x       \n"),
        &format!("{DUMP_HEAD}ui              CPU_FREQ_MAX    0\n"),
        &format!("{DUMP_HEAD}ui              SOMETHING_ELSE  0      1       \n"),
        &format!("{DUMP_HEAD}ui              CPU_FREQ_MAX    0      1       \nsdmmc    APB_FRE"),
    ] {
        assert_eq!(PmLocks::parse(bad), None, "{bad:?}");
    }
}

#[test]
fn the_hw_line_has_the_measures_that_were_taken_and_no_others() {
    let mut hw = Hw::default();
    for ms in [38, 41, 40] {
        hw.codec.note(ms);
    }
    hw.full.note(1_478);
    hw.partial.note(590);
    hw.partial.note(612);
    hw.tls.note(15_400);
    let mut s = session(WakeReason::ButtonA, start());
    let probes = Probes {
        hw,
        ..Probes::default()
    };
    let (_, block) = tail_of(&mut s, &probes);
    let lines = lines_of(&block, "hw");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].ends_with(
            ",k=hw,codec_n=3,codec_ms=41,rf_full_n=1,rf_full_ms=1478,rf_part_n=2,rf_part_ms=612,tls_n=1,tls_b=15400"
        ),
        "{}",
        lines[0]
    );
    assert!(
        !lines[0].contains("rf_fast"),
        "a fast refresh was never made"
    );
}

#[test]
fn a_session_that_measured_nothing_writes_no_hw_line() {
    let mut s = session(WakeReason::ButtonA, start());
    let (_, block) = tail_of(&mut s, &Probes::default());
    assert!(lines_of(&block, "hw").is_empty(), "{block}");
}
