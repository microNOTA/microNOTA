// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Transcription in the application: the queue and the triggers, the session's effects, the
//! radio shared with web mode, deletes, the battery and the settings.

use core::net::Ipv4Addr;

use super::*;
use crate::recording::CaptureEnd;
use crate::settings::{validate_key, SettingsChange, Ssid};
use crate::transcribe::answer::{KeyOutcome, Outcome, Problem};
use crate::transcribe::queue::Entry;
use crate::transcribe::session::{EndReason, SkipReason, TriggerKind, TxCmd, TxStore};
use crate::transcribe::state::{MemoState, Reason, StateFile, Stored, StoredState};
use crate::view::ToastKind;
use crate::web::{NetCmd, NetEvent, Ticket, WebEvent, WebReply, WebState};

const UTC: i64 = 1_790_000_000;

pub(super) fn on() -> TxBoot {
    TxBoot {
        transcribe: true,
        key_set: true,
        problem: None,
        cooldown_until: None,
    }
}

pub(super) fn joined() -> NetEvent {
    NetEvent::Joined {
        ip: Ipv4Addr::new(192, 168, 1, 20),
        ssid: Ssid::parse("Home").expect("ssid"),
    }
}

pub(super) fn queued_entry(n: u32) -> Entry {
    Entry {
        id: id(n),
        state_file: StateFile::Present(Stored::new(StoredState::Queued, None, "")),
        has_transcript: false,
    }
}

pub(super) fn answer(n: u32, outcome: Outcome) -> Event {
    Event::Tx(TxEvent::Answer {
        id: id(n),
        part: 0,
        parts: 1,
        outcome,
        usage: crate::usage::Usage::ZERO,
    })
}

pub(super) fn text(t: &str) -> Outcome {
    Outcome::Text(t.to_string())
}

fn net_cmds(fx: &[Effect]) -> Vec<NetCmd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Net(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

fn tx_cmds(fx: &[Effect]) -> Vec<TxCmd> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Tx(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

fn position(fx: &[Effect], wanted: impl Fn(&Effect) -> bool) -> Option<usize> {
    fx.iter().position(wanted)
}

fn is_mark(e: &Effect) -> bool {
    matches!(e, Effect::Store(StoreCmd::Tx(TxStore::Mark(..))))
}

/// A recording kept at `t`, as `capture_finished` hands it over: queued, then the trigger.
fn kept(rig: &mut Rig, t: u64, n: u32, fx: &mut Vec<Effect>) {
    if rig.app.tx_recording_kept(at(t), id(n), fx) {
        rig.app.tx_recording_trigger(at(t), fx);
    }
}

fn upload(n: u32, part: u32) -> TxCmd {
    TxCmd::Upload { id: id(n), part }
}

/// A rig after the boot with the memos `queued` waiting on the card (newest `newest`), Home on
/// show, nothing sent yet. The effects of the list that arrived are returned too.
fn boot_with(tx: TxBoot, queued: &[u32], newest: u32) -> (Rig, Vec<Effect>) {
    let entries = queued.iter().copied().map(queued_entry).collect();
    boot_entries(tx, entries, newest)
}

/// As [`boot_with`], the card's memo states given as they are.
fn boot_entries(tx: TxBoot, entries: Vec<Entry>, newest: u32) -> (Rig, Vec<Effect>) {
    let mut rig = Rig::new(boot());
    // these tests are about transcription: organising has its own (`tests/org.rs`)
    rig.app.set_organise(false);
    rig.app.set_transcription(tx);
    rig.app.set_utc(Some(UnixSecs::new(UTC)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(entries));
    let ids: Vec<_> = (1..=newest).rev().map(id).collect();
    let fx = rig.store(500, StoreEvent::ListLoaded { ids });
    rig.deliver_meta(510);
    (rig, fx)
}

/// A session over the home network: the join, the clock sync and the first upload.
pub(super) fn running(queued: &[u32]) -> Rig {
    let (mut rig, fx) = boot_with(on(), queued, queued.iter().copied().max().unwrap_or(1));
    assert_eq!(net_cmds(&fx).len(), 1, "the wake trigger started the join");
    rig.send(3_500, Event::Net(joined()));
    rig.send(4_000, Event::Net(NetEvent::Sync(Ok(()))));
    rig
}

// --- the queue and the triggers ---------------------------------------------------------------

#[test]
fn a_kept_recording_is_queued_before_the_list_reloads_and_starts_a_session() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC)));
    rig.long(Button::A, 2_000);
    rig.store(
        2_850,
        StoreEvent::CaptureReady {
            id: id(4),
            started_at: Some(UnixSecs::new(UTC)),
            free_bytes: 1 << 30,
        },
    );
    rig.audio(2_950, AudioEvent::CaptureStarted);
    let fx = rig.audio(
        9_000,
        AudioEvent::CaptureFinished {
            id: id(4),
            samples: 16_000 * 6,
            end: CaptureEnd::User,
            kept: true,
        },
    );
    let mark = position(&fx, is_mark).expect("a state line");
    let load = position(&fx, |e| {
        matches!(e, Effect::Store(StoreCmd::LoadList { .. }))
    })
    .expect("the list reloads");
    assert!(mark < load, "the card learns it before the rescan");
    let Effect::Store(StoreCmd::Tx(TxStore::Mark(marked, line))) = &fx[mark] else {
        unreachable!("is_mark")
    };
    assert_eq!((*marked, line.state()), (id(4), StoredState::Queued));
    assert!(net_cmds(&fx).is_empty(), "the list comes first: {fx:?}");
    assert_eq!(rig.app.tx().queue().state(id(4)), MemoState::Queued);
    let fx = rig.store(
        9_010,
        StoreEvent::ListLoaded {
            ids: (1..=4).rev().map(id).collect(),
        },
    );
    let render = position(&fx, |e| *e == Effect::Render).expect("Home is drawn");
    let join = position(&fx, |e| matches!(e, Effect::Net(NetCmd::StartSync { .. })))
        .expect("the sync starts");
    assert!(render < join, "Home's frame goes first");
    assert_eq!(
        net_cmds(&fx),
        [NetCmd::StartSync { networks: home() }],
        "the sync starts with the saved networks"
    );
}

