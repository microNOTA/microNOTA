// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The map: Home, its shortcuts, the Menu, Memos, the memo detail, the path,
//! BACK (A long) and HOME (the short chord); the list rows; the chords.

use super::*;
use crate::nav::Shortcut;
use crate::view::MemosView;

/// The Menu's rows: Memos, Tasks, Calendar, Projects, Questions and Settings.
const MENU_ROWS: usize = 6;

// --- helpers shared with the other test modules -----------------------------------------------

/// The effects of the time up to `t`.
pub(super) fn collect(rig: &mut Rig, t: u64) -> Vec<Effect> {
    let before = rig.effects.len();
    rig.advance_to(t);
    rig.effects[before..].to_vec()
}

/// On the Memos screen: B long opens the selected memo, the store answers, the detail shows
/// with the cursor on the playback strip.
pub(super) fn open_detail(rig: &mut Rig, t: u64) {
    let selected = rig.selected().expect("a memo is selected");
    let fx = rig.long(Button::B, t);
    assert!(has(
        &fx,
        &Effect::Store(StoreCmd::OpenPlayback(id(selected)))
    ));
    rig.store(
        t + 1_000,
        StoreEvent::PlaybackReady {
            id: id(selected),
            duration_secs: 20,
        },
    );
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
}

/// On the memo detail: A short wraps from the playback strip to the `DELETE` row, B long opens
/// the delete dialog.
pub(super) fn delete_from_detail(rig: &mut Rig, t: u64) -> Vec<Effect> {
    let before = rig.effects.len();
    rig.short(Button::A, t);
    assert_eq!(rig.app.detail_item(), crate::nav::DetailItem::Delete);
    rig.long(Button::B, t + 500);
    assert!(is_dialog(rig), "{:?}", rig.app.screen());
    rig.effects[before..].to_vec()
}

/// The list of three memos, a long A on Home at 2 000 ms, the capture started at 3 400 ms: the
/// recording screen shows, its ticks fall on 4 400, 5 400 ... ms.
pub(super) fn recording() -> Rig {
    let mut rig = Rig::with_list(3, 1_000);
    let fx = rig.long(Button::A, 2_000);
    assert!(has(&fx, &Effect::Store(StoreCmd::BeginCapture)));
    rig.store(
        2_950,
        StoreEvent::CaptureReady {
            id: id(4),
            started_at: Some(UnixSecs::new(1_760_000_123)),
            free_bytes: 1 << 30,
        },
    );
    rig.audio(3_400, AudioEvent::CaptureStarted);
    assert_eq!(rig.app.screen(), Screen::Recording);
    rig
}

pub(super) fn is_dialog(rig: &Rig) -> bool {
    matches!(rig.app.screen(), Screen::Dialog { .. })
}

fn menu_cursor(rig: &Rig) -> usize {
    match rig.view() {
        ViewModel::Menu(view) => view.cursor,
        other => panic!("expected the Menu, got {other:?}"),
    }
}

fn memos_view(rig: &Rig) -> MemosView {
    match rig.view() {
        ViewModel::Memos(view) => view,
        other => panic!("expected Memos, got {other:?}"),
    }
}

fn screens(rig: &Rig) -> Vec<Screen> {
    rig.app
        .path()
        .places()
        .iter()
        .map(|place| place.screen.clone())
        .collect()
}

fn menu_rig() -> Rig {
    let mut rig = Rig::with_list(3, 1_000);
    rig.long(Button::B, 1_500);
    assert_eq!(rig.app.screen(), Screen::Menu);
    rig
}

fn settings_rig() -> Rig {
    let mut rig = Rig::with_list(3, 1_000);
    rig.chord_long(1_500);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    rig
}

fn with_shortcuts(shortcuts: [Shortcut; 2]) -> Rig {
    let mut info = boot();
    info.ui_settings.shortcuts = shortcuts;
    let mut rig = Rig::new(info);
    rig.start(0);
    rig.load(1_000, 3);
    rig
}

// --- the map -------------------------------------------------------------------------------------

#[test]
fn b_long_opens_the_menu_and_a_row_and_a_long_walks_back_to_home() {
    let mut rig = menu_rig();
    rig.long(Button::B, 3_000);
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(rig.app.path().depth(), 3);
    rig.long(Button::A, 4_000);
    assert_eq!(rig.app.screen(), Screen::Menu);
    rig.long(Button::A, 5_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.path().depth(), 1);
    assert!(
        !rig.effects.contains(&Effect::Store(StoreCmd::BeginCapture)),
        "A long went back, it never recorded"
    );
}

