// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the screens and the page show of transcription: the header glyph, the list marks, the
//! memo detail's preview, the Settings rows and the status.

use super::playback::detail_view;
use super::tx::{answer, on, queued_entry, running, text};
use super::*;
use crate::settings::{validate_key, KeyState, SettingsChange};
use crate::transcribe::answer::{Class, Outcome, Problem, Transient};
use crate::transcribe::preview::Excerpt;
use crate::transcribe::queue::Entry;
use crate::transcribe::session::{FailureClass, Glyph, GlyphState, SkipReason, TxStore};
use crate::transcribe::state::{MemoState, Reason, StateFile, Stored, StoredState};
use crate::view::{Mark, Preview, SettingKey, SettingValue, SettingsLevel, ToastKind, ViewModel};
use crate::web::{JoinError, Ticket, WebEvent};

const UTC: i64 = 1_790_000_000;

fn entry(n: u32, state: StoredState) -> Entry {
    Entry {
        id: id(n),
        state_file: StateFile::Present(Stored::new(state, None, "")),
        has_transcript: false,
    }
}

fn done_entry(n: u32) -> Entry {
    Entry {
        id: id(n),
        state_file: StateFile::Absent,
        has_transcript: true,
    }
}

/// A rig on Home with memos 3, 2, 1 listed and the card's states `entries`.
fn home_with(tx: TxBoot, entries: Vec<Entry>) -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(tx);
    rig.app.set_utc(Some(UnixSecs::new(UTC)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(entries));
    rig.load(500, 3);
    rig
}

fn off() -> TxBoot {
    TxBoot {
        transcribe: false,
        key_set: false,
        problem: None,
        cooldown_until: None,
    }
}

/// Memos opened through the Menu and the newest memo opened (its detail shows from about 2 600).
fn detail_of(entries: Vec<Entry>) -> (Rig, Vec<Effect>) {
    let mut rig = home_with(on(), entries);
    rig.send(600, Event::Net(NetEvent::JoinFailed(JoinError::Timeout)));
    rig.long(Button::B, 700);
    rig.long(Button::B, 1_600);
    assert_eq!(rig.app.screen(), Screen::Memos);
    let mut fx = rig.hold(Button::B, 2_500);
    fx.extend(rig.store(
        3_100,
        StoreEvent::PlaybackReady {
            id: id(3),
            duration_secs: 20,
        },
    ));
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    (rig, fx)
}

fn memos_marks(rig: &Rig) -> Vec<(u32, Mark)> {
    match rig.view() {
        ViewModel::Memos(view) => view
            .rows
            .iter()
            .map(|row| (row.id.number(), row.mark))
            .collect(),
        other => panic!("Memos expected, got {other:?}"),
    }
}

fn preview_requests(fx: &[Effect]) -> Vec<RecordingId> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Tx(TxStore::Preview(id))) => Some(*id),
            _ => None,
        })
        .collect()
}

fn excerpt(rig: &mut Rig, t: u64, n: u32, body: &str) -> Vec<Effect> {
    rig.store(t, StoreEvent::Preview(id(n), Excerpt::new(body)))
}

// --- the header glyph ----------------------------------------------------------------------

#[test]
fn the_glyph_is_absent_with_transcribe_off_whatever_is_queued() {
    let rig = home_with(off(), vec![queued_entry(2)]);
    assert_eq!(rig.view().glyph(), Some(Glyph::ABSENT));
}

#[test]
fn the_glyph_waits_with_the_count_while_no_session_runs() {
    let mut rig = home_with(
        on(),
        vec![
            queued_entry(1),
            queued_entry(2),
            entry(3, StoredState::NoSpeech),
        ],
    );
    rig.send(600, Event::Net(NetEvent::JoinFailed(JoinError::Timeout)));
    let glyph = rig.view().glyph().expect("Home has a header");
    assert_eq!((glyph.state, glyph.count), (GlyphState::Waiting, 2));
}