#[test]
fn a_lost_card_after_a_kept_recording_drops_the_session_trigger_once() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC)));
    let mut fx = Vec::new();
    kept(&mut rig, 2_100, 4, &mut fx);
    let fx = rig.store(9_010, StoreEvent::NoCard);
    assert!(net_cmds(&fx).is_empty(), "no card, no upload");
    let fx = rig.store(
        9_500,
        StoreEvent::ListLoaded {
            ids: vec![id(3), id(2), id(1)],
        },
    );
    assert!(net_cmds(&fx).is_empty(), "the trigger does not fire later");
}

#[test]
fn with_the_station_up_the_upload_follows_the_list_request_of_the_new_memo() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC)));
    rig.chord_short(1_500);
    rig.send(2_000, Event::Net(joined()));
    rig.send(2_500, Event::Net(NetEvent::Sync(Ok(()))));
    rig.short(Button::B, 3_000);
    rig.long(Button::A, 4_000);
    rig.store(
        4_850,
        StoreEvent::CaptureReady {
            id: id(4),
            started_at: Some(UnixSecs::new(UTC)),
            free_bytes: 1 << 30,
        },
    );
    rig.audio(4_950, AudioEvent::CaptureStarted);
    let fx = rig.audio(
        11_000,
        AudioEvent::CaptureFinished {
            id: id(4),
            samples: 16_000 * 6,
            end: CaptureEnd::User,
            kept: true,
        },
    );
    let mark = position(&fx, is_mark).expect("a state line");
    let load = position(&fx, |e| {
        matches!(e, Effect::Store(StoreCmd::LoadList { .. }))
    })
    .expect("the list reloads");
    assert!(mark < load, "the card learns it before the rescan");
    assert!(
        tx_cmds(&fx).is_empty(),
        "no upload before the rescan: {fx:?}"
    );
    let fx = rig.store(
        11_010,
        StoreEvent::ListLoaded {
            ids: (1..=4).rev().map(id).collect(),
        },
    );
    let render = position(&fx, |e| *e == Effect::Render).expect("Home is drawn");
    let begin =
        position(&fx, |e| matches!(e, Effect::Tx(TxCmd::Begin))).expect("the session starts");
    let sent = position(&fx, |e| matches!(e, Effect::Tx(TxCmd::Upload { .. }))).expect("an upload");
    assert!(
        render < begin && begin < sent,
        "the store finds the file only after the rescan: it was marked FileMissing"
    );
    assert_eq!(
        tx_cmds(&fx),
        [TxCmd::Begin, super::product_hints(), upload(4, 0)]
    );
}

#[test]
fn a_recording_is_not_queued_with_transcribe_off() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.long(Button::A, 2_000);
    rig.store(
        2_850,
        StoreEvent::CaptureReady {
            id: id(4),
            started_at: None,
            free_bytes: 1 << 30,
        },
    );
    rig.audio(2_950, AudioEvent::CaptureStarted);
    let fx = rig.audio(
        9_000,
        AudioEvent::CaptureFinished {
            id: id(4),
            samples: 16_000 * 6,
            end: CaptureEnd::User,
            kept: true,
        },
    );
    assert!(position(&fx, is_mark).is_none() && net_cmds(&fx).is_empty());
    assert_eq!(rig.app.tx().queue().state(id(4)), MemoState::NotQueued);
}

#[test]
fn a_memo_is_queued_without_a_key_but_no_session_starts() {
    let mut rig = Rig::with_list(3, 1_000);
    rig.app.set_transcription(TxBoot {
        key_set: false,
        ..on()
    });
    let mut fx = Vec::new();
    kept(&mut rig, 2_100, 4, &mut fx);
    assert!(position(&fx, is_mark).is_some(), "queued anyway");
    assert!(net_cmds(&fx).is_empty(), "no key, no session");
    assert_eq!(
        rig.app.tx().last_skip(),
        Some(crate::transcribe::session::SkipReason::NoKey)
    );
}