#[test]
fn the_walk_home_menu_memos_detail_and_back_restores_the_selection() {
    let mut rig = Rig::on_memos(3, 1_000);
    rig.short(Button::B, 4_000);
    assert_eq!(rig.selected(), Some(2));
    open_detail(&mut rig, 5_000);
    assert_eq!(rig.app.path().depth(), 4);
    rig.long(Button::A, 8_000);
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(rig.selected(), Some(2), "the same memo is selected");
    assert_eq!(rig.app.path().depth(), 3);
}

#[test]
fn back_to_the_menu_finds_its_cursor_where_it_was_left() {
    let mut rig = menu_rig();
    assert_eq!(menu_cursor(&rig), 0);
    rig.short(Button::A, 3_000);
    assert_eq!(
        menu_cursor(&rig),
        MENU_ROWS - 1,
        "A short wraps up to Settings"
    );
    rig.long(Button::B, 4_000);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    rig.short(Button::B, 5_000);
    assert_eq!(rig.app.path().current().cursor, 1);
    rig.long(Button::A, 6_000);
    assert_eq!(rig.app.screen(), Screen::Menu);
    assert_eq!(menu_cursor(&rig), MENU_ROWS - 1, "restored");
    rig.long(Button::B, 7_000);
    assert_eq!(
        rig.app.path().current().cursor,
        0,
        "a new visit starts at 0"
    );
}

#[test]
fn the_menu_cursor_wraps_both_ways_with_one_draw_per_step() {
    let mut rig = menu_rig();
    for step in 1..=MENU_ROWS {
        let fx = rig.short(Button::B, 2_000 + step as u64 * 300);
        assert_eq!(Rig::renders(&fx), 1);
        assert_eq!(menu_cursor(&rig), step % MENU_ROWS);
    }
    rig.short(Button::A, 4_500);
    assert_eq!(menu_cursor(&rig), MENU_ROWS - 1);
    rig.short(Button::B, 5_000);
    assert_eq!(menu_cursor(&rig), 0);
}

#[test]
fn a_long_acts_at_the_hold_time_not_on_release() {
    let mut rig = Rig::with_list(3, 1_000);
    let hold = crate::params::P_HOLD.get();
    rig.send(2_000, Event::Level(Button::B, Level::Pressed));
    rig.advance_to(2_000 + hold - 1);
    assert_eq!(rig.app.screen(), Screen::Home);
    rig.advance_to(2_000 + hold);
    assert_eq!(rig.app.screen(), Screen::Menu);
}

#[test]
fn a_short_acts_at_its_release_with_no_wait() {
    let mut rig = Rig::on_memos(3, 1_000);
    let t = rig.now.get() + 500;
    rig.send(t, Event::Level(Button::B, Level::Pressed));
    let fx = rig.send(t + 80, Event::Level(Button::B, Level::Released));
    assert!(fx.is_empty(), "the release is debounced first");
    let fx = collect(&mut rig, t + 80 + crate::params::P_DEBOUNCE.get());
    assert_eq!(Rig::renders(&fx), 1);
    assert_eq!(rig.selected(), Some(2));
}

#[test]
fn a_quick_run_of_taps_moves_one_row_per_tap() {
    let mut rig = Rig::on_memos(5, 1_000);
    let mut t = rig.now.get() + 500;
    for _ in 0..3 {
        rig.send(t, Event::Level(Button::B, Level::Pressed));
        rig.send(t + 40, Event::Level(Button::B, Level::Released));
        t += 80;
    }
    rig.advance_to(t + 100);
    assert_eq!(rig.selected(), Some(2), "three rows down, none taken back");
    t += 200;
    for _ in 0..3 {
        rig.send(t, Event::Level(Button::A, Level::Pressed));
        rig.send(t + 40, Event::Level(Button::A, Level::Released));
        t += 80;
    }
    rig.advance_to(t + 100);
    assert_eq!(rig.selected(), Some(5), "three rows up again");
}

#[test]
fn the_list_wraps_both_ways() {
    let mut rig = Rig::on_memos(3, 1_000);
    rig.short(Button::A, 3_000);
    assert_eq!(rig.selected(), Some(1), "from the newest up to the oldest");
    rig.short(Button::B, 4_000);
    assert_eq!(rig.selected(), Some(3));
    assert_eq!(memos_view(&rig).position, Some((1, 3)));
}