#[test]
fn the_glyph_works_while_a_session_runs_and_attention_wins_over_it() {
    let mut rig = running(&[1, 2]);
    let glyph = rig.view().glyph().expect("header");
    assert_eq!((glyph.state, glyph.count), (GlyphState::Working, 2));

    rig.send(
        5_000,
        answer(2, Outcome::ServiceProblem(Problem::KeyRejected)),
    );
    let glyph = rig.view().glyph().expect("header");
    assert_eq!(
        glyph,
        Glyph {
            state: GlyphState::Attention,
            count: 0
        }
    );
}

#[test]
fn failed_and_no_speech_memos_do_not_light_the_glyph() {
    let rig = home_with(
        on(),
        vec![
            entry(1, StoredState::NoSpeech),
            entry(2, StoredState::Failed(Reason::RejectedAudio)),
            done_entry(3),
        ],
    );
    assert_eq!(
        rig.view().glyph().map(|g| g.state),
        Some(GlyphState::Absent)
    );
}

#[test]
fn every_screen_with_a_header_carries_the_glyph_and_standby_none() {
    let mut rig = home_with(on(), vec![queued_entry(1)]);
    rig.send(600, Event::Net(NetEvent::JoinFailed(JoinError::Timeout)));
    let waiting = Some(Glyph {
        state: GlyphState::Waiting,
        count: 1,
    });
    assert_eq!(rig.view().glyph(), waiting, "Home");
    rig.long(Button::B, 1_000);
    assert_eq!(rig.view().glyph(), waiting, "Menu");
    rig.long(Button::B, 2_000);
    assert_eq!(rig.view().glyph(), waiting, "Memos");
    rig.hold(Button::B, 3_000);
    rig.store(
        3_600,
        StoreEvent::PlaybackReady {
            id: id(3),
            duration_secs: 20,
        },
    );
    assert_eq!(rig.view().glyph(), waiting, "the memo detail");
    rig.chord_long(5_000);
    assert_eq!(rig.app.screen(), Screen::Home);
    rig.chord_long(6_500);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    assert_eq!(rig.view().glyph(), waiting, "Settings");
}

#[test]
fn a_toast_and_a_dialog_keep_the_glyph_of_the_screen_below() {
    let (mut rig, _) = detail_of(vec![queued_entry(1)]);
    let fx = rig.long(Button::A, 5_000);
    assert!(Rig::renders(&fx) > 0);
    let before = rig.view().glyph();
    assert_eq!(before.map(|g| g.count), Some(1));
    let shown = ViewModel::Toast {
        under: Box::new(rig.view()),
        toast: crate::view::ToastView::new(ToastKind::NoCard),
    };
    assert_eq!(shown.glyph(), before);
}

#[test]
fn a_view_without_a_header_has_no_glyph() {
    assert_eq!(ViewModel::Unsupported.glyph(), None);
    let mut view = ViewModel::Unsupported;
    view.set_glyph(Glyph {
        state: GlyphState::Working,
        count: 4,
    });
    assert_eq!(view, ViewModel::Unsupported);
}

// --- the glyph's redraw -----------------------------------------------------

fn waiting_of(rig: &Rig) -> Option<Glyph> {
    rig.view().glyph()
}

#[test]
fn a_mark_that_changes_on_the_memo_list_draws_one_partial() {
    let mut rig = home_with(on(), vec![queued_entry(1), queued_entry(2)]);
    rig.send(600, Event::Net(NetEvent::JoinFailed(JoinError::Timeout)));
    rig.long(Button::B, 1_000);
    rig.long(Button::B, 2_000);
    assert_eq!(rig.app.screen(), Screen::Memos);
    let entries = |second: StoredState| vec![queued_entry(1), entry(2, second)];

    let fx = rig.store(3_000, StoreEvent::TxStates(entries(StoredState::Queued)));
    assert_eq!(Rig::renders(&fx), 0, "the same states");
    let fx = rig.store(3_100, StoreEvent::TxStates(entries(StoredState::NoSpeech)));
    assert_eq!(
        Rig::renders(&fx),
        1,
        "no speech: the square becomes the mark"
    );
    assert_eq!(
        memos_marks(&rig),
        [(3, Mark::None), (2, Mark::NoSpeech), (1, Mark::Pending)]
    );
    let fx = rig.store(
        3_200,
        StoreEvent::TxStates(entries(StoredState::Failed(Reason::TooLarge))),
    );
    assert_eq!(Rig::renders(&fx), 1);
}