#[test]
fn a_wake_with_a_queued_memo_starts_a_session_after_the_first_home_frame() {
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC)));
    let fx = rig.start(0);
    assert!(net_cmds(&fx).is_empty(), "nothing is sent before the list");
    rig.store(400, StoreEvent::TxStates(vec![queued_entry(2)]));
    let fx = rig.store(
        500,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    assert_eq!(rig.app.screen(), Screen::Home);
    let render = position(&fx, |e| *e == Effect::Render).expect("the first Home frame");
    let join = position(&fx, |e| matches!(e, Effect::Net(NetCmd::StartSync { .. })))
        .expect("the sync starts");
    assert!(render < join, "the picture goes first");
    let again = rig.store(
        600,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    assert!(net_cmds(&again).is_empty(), "the wake trigger fires once");
}

#[test]
fn a_wake_with_nothing_queued_does_not_touch_the_radio() {
    let (_, fx) = boot_with(on(), &[], 2);
    assert!(net_cmds(&fx).is_empty());
}

#[test]
fn a_wake_into_a_recording_does_not_trigger() {
    let mut info = boot();
    info.wake = Wake::Record;
    let mut rig = Rig::new(info);
    rig.app.set_transcription(on());
    rig.start(0);
    rig.store(100, StoreEvent::TxStates(vec![queued_entry(2)]));
    let fx = rig.store(
        200,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    assert!(net_cmds(&fx).is_empty(), "A long records first");
}

#[test]
fn the_wake_trigger_is_ignored_with_transcribe_off_and_the_memo_waits() {
    let (rig, fx) = boot_with(TxBoot::default(), &[2], 2);
    assert!(net_cmds(&fx).is_empty());
    assert_eq!(rig.app.tx().queue().state(id(2)), MemoState::Queued);
}

// --- the session's effects ----------------------------------------------------------------

#[test]
fn a_session_joins_syncs_the_clock_uploads_stores_and_lets_the_radio_go() {
    let (mut rig, _) = boot_with(on(), &[2], 2);
    let fx = rig.send(3_500, Event::Net(joined()));
    assert_eq!(
        net_cmds(&fx),
        [NetCmd::SyncClock],
        "the clock is synced first"
    );
    let fx = rig.send(4_000, Event::Net(NetEvent::Sync(Ok(()))));
    assert_eq!(
        tx_cmds(&fx),
        [TxCmd::Begin, super::product_hints(), upload(2, 0)]
    );
    let fx = rig.send(8_000, answer(2, text("hello world")));
    assert_eq!(
        fx,
        [
            Effect::Store(StoreCmd::Stats(StatsStore::Stamp(
                crate::stats::SyncKind::Tx,
                UnixSecs::new(UTC + 8)
            ))),
            Effect::Store(StoreCmd::Tx(TxStore::WriteTranscript(
                id(2),
                "hello world".into()
            )))
        ]
    );
    let fx = rig.store(8_100, StoreEvent::TranscriptWritten(id(2)));
    assert!(position(&fx, is_mark).is_some());
    assert_eq!(tx_cmds(&fx), [TxCmd::End]);
    let fx = rig.send(8_200, Event::Tx(TxEvent::Ended));
    assert_eq!(net_cmds(&fx), [NetCmd::Stop], "the session ends the radio");
    assert_eq!(rig.app.tx().queue().state(id(2)), MemoState::Done);
}

#[test]
fn a_failed_join_asks_the_firmware_to_remember_the_cooldown_and_stops_the_radio() {
    let (mut rig, _) = boot_with(on(), &[2], 2);
    let fx = rig.send(
        18_000,
        Event::Net(NetEvent::JoinFailed(crate::web::JoinError::Timeout)),
    );
    assert!(has(
        &fx,
        &Effect::TxCooldown(UnixSecs::new(
            UTC + 18 + i64::try_from(crate::params::P_TX_JOIN_COOLDOWN.get() / 1000).unwrap()
        ))
    ));
    assert_eq!(net_cmds(&fx), [NetCmd::Stop]);
}

#[test]
fn a_service_problem_is_stored_toasted_once_and_stops_the_queue() {
    let mut rig = running(&[2]);
    let fx = rig.send(
        7_000,
        answer(2, Outcome::ServiceProblem(Problem::KeyRejected)),
    );
    assert!(has(
        &fx,
        &Effect::PersistSettings(SettingsChange::TxProblem(Some(Problem::KeyRejected)))
    ));
    assert_eq!(tx_cmds(&fx), [TxCmd::End]);
    assert_eq!(rig.app.toast(), Some(&ToastKind::TxKeyRejected));
    assert_eq!(
        rig.app.tx_config().problem,
        Some(Problem::KeyRejected),
        "no new session starts meanwhile"
    );
    rig.send(7_100, Event::SettingsWritten(Ok(())));
    rig.send(7_200, Event::Tx(TxEvent::Ended));
    let again = rig.store(
        7_300,
        StoreEvent::ListLoaded {
            ids: vec![id(2), id(1)],
        },
    );
    assert!(net_cmds(&again).is_empty());
    let mut fx = Vec::new();
    kept(&mut rig, 7_400, 5, &mut fx);
    assert!(net_cmds(&fx).is_empty(), "nothing is sent");
}

#[test]
fn a_new_key_clears_the_problem_and_resumes_the_queue() {
    let (mut rig, _) = boot_with(
        TxBoot {
            problem: Some(Problem::NoCredit),
            ..on()
        },
        &[2],
        2,
    );
    let key = SettingsChange::SetApiKey(validate_key("sk-new-key").expect("valid"));
    rig.send(
        1_000,
        Event::Web(WebEvent::Settings {
            ticket: Ticket::new(1),
            change: key,
        }),
    );
    let fx = rig.send(1_100, Event::SettingsWritten(Ok(())));
    assert_eq!(rig.app.tx_config().problem, None);
    assert_eq!(
        net_cmds(&fx),
        [NetCmd::StartSync { networks: home() }],
        "a new key resumes"
    );
}

#[test]
fn turning_transcribe_off_ends_the_session_after_the_current_memo() {
    let mut rig = running(&[3, 2]);
    let off = SettingsChange::Transcribe(false);
    rig.send(
        5_000,
        Event::Web(WebEvent::Settings {
            ticket: Ticket::new(1),
            change: off,
        }),
    );
    rig.send(5_100, Event::SettingsWritten(Ok(())));
    assert!(!rig.app.tx_config().transcribe);
    let fx = rig.send(6_000, answer(3, Outcome::NoSpeech));
    assert_eq!(tx_cmds(&fx), [TxCmd::End], "no request for memo 2");
    assert_eq!(rig.app.tx().queue().state(id(2)), MemoState::Queued);
}

#[test]
fn a_low_battery_ends_the_session_after_the_current_memo() {
    let mut rig = running(&[3, 2]);
    rig.send(5_000, Event::BatterySamples(vec![1_800; 21]));
    assert!(
        rig.app.battery().percent() < Some(crate::params::P_TX_BAT_MIN),
        "the samples are low"
    );
    let fx = rig.send(6_000, answer(3, Outcome::NoSpeech));
    assert_eq!(tx_cmds(&fx), [TxCmd::End], "the session ends");
}

#[test]
fn a_retry_wait_is_no_deadline_of_the_application_and_the_session_ends() {
    // nothing else is due, so nothing waits for the retry and no timer is armed
    let mut rig = running(&[2]);
    let transient = Outcome::Transient(crate::transcribe::answer::Transient::http(
        503,
        Some(Millis::from_secs(2)),
    ));
    let fx = rig.send(7_000, answer(2, transient));
    assert_eq!(tx_cmds(&fx), [TxCmd::End]);
    assert_eq!(rig.app.tx().next_deadline(), None);
    let before = rig.effects.len();
    rig.advance_to(20_000);
    assert!(
        tx_cmds(&rig.effects[before..]).is_empty(),
        "no request: the next wake tries it"
    );
}

// --- delete -----------------------------------------------------------------------------------

#[test]
fn deleting_the_memo_that_is_sent_cancels_the_upload_and_drops_its_answer() {
    let mut rig = running(&[2]);
    let fx = rig.send(
        6_000,
        Event::Web(WebEvent::DeleteRequested {
            ticket: Ticket::new(9),
            id: id(2),
        }),
    );
    let cancel = position(&fx, |e| *e == Effect::Tx(TxCmd::Cancel(id(2)))).expect("the cancel");
    let delete =
        position(&fx, |e| *e == Effect::Store(StoreCmd::Delete(id(2)))).expect("the delete");
    assert!(cancel < delete);
    let fx = rig.send(6_100, answer(2, text("never stored")));
    assert!(
        position(&fx, |e| matches!(e, Effect::Store(StoreCmd::Tx(_)))).is_none(),
        "a late answer is dropped"
    );
    assert_eq!(rig.app.tx().queue().state(id(2)), MemoState::NotQueued);
}

#[test]
fn a_delete_of_a_memo_that_is_not_sent_leaves_the_session_alone() {
    let mut rig = running(&[3, 2]);
    let fx = rig.send(
        6_000,
        Event::Web(WebEvent::DeleteRequested {
            ticket: Ticket::new(9),
            id: id(2),
        }),
    );
    assert!(tx_cmds(&fx).is_empty());
    assert_eq!(rig.app.tx().queue().state(id(2)), MemoState::NotQueued);
    assert_eq!(rig.app.tx().sending(), Some(id(3)));
}

// --- the page's queue actions -----------------------------------------

fn entry(n: u32, state: Option<StoredState>, has_transcript: bool) -> Entry {
    Entry {
        id: id(n),
        state_file: state.map_or(StateFile::Absent, |s| {
            StateFile::Present(Stored::new(s, None, ""))
        }),
        has_transcript,
    }
}

/// Memo 1 done, 2 failed, 3 no speech, 4 and 5 not queued, 6 queued; transcription is on and no
/// session runs (the cooldown keeps the wake trigger quiet).
fn mixed() -> Rig {
    let entries = vec![
        entry(1, Some(StoredState::Done), true),
        entry(2, Some(StoredState::Failed(Reason::RejectedAudio)), false),
        entry(3, Some(StoredState::NoSpeech), false),
        entry(6, Some(StoredState::Queued), false),
    ];
    let boot = TxBoot {
        cooldown_until: Some(UnixSecs::new(UTC + 600)),
        ..on()
    };
    let (rig, fx) = boot_entries(boot, entries, 6);
    assert!(net_cmds(&fx).is_empty(), "the cooldown held the wake back");
    rig
}

fn replies(fx: &[Effect]) -> Vec<(Ticket, WebReply)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::WebReply(ticket, reply) => Some((*ticket, *reply)),
            _ => None,
        })
        .collect()
}