#[test]
fn an_empty_list_ignores_the_shorts_and_b_long_and_goes_back_on_a_long() {
    let mut rig = Rig::with_list(0, 1_000);
    rig.long(Button::B, 1_500);
    rig.long(Button::B, 2_500);
    assert_eq!(rig.app.screen(), Screen::Memos);
    let mut fx = rig.short(Button::A, 4_000);
    fx.extend(rig.short(Button::B, 5_000));
    fx.extend(rig.long(Button::B, 6_000));
    assert!(
        fx.iter().all(|e| *e == Effect::Render),
        "the rail's collapse only: {fx:?}"
    );
    assert!(Rig::renders(&fx) <= 1);
    assert_eq!(rig.app.screen(), Screen::Memos);
    rig.long(Button::A, 7_000);
    assert_eq!(rig.app.screen(), Screen::Menu);
}

#[test]
fn a_long_records_on_home_only() {
    let mut rig = menu_rig();
    let fx = rig.long(Button::A, 3_000);
    assert!(!has(&fx, &Effect::Store(StoreCmd::BeginCapture)));
    assert_eq!(rig.app.screen(), Screen::Home);
    let fx = rig.long(Button::A, 4_000);
    assert!(has(&fx, &Effect::Store(StoreCmd::BeginCapture)));
}

// --- the chords ----------------------------------------------------------------------------------

#[test]
fn the_long_chord_goes_home_from_a_playing_detail_in_one_press() {
    let mut rig = Rig::on_memos(3, 1_000);
    open_detail(&mut rig, 3_000);
    rig.long(Button::B, 5_000);
    rig.audio(6_000, AudioEvent::PlaybackStarted);
    let fx = rig.chord_long(7_000);
    assert!(
        has(&fx, &Effect::Audio(AudioCmd::Stop)),
        "the playback stops: {fx:?}"
    );
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.path().depth(), 1);
}

#[test]
fn the_long_chord_on_home_opens_settings_on_top_and_a_long_returns_home() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.chord_long(4_000);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    assert_eq!(screens(&rig), [Screen::Home, Screen::SETTINGS]);
    rig.long(Button::A, 6_000);
    assert_eq!(rig.app.screen(), Screen::Home);
}

#[test]
fn the_long_chord_from_a_depth_is_home_with_the_path_cleared_and_the_selection_kept() {
    let mut rig = Rig::on_memos(3, 1_000);
    rig.short(Button::B, 3_000);
    assert_eq!(rig.selected(), Some(2));
    rig.chord_long(4_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(screens(&rig), [Screen::Home]);
    assert_eq!(rig.selected(), Some(2));
}

#[test]
fn the_long_chord_on_settings_is_home() {
    let mut rig = settings_rig();
    rig.chord_long(3_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(rig.app.path().depth(), 1);
}

#[test]
fn the_short_chord_on_home_starts_web_mode_and_then_shows_its_screen_again() {
    let mut rig = Rig::with_list(3, 1_000);
    let fx = rig.chord_short(2_000);
    assert!(
        has(&fx, &Effect::Net(NetCmd::StartHome { networks: home() })),
        "{fx:?}"
    );
    assert_eq!(rig.app.screen(), Screen::Joining);
    rig.chord_short(3_000);
    assert_eq!(
        rig.app.screen(),
        Screen::Home,
        "HOME from the joining screen"
    );
    let fx = rig.chord_short(4_000);
    assert!(
        !has(&fx, &Effect::Net(NetCmd::Stop)),
        "the chord never stops web mode"
    );
    assert_eq!(rig.app.screen(), Screen::Joining, "the web screen again");
    assert!(rig.app.web().is_on());
}

#[test]
fn nothing_but_a_long_acts_on_the_joining_screen() {
    let mut rig = with_shortcuts([Shortcut::Memos, Shortcut::Tasks]);
    rig.chord_short(2_000);
    assert_eq!(rig.app.screen(), Screen::Joining);
    let mut fx = rig.short(Button::A, 3_000);
    fx.extend(rig.short(Button::B, 4_000));
    fx.extend(rig.long(Button::B, 5_000));
    assert_eq!(
        rig.app.screen(),
        Screen::Joining,
        "the long B opens the join"
    );
    assert!(rig.app.web().is_on());
    assert!(
        fx.iter().all(|e| !matches!(e, Effect::Net(_))),
        "the joining continues: {fx:?}"
    );
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Store(StoreCmd::BeginCapture))),
        "no recording from this screen"
    );
}

#[test]
fn cancel_while_joining_returns_to_the_settings_web_ui_row_it_was_started_from() {
    let mut rig = settings_rig();
    rig.short(Button::B, 3_000);
    rig.short(Button::B, 3_300);
    rig.long(Button::B, 3_800);
    assert_eq!(rig.app.screen(), Screen::Joining, "the WEB UI row");
    let fx = rig.long(Button::A, 5_000);
    assert!(has(&fx, &Effect::Net(NetCmd::Stop)), "{fx:?}");
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    assert_eq!(screens(&rig), [Screen::Home, Screen::SETTINGS]);
    assert_eq!(rig.app.path().current().cursor, 2, "the WEB UI row");
}