#[test]
fn standby_carries_the_queue_count_only_while_transcription_is_on() {
    let standby_count = |tx: TxBoot| {
        let mut rig = home_with(tx, vec![queued_entry(1), queued_entry(2)]);
        rig.send(600, Event::Net(NetEvent::JoinFailed(JoinError::Timeout)));
        rig.advance_to(1_000 + crate::params::P_SLEEP_LIST.get());
        assert_eq!(rig.app.screen(), Screen::Standby);
        match rig.view() {
            ViewModel::Standby(view) => view.to_transcribe,
            other => panic!("Standby expected, got {other:?}"),
        }
    };
    assert_eq!(standby_count(on()), 2);
    assert_eq!(standby_count(off()), 0);
}

#[test]
fn the_state_word_of_an_open_detail_draws_one_partial_when_it_changes() {
    let (mut rig, _) = detail_of(vec![entry(3, StoredState::Failed(Reason::TooLarge))]);
    let at = |rig: &mut Rig, t, state| rig.store(t, StoreEvent::TxStates(vec![entry(3, state)]));
    let fx = at(&mut rig, 4_000, StoredState::Failed(Reason::TooLarge));
    assert_eq!(Rig::renders(&fx), 0, "the same word");
    let fx = at(&mut rig, 4_100, StoredState::NoSpeech);
    assert_eq!(Rig::renders(&fx), 1, "Failed: … to No speech");
    match rig.view() {
        ViewModel::MemoDetail(view) => {
            assert_eq!(view.preview, Preview::State(MemoState::NoSpeech));
        }
        other => panic!("the detail is expected, got {other:?}"),
    }
}

#[test]
fn a_change_of_the_glyph_alone_draws_one_partial_and_nothing_else_does() {
    let mut rig = home_with(on(), vec![]);
    rig.send(600, Event::Net(NetEvent::JoinFailed(JoinError::Timeout)));
    assert_eq!(waiting_of(&rig), Some(Glyph::ABSENT));

    let fx = rig.store(2_000, StoreEvent::TxStates(vec![queued_entry(1)]));
    assert_eq!(Rig::renders(&fx), 1, "absent to waiting");
    assert_eq!(waiting_of(&rig).map(|g| g.count), Some(1));

    let fx = rig.store(2_100, StoreEvent::TxStates(vec![queued_entry(1)]));
    assert_eq!(Rig::renders(&fx), 0, "the same state and count");

    let fx = rig.store(
        2_200,
        StoreEvent::TxStates(vec![queued_entry(1), queued_entry(2)]),
    );
    assert_eq!(Rig::renders(&fx), 1, "the count");

    let fx = rig.store(2_300, StoreEvent::TxStates(vec![]));
    assert_eq!(Rig::renders(&fx), 1, "waiting to absent");
}

#[test]
fn a_count_that_is_not_drawn_changes_nothing() {
    let mut rig = home_with(on(), vec![queued_entry(1)]);
    rig.send(600, Event::Net(NetEvent::JoinFailed(JoinError::Timeout)));
    let fx = rig.store(
        2_000,
        StoreEvent::TxStates(vec![entry(1, StoredState::NoSpeech)]),
    );
    assert_eq!(Rig::renders(&fx), 1, "waiting to absent");
    let fx = rig.store(
        2_100,
        StoreEvent::TxStates(vec![
            entry(1, StoredState::NoSpeech),
            entry(2, StoredState::Failed(Reason::RejectedAudio)),
        ]),
    );
    assert_eq!(Rig::renders(&fx), 0, "failed and no speech show nothing");
}