fn marks(fx: &[Effect]) -> Vec<(RecordingId, StoredState)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Tx(TxStore::Mark(id, line))) => Some((*id, line.state())),
            _ => None,
        })
        .collect()
}

#[test]
fn process_again_requeues_a_failed_memo_and_an_empty_one() {
    let mut rig = mixed();
    for n in [2, 3] {
        let fx = rig.send(
            2_000 + u64::from(n),
            Event::Web(WebEvent::ProcessAgain {
                ticket: Ticket::new(n),
                id: id(n),
            }),
        );
        assert_eq!(
            marks(&fx),
            [(id(n), StoredState::Queued)],
            "the memo is queued again"
        );
        assert_eq!(replies(&fx), [(Ticket::new(n), WebReply::Saved)]);
        assert_eq!(rig.app.tx().queue().state(id(n)), MemoState::Queued);
    }
    assert_eq!(rig.app.tx().counts().queued, 3, "with memo 6");
}

#[test]
fn process_again_starts_work_at_once_over_web_mode_s_connection() {
    let mut rig = mixed();
    rig.chord_short(2_000);
    rig.send(5_000, Event::Net(joined()));
    rig.send(6_000, Event::Net(NetEvent::Sync(Ok(()))));
    let fx = rig.send(
        7_000,
        Event::Web(WebEvent::ProcessAgain {
            ticket: Ticket::new(1),
            id: id(2),
        }),
    );
    assert!(net_cmds(&fx).is_empty(), "no join of its own");
    assert!(
        tx_cmds(&fx).is_empty(),
        "the memo in flight is not disturbed"
    );
    assert_eq!(rig.app.tx().sending(), Some(id(6)));
    let fx = rig.send(8_000, answer(6, Outcome::NoSpeech));
    assert_eq!(tx_cmds(&fx), [upload(2, 0)], "the session takes it");
}

#[test]
fn process_again_of_a_transcribed_memo_never_sends_it_again_and_of_a_gone_one_changes_nothing() {
    let mut rig = mixed();
    let fx = rig.send(
        2_000,
        Event::Web(WebEvent::ProcessAgain {
            ticket: Ticket::new(1),
            id: id(1),
        }),
    );
    assert!(
        replies(&fx).is_empty(),
        "the organising half waits for the agenda (a job)"
    );
    assert!(marks(&fx).is_empty(), "a done memo is never sent again");
    let fx = rig.send(
        2_100,
        Event::Web(WebEvent::ProcessAgain {
            ticket: Ticket::new(2),
            id: id(9),
        }),
    );
    assert_eq!(replies(&fx), [(Ticket::new(2), WebReply::AlreadyGone)]);
    assert!(marks(&fx).is_empty());
    assert_eq!(rig.app.tx().queue().state(id(1)), MemoState::Done);
}