#[test]
fn the_long_chord_over_a_web_screen_started_from_settings_is_home() {
    let mut rig = settings_rig();
    rig.short(Button::B, 3_000);
    rig.short(Button::B, 3_300);
    rig.long(Button::B, 3_800);
    assert_eq!(rig.app.screen(), Screen::Joining, "the WEB UI row");
    assert_eq!(rig.app.path().depth(), 2);
    rig.chord_long(5_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    assert_eq!(screens(&rig), [Screen::Home]);
}

#[test]
fn the_chords_and_a_long_back_are_ignored_on_a_dialog_but_a_long_is_no() {
    let mut rig = Rig::on_memos(3, 1_000);
    open_detail(&mut rig, 3_000);
    delete_from_detail(&mut rig, 5_000);
    let mut fx = rig.chord_short(7_000);
    fx.extend(rig.chord_long(8_000));
    assert!(is_dialog(&rig), "the dialog waits for its answer");
    assert!(fx.iter().all(|e| !matches!(e, Effect::Net(_))));
    rig.long(Button::A, 10_000);
    assert_eq!(rig.app.screen(), Screen::MemoDetail, "A long is NO");
}

#[test]
fn the_chords_and_b_are_ignored_on_the_recording_screen() {
    let mut rig = recording();
    rig.chord_short(3_600);
    rig.chord_long(4_500);
    rig.press(Button::B, 6_500, 6_600);
    rig.long(Button::B, 7_000);
    assert_eq!(rig.app.screen(), Screen::Recording);
    assert!(!rig
        .effects
        .iter()
        .any(|e| matches!(e, Effect::Net(_) | Effect::Audio(AudioCmd::StopCapture(_)))));
}

// --- the Home shortcuts --------------------------------------------------------------------------

#[test]
fn a_shortcut_opens_its_screen_over_home_and_a_long_returns() {
    let mut rig = with_shortcuts([Shortcut::Memos, Shortcut::Menu]);
    rig.short(Button::A, 2_000);
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(screens(&rig), [Screen::Home, Screen::Memos]);
    rig.long(Button::A, 3_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    rig.short(Button::B, 4_000);
    assert_eq!(rig.app.screen(), Screen::Menu);
}

#[test]
fn the_web_shortcut_is_the_chord_and_off_is_nothing() {
    let mut rig = with_shortcuts([Shortcut::Off, Shortcut::Web]);
    assert!(
        rig.short(Button::A, 2_000).is_empty(),
        "OFF has no label and no action"
    );
    let fx = rig.short(Button::B, 3_000);
    assert!(has(
        &fx,
        &Effect::Net(NetCmd::StartHome { networks: home() })
    ));
}

/// `CLR` is a Home shortcut in both builds; the list opens over Home and BACK returns.
#[test]
fn the_questions_shortcut_opens_the_list_over_home_in_every_build() {
    let mut rig = with_shortcuts([Shortcut::Questions, Shortcut::Off]);
    assert_eq!(rig.app.labels().a[0], Some(crate::nav::Label::Clr));
    rig.short(Button::A, 2_000);
    assert_eq!(rig.app.screen(), Screen::Questions);
    assert_eq!(rig.app.path().depth(), 2);
    rig.long(Button::A, 4_000);
    assert_eq!(rig.app.screen(), Screen::Home);
}

#[test]
fn the_default_shortcuts_open_tasks_and_the_calendar() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.short(Button::A, 2_000);
    rig.short(Button::B, 3_000);
    assert_eq!(rig.app.screen(), Screen::Tasks);
    rig.long(Button::A, 4_000);
    rig.short(Button::B, 5_000);
    assert_eq!(rig.app.screen(), Screen::Calendar);
}

// --- gestures without a label ------------------------------------------------------------------

#[test]
fn gestures_without_a_label_are_dropped_without_effect_or_render() {
    let mut rig = with_shortcuts([Shortcut::Off, Shortcut::Off]);
    assert!(rig.short(Button::A, 2_000).is_empty(), "A short on Home");
    assert!(rig.short(Button::B, 3_000).is_empty(), "B short on Home");
    assert_eq!(rig.app.screen(), Screen::Home);

    let mut rig = recording();
    let fx = rig.press(Button::B, 3_500, 3_600);
    assert!(fx.is_empty(), "B short on the recording: {fx:?}");
    assert_eq!(rig.app.screen(), Screen::Recording);
}