#[test]
fn the_glyph_rides_the_next_tick_of_a_capture_and_is_never_drawn_alone_in_standby() {
    let mut rig = super::navigation::recording();
    rig.app.set_transcription(on());
    let fx = rig.store(3_600, StoreEvent::TxStates(vec![queued_entry(1)]));
    assert_eq!(Rig::renders(&fx), 0, "the capture's tick draws it");
    let glyph = match rig.view() {
        ViewModel::Recording(view) => view.glyph,
        other => panic!("Recording expected, got {other:?}"),
    };
    assert_eq!((glyph.state, glyph.count), (GlyphState::Waiting, 1));

    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_transcription(on());
    rig.advance_to(1_000 + crate::params::P_SLEEP_LIST.get());
    assert_eq!(rig.app.screen(), Screen::Standby);
    let fx = rig.store(60_000, StoreEvent::TxStates(vec![queued_entry(1)]));
    assert_eq!(Rig::renders(&fx), 0, "no header to draw it in");
}

#[test]
fn a_glyph_change_during_playback_waits_for_the_next_tick_and_while_paused_draws() {
    let mut rig = super::playback::playing();
    rig.app.set_transcription(on());
    let fx = rig.store(3_700, StoreEvent::TxStates(vec![queued_entry(1)]));
    assert_eq!(Rig::renders(&fx), 0, "the playback tick draws it");
    rig.long(Button::B, 4_000);
    let fx = rig.store(5_000, StoreEvent::TxStates(vec![]));
    assert_eq!(Rig::renders(&fx), 1, "paused: nothing else will");
}

// --- the memo list -------------------------------------------------------------------------

#[test]
fn the_list_marks_follow_the_memo_states() {
    let mut rig = home_with(
        on(),
        vec![
            queued_entry(1),
            entry(2, StoredState::Failed(Reason::TooLarge)),
            done_entry(3),
        ],
    );
    rig.send(600, Event::Net(NetEvent::JoinFailed(JoinError::Timeout)));
    rig.long(Button::B, 1_000);
    rig.long(Button::B, 2_000);
    assert_eq!(
        memos_marks(&rig),
        [(3, Mark::None), (2, Mark::Failed), (1, Mark::Pending)]
    );
}

#[test]
fn a_no_speech_memo_has_its_own_mark_and_an_unknown_one_none() {
    let mut rig = home_with(on(), vec![entry(2, StoredState::NoSpeech)]);
    rig.send(600, Event::Net(NetEvent::JoinFailed(JoinError::Timeout)));
    rig.long(Button::B, 1_000);
    rig.long(Button::B, 2_000);
    assert_eq!(
        memos_marks(&rig),
        [(3, Mark::None), (2, Mark::NoSpeech), (1, Mark::None)]
    );
}

#[test]
fn the_mark_of_every_memo_state() {
    use MemoState::{Done, Failed, NoSpeech, NotQueued, Queued, Working};
    let table = [
        (NotQueued, Mark::None),
        (Done, Mark::None),
        (Queued, Mark::Pending),
        (Working, Mark::Pending),
        (Failed(Reason::BadAnswer), Mark::Failed),
        (NoSpeech, Mark::NoSpeech),
    ];
    for (state, mark) in table {
        assert_eq!(Mark::of(state), mark, "{state:?}");
    }
}

// --- the memo detail's preview -------------------------------------------------------------