#[test]
fn transcribe_all_queues_the_memos_that_are_not_queued_and_leaves_the_rest() {
    let mut rig = mixed();
    let fx = rig.send(
        2_000,
        Event::Web(WebEvent::TranscribeAll {
            ticket: Ticket::new(1),
            count: 2,
        }),
    );
    let mut queued = marks(&fx);
    queued.sort_by_key(|(id, _)| *id);
    assert_eq!(
        queued,
        [(id(4), StoredState::Queued), (id(5), StoredState::Queued)]
    );
    assert_eq!(replies(&fx), [(Ticket::new(1), WebReply::Saved)]);
    assert_eq!(rig.app.tx().queue().state(id(1)), MemoState::Done);
    assert_eq!(
        rig.app.tx().queue().state(id(2)),
        MemoState::Failed(Reason::RejectedAudio),
        "only the user's per-memo action re-queues a failed one"
    );
    assert_eq!(rig.app.tx().counts().queued, 3, "4, 5 and 6");
}

#[test]
fn transcribe_all_with_a_stale_count_queues_nothing() {
    let mut rig = mixed();
    for (n, count) in [(1, 1), (2, 3), (3, 0)] {
        let fx = rig.send(
            2_000 + n,
            Event::Web(WebEvent::TranscribeAll {
                ticket: Ticket::new(n as u32),
                count,
            }),
        );
        assert_eq!(replies(&fx), [(Ticket::new(n as u32), WebReply::Failed)]);
        assert!(marks(&fx).is_empty(), "each send costs money: ask again");
    }
    assert_eq!(rig.app.tx().queue().state(id(4)), MemoState::NotQueued);
}

#[test]
fn retry_clears_the_service_problem_and_resumes_the_queue() {
    let (mut rig, _) = boot_with(
        TxBoot {
            problem: Some(Problem::KeyRejected),
            ..on()
        },
        &[2],
        2,
    );
    let fx = rig.send(
        1_000,
        Event::Web(WebEvent::Retry {
            ticket: Ticket::new(4),
        }),
    );
    assert_eq!(
        fx,
        [Effect::PersistSettings(SettingsChange::TxProblem(None))]
    );
    let fx = rig.send(1_100, Event::SettingsWritten(Ok(())));
    assert_eq!(replies(&fx), [(Ticket::new(4), WebReply::Saved)]);
    assert_eq!(net_cmds(&fx), [NetCmd::StartSync { networks: home() }]);
    assert_eq!(rig.app.tx_config().problem, None);
}

fn persists(fx: &[Effect]) -> Vec<SettingsChange> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::PersistSettings(change) => Some(change.clone()),
            _ => None,
        })
        .collect()
}

fn check_key(rig: &mut Rig, at: u64, ticket: u32) -> Vec<Effect> {
    rig.send(
        at,
        Event::Web(WebEvent::CheckKey {
            ticket: Ticket::new(ticket),
        }),
    )
}

#[test]
fn check_key_needs_a_key_and_a_station_and_runs_one_at_a_time() {
    let (mut rig, _) = boot_with(TxBoot::default(), &[], 1);
    let fx = check_key(&mut rig, 1_000, 1);
    assert_eq!(replies(&fx), [(Ticket::new(1), WebReply::Failed)], "no key");
    let (mut rig, _) = boot_with(
        TxBoot {
            key_set: true,
            ..TxBoot::default()
        },
        &[],
        1,
    );
    let fx = check_key(&mut rig, 1_000, 2);
    assert_eq!(
        replies(&fx),
        [(Ticket::new(2), WebReply::Failed)],
        "no station"
    );
    assert!(tx_cmds(&fx).is_empty());

    let mut rig = running(&[2]);
    let fx = check_key(&mut rig, 5_000, 3);
    assert_eq!(tx_cmds(&fx), [TxCmd::CheckKey]);
    assert_eq!(replies(&fx), [(Ticket::new(3), WebReply::Saved)]);
    let fx = check_key(&mut rig, 5_100, 4);
    assert_eq!(
        replies(&fx),
        [(Ticket::new(4), WebReply::Failed)],
        "one check at a time"
    );
    assert!(tx_cmds(&fx).is_empty());
    let fx = rig.send(5_500, Event::Tx(TxEvent::KeyCheck(KeyOutcome::Accepted)));
    assert!(
        fx.is_empty(),
        "an accepted key with no problem changes nothing"
    );
    let fx = check_key(&mut rig, 6_000, 5);
    assert_eq!(tx_cmds(&fx), [TxCmd::CheckKey], "the next check may run");
}

#[test]
fn a_refused_key_is_a_pending_problem_and_an_accepted_one_clears_it() {
    let mut rig = running(&[2]);
    check_key(&mut rig, 5_000, 1);
    let fx = rig.send(5_400, Event::Tx(TxEvent::KeyCheck(KeyOutcome::Rejected)));
    assert_eq!(
        persists(&fx),
        [SettingsChange::TxProblem(Some(Problem::KeyRejected))]
    );
    rig.send(5_500, Event::SettingsWritten(Ok(())));
    assert_eq!(rig.app.tx_config().problem, Some(Problem::KeyRejected));

    check_key(&mut rig, 6_000, 2);
    let fx = rig.send(
        6_300,
        Event::Tx(TxEvent::KeyCheck(KeyOutcome::Unavailable { status: 0 })),
    );
    assert!(
        persists(&fx).is_empty(),
        "an answer that says nothing of the key"
    );
    assert_eq!(rig.app.tx_config().problem, Some(Problem::KeyRejected));

    check_key(&mut rig, 7_000, 3);
    let fx = rig.send(7_300, Event::Tx(TxEvent::KeyCheck(KeyOutcome::Accepted)));
    assert_eq!(persists(&fx), [SettingsChange::TxProblem(None)]);
    rig.send(7_400, Event::SettingsWritten(Ok(())));
    assert_eq!(rig.app.tx_config().problem, None);
}

// --- the radio shared with web mode ---------------------------------------------------------

fn web_state(rig: &Rig) -> WebState {
    rig.app.web().state()
}