#[test]
fn a_done_memo_asks_the_store_for_its_preview_once_and_shows_it() {
    let (mut rig, fx) = detail_of(vec![done_entry(3)]);
    assert_eq!(preview_requests(&fx), [id(3)]);
    assert_eq!(
        detail_view(&rig).preview,
        Preview::State(MemoState::Done),
        "until the text is here the word says so"
    );
    let fx = excerpt(&mut rig, 3_200, 3, "Buy milk and call the dentist.");
    assert!(
        Rig::renders(&fx) > 0,
        "the detail is drawn again with the text"
    );
    match detail_view(&rig).preview {
        Preview::Text(shown) => assert_eq!(shown.as_str(), "Buy milk and call the dentist."),
        other => panic!("the text is expected, got {other:?}"),
    }
}

#[test]
fn the_preview_is_asked_before_the_recording_is_opened_so_the_first_frame_has_the_text() {
    let mut rig = home_with(on(), vec![done_entry(3)]);
    rig.send(600, Event::Net(NetEvent::JoinFailed(JoinError::Timeout)));
    rig.long(Button::B, 700);
    rig.long(Button::B, 1_600);
    let fx = rig.hold(Button::B, 2_500);
    let order: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Tx(TxStore::Preview(_))) => Some("preview"),
            Effect::Store(StoreCmd::OpenPlayback(_)) => Some("open"),
            _ => None,
        })
        .collect();
    assert_eq!(
        order,
        ["preview", "open"],
        "the store answers in this order"
    );
    excerpt(&mut rig, 2_700, 3, "Buy milk.");
    assert_eq!(
        rig.app.screen(),
        Screen::PlayStarting,
        "no frame for the text yet"
    );
    let fx = rig.store(
        3_100,
        StoreEvent::PlaybackReady {
            id: id(3),
            duration_secs: 20,
        },
    );
    assert!(preview_requests(&fx).is_empty(), "nothing is asked twice");
    assert!(matches!(detail_view(&rig).preview, Preview::Text(_)));
}

#[test]
fn a_preview_that_could_not_be_read_says_done() {
    let (mut rig, _) = detail_of(vec![done_entry(3)]);
    excerpt(&mut rig, 3_200, 3, "");
    assert_eq!(detail_view(&rig).preview, Preview::State(MemoState::Done));
}

#[test]
fn a_memo_without_a_transcript_shows_its_state_and_asks_for_nothing() {
    for (entries, state) in [
        (Vec::new(), MemoState::NotQueued),
        (vec![queued_entry(3)], MemoState::Queued),
        (vec![entry(3, StoredState::NoSpeech)], MemoState::NoSpeech),
        (
            vec![entry(3, StoredState::Failed(Reason::RejectedAudio))],
            MemoState::Failed(Reason::RejectedAudio),
        ),
    ] {
        let (rig, fx) = detail_of(entries);
        assert!(preview_requests(&fx).is_empty(), "{state:?}");
        assert_eq!(detail_view(&rig).preview, Preview::State(state));
    }
}

#[test]
fn the_text_of_another_memo_is_never_shown() {
    let (mut rig, _) = detail_of(vec![done_entry(3), done_entry(2)]);
    let fx = excerpt(&mut rig, 3_200, 2, "The other memo.");
    assert_eq!(detail_view(&rig).preview, Preview::State(MemoState::Done));
    assert_eq!(Rig::renders(&fx), 0, "nothing on show changed");
}

#[test]
fn a_transcript_that_arrives_while_the_detail_is_open_is_read() {
    let mut rig = running(&[3]);
    rig.long(Button::B, 5_000);
    rig.long(Button::B, 6_000);
    rig.hold(Button::B, 7_000);
    let fx = rig.store(
        7_600,
        StoreEvent::PlaybackReady {
            id: id(3),
            duration_secs: 20,
        },
    );
    assert_eq!(rig.app.screen(), Screen::MemoDetail);
    assert!(preview_requests(&fx).is_empty(), "nothing to read yet");
    assert_eq!(
        detail_view(&rig).preview,
        Preview::State(MemoState::Working)
    );
    rig.send(8_000, answer(3, text("First words.")));
    let fx = rig.store(8_100, StoreEvent::TranscriptWritten(id(3)));
    assert_eq!(preview_requests(&fx), [id(3)]);
    excerpt(&mut rig, 8_200, 3, "First words.");
    assert!(matches!(detail_view(&rig).preview, Preview::Text(_)));
}