#[test]
fn web_mode_first_the_session_joins_in_and_the_radio_stays_until_both_are_done() {
    let (mut rig, _) = boot_with(TxBoot::default(), &[2], 2);
    rig.app.set_transcription(on());
    let fx = rig.chord_short(2_000);
    assert_eq!(
        net_cmds(&fx),
        [NetCmd::StartHome { networks: home() }],
        "web mode starts the station"
    );
    let fx = rig.send(5_000, Event::Net(joined()));
    assert_eq!(web_state(&rig), WebState::Home);
    assert_eq!(
        net_cmds(&fx),
        [NetCmd::SyncClock],
        "one clock sync serves web mode and the session"
    );
    let fx = rig.send(6_000, Event::Net(NetEvent::Sync(Ok(()))));
    assert_eq!(
        tx_cmds(&fx),
        [TxCmd::Begin, super::product_hints(), upload(2, 0)],
        "the session starts with the hints"
    );
    rig.send(9_000, answer(2, Outcome::NoSpeech));
    let fx = rig.send(9_100, Event::Tx(TxEvent::Ended));
    assert!(
        net_cmds(&fx).is_empty(),
        "web mode keeps the radio: no Stop"
    );
    assert_eq!(web_state(&rig), WebState::Home);
}

#[test]
fn ending_web_mode_during_a_session_closes_the_server_and_keeps_the_station() {
    let (mut rig, _) = boot_with(TxBoot::default(), &[2, 3], 3);
    rig.app.set_transcription(on());
    rig.chord_short(2_000);
    rig.send(5_000, Event::Net(joined()));
    rig.send(6_000, Event::Net(NetEvent::Sync(Ok(()))));
    assert_eq!(rig.app.tx().sending(), Some(id(3)));
    let fx = rig
        .app
        .handle(at(7_000), Event::Level(Button::A, Level::Pressed));
    let _ = fx;
    let fx = {
        let mut fx = Vec::new();
        rig.app.toggle_web(at(7_000), &mut fx);
        fx
    };
    assert_eq!(
        net_cmds(&fx),
        [NetCmd::CloseWeb],
        "the session ends the radio web mode left"
    );
    assert_eq!(web_state(&rig), WebState::Ending);
    rig.send(7_200, Event::Net(NetEvent::WebDown));
    assert_eq!(web_state(&rig), WebState::Off, "web mode is over");
    assert_eq!(rig.app.tx().sending(), Some(id(3)), "the session goes on");
    rig.send(8_000, answer(3, Outcome::NoSpeech));
    rig.send(8_500, answer(2, Outcome::NoSpeech));
    let fx = rig.send(8_600, Event::Tx(TxEvent::Ended));
    assert_eq!(
        net_cmds(&fx),
        [NetCmd::Stop],
        "the session ends the radio web mode left"
    );
}

#[test]
fn a_session_first_web_mode_opens_the_server_on_its_station() {
    let mut rig = running(&[2]);
    assert_eq!(rig.app.tx().sending(), Some(id(2)));
    let fx = rig.chord_short(5_000);
    assert_eq!(
        net_cmds(&fx),
        [NetCmd::OpenWeb],
        "no second join: the station is up"
    );
    assert_eq!(web_state(&rig), WebState::Joining);
    let fx = rig.send(5_300, Event::Net(NetEvent::WebUp));
    assert_eq!(web_state(&rig), WebState::Home);
    assert!(
        net_cmds(&fx).is_empty(),
        "the clock was synced by the session"
    );
    rig.send(9_000, answer(2, Outcome::NoSpeech));
    let fx = rig.send(9_100, Event::Tx(TxEvent::Ended));
    assert!(net_cmds(&fx).is_empty(), "web mode holds the radio");
    let mut fx = Vec::new();
    rig.app.toggle_web(at(10_000), &mut fx);
    assert_eq!(net_cmds(&fx), [NetCmd::Stop], "both are done");
}

#[test]
fn web_mode_that_starts_while_the_session_joins_waits_for_its_station() {
    let (mut rig, _) = boot_with(on(), &[2], 2);
    let fx = rig.chord_short(1_500);
    assert!(net_cmds(&fx).is_empty(), "the join in flight serves both");
    assert_eq!(web_state(&rig), WebState::Joining);
    let fx = rig.send(3_500, Event::Net(joined()));
    assert_eq!(net_cmds(&fx), [NetCmd::SyncClock, NetCmd::OpenWeb]);
    rig.send(3_800, Event::Net(NetEvent::WebUp));
    assert_eq!(web_state(&rig), WebState::Home);
}

#[test]
fn web_mode_that_waits_for_the_session_follows_a_failed_join() {
    let (mut rig, _) = boot_with(on(), &[2], 2);
    rig.chord_short(1_500);
    let fx = rig.send(
        16_000,
        Event::Net(NetEvent::JoinFailed(crate::web::JoinError::Timeout)),
    );
    assert!(
        net_cmds(&fx)
            .iter()
            .any(|c| matches!(c, NetCmd::StartHotspot { .. })),
        "web mode falls back to the hotspot as it does alone"
    );
    assert!(
        !net_cmds(&fx).contains(&NetCmd::Stop),
        "the hotspot is up: the radio is not stopped under it"
    );
}

/// A long on the joining screen.
fn cancel(rig: &mut Rig, t: u64) -> Vec<Effect> {
    assert_eq!(rig.app.screen(), Screen::Joining);
    rig.long(Button::A, t)
}

#[test]
fn cancel_while_the_session_and_web_mode_join_ends_both_and_the_memo_waits() {
    // the join in flight serves both; the cancel ends the session as at the awake limit
    let (mut rig, _) = boot_with(on(), &[2], 2);
    rig.chord_short(1_500);
    assert!(rig.app.tx().is_running());
    let fx = cancel(&mut rig, 3_000);
    assert_eq!(net_cmds(&fx), [NetCmd::Stop], "the radio goes down once");
    assert!(tx_cmds(&fx).is_empty(), "no thread was started");
    assert!(!rig.app.tx().is_running());
    assert_eq!(rig.app.tx().last_end(), Some(EndReason::Cancelled));
    assert_eq!(
        rig.app.tx().queue().state(id(2)),
        MemoState::Queued,
        "nothing is lost: the memo waits"
    );
    assert_eq!(rig.app.screen(), Screen::Home);
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Store(StoreCmd::BeginCapture))),
        "no recording"
    );
    rig.send(3_300, Event::Net(NetEvent::Stopped));
    assert_eq!(web_state(&rig), WebState::Off);
    assert!(rig.app.joining.is_none(), "the joining name is gone");
}

#[test]
fn cancel_while_a_session_sends_ends_it_and_a_trigger_meanwhile_is_skipped_as_ending() {
    // the session first, web mode opens the server on its station and shows the joining screen
    let mut rig = running(&[2]);
    assert_eq!(rig.app.tx().sending(), Some(id(2)));
    rig.chord_short(5_000);
    let fx = cancel(&mut rig, 6_000);
    assert_eq!(
        tx_cmds(&fx),
        [TxCmd::Cancel(id(2)), TxCmd::End],
        "as the awake limit does"
    );
    assert_eq!(
        net_cmds(&fx),
        [NetCmd::CloseWeb],
        "the station stays for now"
    );
    assert_eq!(rig.app.screen(), Screen::Home);
    let mut fx = Vec::new();
    rig.app
        .tx_trigger(at(6_100), TriggerKind::AfterRecording, &mut fx);
    assert_eq!(rig.app.tx().last_skip(), Some(SkipReason::Ending));
    assert!(net_cmds(&fx).is_empty());
    rig.send(6_200, Event::Net(NetEvent::WebDown));
    assert_eq!(web_state(&rig), WebState::Off);
    let fx = rig.send(6_300, Event::Tx(TxEvent::Ended));
    assert_eq!(net_cmds(&fx), [NetCmd::Stop], "the session ends the radio");
    assert_eq!(rig.app.tx().last_end(), Some(EndReason::Cancelled));
    assert_eq!(rig.app.tx().queue().state(id(2)), MemoState::Queued);
}

#[test]
fn a_session_does_not_start_on_the_hotspot() {
    let (mut rig, _) = boot_with(TxBoot::default(), &[2], 2);
    rig.app.set_transcription(on());
    rig.app.web.power_on_unconfigured(at(2_000));
    let mut fx = Vec::new();
    kept(&mut rig, 3_000, 5, &mut fx);
    assert!(net_cmds(&fx).is_empty(), "nothing is sent");
    assert_eq!(
        rig.app.tx().last_skip(),
        Some(crate::transcribe::session::SkipReason::Hotspot)
    );
}

#[test]
fn a_lost_radio_ends_the_session_and_keeps_web_mode_on_its_own_path() {
    let mut rig = running(&[2]);
    let fx = rig.send(6_000, Event::Net(NetEvent::Stopped));
    assert_eq!(tx_cmds(&fx), [TxCmd::Cancel(id(2)), TxCmd::End]);
    assert_eq!(rig.app.tx().queue().state(id(2)), MemoState::Queued);
}

// --- the awake rule ------------------------------------

use crate::params::{P_SLEEP_LIST, P_TX_AWAKE_MAX};

fn sleeps(rig: &Rig) -> usize {
    rig.effects
        .iter()
        .filter(|e| matches!(e, Effect::EnterDeepSleep(_)))
        .count()
}

fn idle_at(rig: &Rig) -> Millis {
    rig.app
        .timers
        .get(Timer::Idle)
        .expect("the idle sleep is armed")
}

#[test]
fn the_idle_time_under_a_session_arms_the_awake_limit_once_instead_of_sleeping() {
    let mut rig = running(&[2]);
    let first = idle_at(&rig);
    rig.advance_to(first.get() + 500);
    assert_eq!(sleeps(&rig), 0, "the session keeps it awake");
    let limit = first.saturating_add(P_TX_AWAKE_MAX);
    assert_eq!(rig.app.tx_awake_at, Some(limit));
    assert!(
        rig.app.timers.get(Timer::Idle).is_none(),
        "no idle poll in between"
    );
    assert_eq!(
        rig.app.next_deadline().map(|d| d.get() <= limit.get()),
        Some(true)
    );
}

#[test]
fn a_press_restarts_the_idle_time_and_leaves_the_awake_limit_alone() {
    let mut rig = running(&[2]);
    let first = idle_at(&rig);
    rig.advance_to(first.get() + 500);
    let limit = rig.app.tx_awake_at.expect("armed");
    let press = first.get() + 5_000;
    rig.short(Button::B, press);
    assert!(
        idle_at(&rig).get() > press + P_SLEEP_LIST.get() - 1_000,
        "the session keeps the device awake"
    );
    assert_eq!(rig.app.tx_awake_at, Some(limit));
    rig.advance_to(idle_at(&rig).get() + 100);
    assert_eq!(sleeps(&rig), 0);
    assert_eq!(rig.app.tx_awake_at, Some(limit), "armed once per session");
}

#[test]
fn the_awake_limit_cancels_the_request_and_the_usual_sleep_follows() {
    let mut rig = running(&[2]);
    let first = idle_at(&rig);
    rig.advance_to(first.get() + 500);
    let limit = rig.app.tx_awake_at.expect("armed").get();
    let before = rig.effects.len();
    rig.advance_to(limit);
    assert_eq!(
        tx_cmds(&rig.effects[before..]),
        [TxCmd::Cancel(id(2)), TxCmd::End],
        "the awake limit cancels the session"
    );
    assert_eq!(rig.app.tx_awake_at, None);
    assert_eq!(sleeps(&rig), 0, "not before the thread is gone");
    rig.send(limit + 100, Event::Tx(TxEvent::Ended));
    assert_eq!(
        idle_at(&rig).get(),
        limit + 100 + P_SLEEP_LIST.get(),
        "the idle period restarts from the end"
    );
    rig.advance_to(limit + 100 + P_SLEEP_LIST.get());
    assert_eq!(sleeps(&rig), 1, "Standby follows by the usual rules");
    assert_eq!(rig.app.tx().queue().state(id(2)), MemoState::Queued);
}