#[test]
fn a_new_transcript_replaces_a_held_preview() {
    let (mut rig, _) = detail_of(vec![done_entry(3)]);
    excerpt(&mut rig, 3_200, 3, "Old text.");
    let fx = rig.store(3_300, StoreEvent::TranscriptWritten(id(3)));
    assert_eq!(preview_requests(&fx), [id(3)]);
    assert_eq!(
        detail_view(&rig).preview,
        Preview::State(MemoState::Done),
        "the old text is not shown for the new transcript"
    );
}

#[test]
fn the_view_and_the_event_print_no_transcript() {
    let (mut rig, _) = detail_of(vec![done_entry(3)]);
    let event = StoreEvent::Preview(id(3), Excerpt::new("secret words"));
    assert!(!format!("{event:?}").contains("secret"));
    rig.store(3_200, event);
    assert!(!format!("{:?}", rig.view()).contains("secret"));
}

// --- the upload's progress (nothing shows it) ------------------------------------

#[test]
fn the_progress_of_an_upload_draws_nothing() {
    let mut rig = running(&[3]);
    for percent in [40, 100] {
        let fx = rig.send(
            4_100 + u64::from(percent),
            Event::Tx(TxEvent::Progress { id: id(3), percent }),
        );
        assert!(fx.is_empty(), "{percent} %: {fx:?}");
    }
}

// --- the Settings rows ---------------------------------------------------------------------

fn settings_rows(rig: &Rig) -> Vec<(SettingKey, SettingValue)> {
    match rig.view() {
        ViewModel::Settings(view) => view.rows.into_iter().map(|r| (r.key, r.value)).collect(),
        other => panic!("Settings expected, got {other:?}"),
    }
}

fn on_settings(tx: TxBoot) -> Rig {
    let mut rig = home_with(tx, Vec::new());
    rig.send(600, Event::Net(NetEvent::JoinFailed(JoinError::Timeout)));
    rig.chord_long(1_000);
    assert_eq!(rig.app.screen(), Screen::SETTINGS);
    rig
}

/// The value of `key` at `level`, as the level would show it.
fn row_value(rig: &Rig, level: SettingsLevel, key: SettingKey) -> SettingValue {
    let view = rig.app.settings_view(level);
    let row = view.rows.into_iter().find(|row| row.key == key);
    row.expect("the row is at that level").value
}

#[test]
fn transcribe_is_on_the_top_level_and_the_key_under_advanced() {
    let rig = on_settings(on());
    let keys: Vec<_> = settings_rows(&rig).iter().map(|(key, _)| *key).collect();
    assert!(keys.contains(&SettingKey::Transcribe));
    assert!(
        !keys.contains(&SettingKey::ApiKey),
        "the key is not on the top level"
    );
    assert_eq!(
        row_value(&rig, SettingsLevel::Top, SettingKey::Transcribe),
        SettingValue::Toggle(true)
    );
    assert_eq!(key_row(&rig), SettingValue::Key(KeyState::Set));
}

#[test]
fn the_rows_show_off_and_a_missing_key() {
    let rig = on_settings(off());
    assert_eq!(
        row_value(&rig, SettingsLevel::Top, SettingKey::Transcribe),
        SettingValue::Toggle(false)
    );
    assert_eq!(key_row(&rig), SettingValue::Key(KeyState::NotSet));
}

fn key_row(rig: &Rig) -> SettingValue {
    row_value(rig, SettingsLevel::Advanced, SettingKey::ApiKey)
}