#[test]
fn a_session_that_ends_in_time_disarms_the_limit_and_restarts_the_idle_period() {
    let mut rig = running(&[2]);
    let first = idle_at(&rig);
    rig.advance_to(first.get() + 500);
    assert!(rig.app.tx_awake_at.is_some());
    let end = first.get() + 60_000;
    rig.send(end, answer(2, Outcome::NoSpeech));
    rig.send(end + 50, Event::Tx(TxEvent::Ended));
    assert_eq!(rig.app.tx_awake_at, None);
    assert_eq!(idle_at(&rig).get(), end + 50 + P_SLEEP_LIST.get());
    rig.advance_to(end + 50 + P_SLEEP_LIST.get());
    assert_eq!(sleeps(&rig), 1);
}

#[test]
fn a_second_session_gets_its_own_awake_limit() {
    let mut rig = running(&[2]);
    let first = idle_at(&rig);
    rig.advance_to(first.get() + 500);
    rig.send(first.get() + 1_000, answer(2, Outcome::NoSpeech));
    rig.send(first.get() + 1_100, Event::Tx(TxEvent::Ended));
    assert_eq!(rig.app.tx_awake_at, None);
    let mut fx = Vec::new();
    kept(&mut rig, first.get() + 2_000, 5, &mut fx);
    assert_eq!(net_cmds(&fx).len(), 1, "a new session starts");
    rig.advance_to(idle_at(&rig).get() + 10);
    assert!(rig.app.tx_awake_at.is_some());
}

#[test]
fn the_deadlines_of_a_session_are_the_awake_limit_and_nothing_else() {
    // a failed memo's retry wait is no deadline; memo 2 keeps the session
    let mut rig = running(&[3, 2]);
    let sleep_deadline = idle_at(&rig);
    let timers = |rig: &Rig| {
        let mut timers: Vec<_> = rig.app.timers.armed.iter().map(|&(t, _)| t).collect();
        timers.sort_by_key(|t| format!("{t:?}"));
        timers
    };
    let during = timers(&rig);
    assert_eq!(
        rig.app.tx().next_deadline(),
        None,
        "a request in flight arms nothing"
    );
    assert_eq!(rig.app.tx_awake_at, None);
    let transient = Outcome::Transient(crate::transcribe::answer::Transient::http(
        503,
        Some(Millis::from_secs(2)),
    ));
    rig.send(7_000, answer(3, transient));
    assert_eq!(timers(&rig), during, "the retry wait arms no timer");
    assert_eq!(rig.app.tx().next_deadline(), None);
    rig.advance_to(sleep_deadline.get() + 500);
    assert_eq!(
        rig.app.tx_awake_at.map(Millis::get),
        Some(sleep_deadline.get() + P_TX_AWAKE_MAX.get())
    );
}

// --- Usage counted -----------------------------------------------

fn usage_effects(fx: &[Effect]) -> Vec<crate::app::Counted> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Stats(StatsStore::Add(counted))) => Some(*counted),
            _ => None,
        })
        .collect()
}

fn answer_costing(n: u32, usage: crate::usage::Usage) -> Event {
    Event::Tx(TxEvent::Answer {
        id: id(n),
        part: 0,
        parts: 1,
        outcome: text("x"),
        usage,
    })
}

#[test]
fn an_answer_is_counted_in_the_local_month_of_now_and_zero_is_not_an_effect() {
    use crate::usage::{Month, Usage};
    let mut rig = running(&[2]);
    // UTC is 2026-09-22 in the boot's zone (UTC)
    let fx = rig.send(5_000, answer_costing(2, Usage::transcribed(95)));
    assert_eq!(
        usage_effects(&fx),
        [crate::app::Counted {
            month: Month::new(2026, 9).expect("a month"),
            usage: Usage::transcribed(95),
        }]
    );
    let mut rig = running(&[2]);
    let fx = rig.send(5_000, answer_costing(2, Usage::ZERO));
    assert!(usage_effects(&fx).is_empty());
}

#[test]
fn an_answer_for_a_memo_that_is_gone_still_counts_in_the_month_but_not_in_the_memo() {
    use crate::usage::Usage;
    let mut rig = running(&[2]);
    let fx = rig.send(5_000, answer_costing(9, Usage::transcribed_est(30)));
    assert_eq!(usage_effects(&fx).len(), 1, "it was billed all the same");
    assert!(
        fx.iter().all(|e| !is_mark(e)),
        "and no state line of a memo that is not being sent"
    );
}

// --- Last-sync times ----------------------------------------------------------

fn stamps(fx: &[Effect]) -> Vec<(crate::stats::SyncKind, i64)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Store(StoreCmd::Stats(StatsStore::Stamp(kind, at))) => Some((*kind, at.get())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_session_stamps_its_clock_sync_and_its_first_answer_from_the_service_only() {
    use crate::stats::SyncKind;
    let (mut rig, _) = boot_with(on(), &[2, 3], 3);
    rig.send(3_500, Event::Net(joined()));
    let fx = rig.send(4_000, Event::Net(NetEvent::Sync(Ok(()))));
    assert_eq!(stamps(&fx), [(SyncKind::Clock, UTC + 4)]);
    // a failed sync stamps nothing
    let fx = rig.send(
        4_100,
        Event::Net(NetEvent::Sync(Err(crate::ports::TimeSyncError::Wifi))),
    );
    assert!(stamps(&fx).is_empty());
    let fx = rig.send(
        5_000,
        answer_costing(2, crate::usage::Usage::transcribed(10)),
    );
    assert_eq!(stamps(&fx), [(SyncKind::Tx, UTC + 5)]);
    let fx = rig.send(
        6_000,
        answer_costing(3, crate::usage::Usage::transcribed(10)),
    );
    assert!(
        stamps(&fx).is_empty(),
        "the second answer is the same session"
    );
}

#[test]
fn a_clock_that_is_not_a_date_stamps_nothing() {
    let mut rig = Rig::new(boot());
    rig.app.set_utc(Some(UnixSecs::new(86_400)));
    rig.start(0);
    let fx = rig.send(4_000, Event::Net(NetEvent::Sync(Ok(()))));
    assert!(stamps(&fx).is_empty());
}