#[test]
fn the_key_row_follows_the_pending_problem_a_saved_key_and_a_removed_one() {
    let mut rig = on_settings(TxBoot {
        problem: Some(Problem::NoCredit),
        ..on()
    });
    assert_eq!(key_row(&rig), SettingValue::Key(KeyState::NoCredit));

    let change = |ticket, change| {
        Event::Web(WebEvent::Settings {
            ticket: Ticket::new(ticket),
            change,
        })
    };
    let key = SettingsChange::SetApiKey(validate_key("sk-new-key").expect("valid"));
    rig.send(3_000, change(1, key));
    rig.send(3_100, Event::SettingsWritten(Ok(())));
    assert_eq!(key_row(&rig), SettingValue::Key(KeyState::Set));
    assert!(
        !format!("{:?}", rig.view()).contains("sk-new-key"),
        "the key is never in a view"
    );

    rig.send(4_000, change(2, SettingsChange::RemoveApiKey));
    rig.send(4_100, Event::SettingsWritten(Ok(())));
    assert_eq!(key_row(&rig), SettingValue::Key(KeyState::NotSet));

    rig.send(5_000, change(3, SettingsChange::Transcribe(false)));
    rig.send(5_100, Event::SettingsWritten(Ok(())));
    assert_eq!(
        row_value(&rig, SettingsLevel::Top, SettingKey::Transcribe),
        SettingValue::Toggle(false)
    );
}

#[test]
fn the_rows_are_reachable_with_the_cursor_and_do_nothing_on_b_long() {
    let mut rig = on_settings(on());
    let mut t = 2_000;
    let transcribe = settings_rows(&rig)
        .iter()
        .position(|(key, _)| *key == SettingKey::Transcribe)
        .expect("the row");
    for _ in 0..transcribe {
        rig.short(Button::B, t);
        t += 400;
    }
    let before = rig.effects.len();
    rig.long(Button::B, t);
    let persisted = rig.effects[before..]
        .iter()
        .any(|e| matches!(e, Effect::PersistSettings(_)));
    assert!(!persisted, "the row has no action of its own");
    assert_eq!(rig.app.toast(), None);
}

// --- the status ----------------------------------------------------------------------------

#[test]
fn a_queued_memo_not_tried_yet_names_no_reason_whatever_the_last_failure_was() {
    // the failure of memo 3's try is the step's newest, not memo 1's own
    let mut rig = running(&[1, 2, 3]);
    rig.send(
        5_000,
        answer(3, Outcome::Transient(Transient::http(503, None))),
    );
    assert_eq!(
        rig.app.tx_status().last_failure.map(|f| f.class),
        Some(FailureClass::Retry(Class::http(503)))
    );
    assert_eq!(rig.app.tx_retry_class(id(1)), None, "memo 1 was not tried");
}

#[test]
fn the_status_counts_the_states_and_remembers_the_last_done_and_failure() {
    let mut rig = running(&[1, 2, 3]);
    let fresh = rig.app.tx_status();
    assert!(fresh.transcribe);
    assert_eq!(fresh.key, KeyState::Set);
    assert_eq!(fresh.counts.pending(), 3);
    assert_eq!(fresh.last_done, None);
    assert_eq!(fresh.last_failure, None);

    rig.send(
        5_000,
        answer(3, Outcome::Transient(Transient::http(503, None))),
    );
    let failed = rig.app.tx_status().last_failure.expect("a failure");
    assert_eq!(failed.class, FailureClass::Retry(Class::http(503)));
    assert!(failed.at.is_some());
}

#[test]
fn the_status_names_why_the_last_trigger_did_nothing() {
    let mut rig = home_with(on(), vec![queued_entry(2)]);
    rig.send(600, Event::Net(NetEvent::JoinFailed(JoinError::Timeout)));
    assert_eq!(rig.app.tx_status().last_skip, None);
    let off = home_with(off(), vec![queued_entry(2)]);
    let status = off.app.tx_status();
    assert!(!status.transcribe);
    assert_eq!(status.key, KeyState::NotSet);
    assert_eq!(status.last_skip, Some(SkipReason::Off));
}
