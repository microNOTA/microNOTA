// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used)] // helpers of a test file, outside `#[test]` functions

//! Transcription when things go wrong, in virtual time: a rejected key, the failure classes, a
//! capture while an upload runs, a power loss during the upload and during the transcript write, a
//! delete while uploading, and `TRANSCRIBE` off. The real `App`, `Library`, store writes and `Sync`
//! against the `FakeService`, with the radio of `SimNet`.

mod common;

use common::{
    ask_delete, assert_gapless_counter, boot, combo, glyph, id, net_commands, open_detail,
    queue_on, record, recording_bytes, samples_of, short, start_recording, starts, state_of,
    stop_recording, toast_frames, transcript_of, tx_world, uploads, KEY,
};
use nota_core::app::{Effect, Screen};
use nota_core::params::{P_SET_ASIDE, P_TX_RETRY_WAIT, P_TX_TIMEOUT};
use nota_core::recording::CaptureEnd;
use nota_core::settings::{validate_key, SettingsChange};
use nota_core::transcribe::answer::{Class, NetKind, Problem};
use nota_core::transcribe::session::{EndReason, GlyphState, SkipReason, TxCmd};
use nota_core::transcribe::state::{MemoState, Reason};
use nota_core::view::ToastKind;
use nota_core::web::{Ticket, WebEvent, WebReply};
use nota_core::{Button, Settings};
use nota_sim::{card_with, home, ms, Radio, Reply, World};
use nota_storage::{Library, MemVfs, Persistence};

const NEW_KEY: &str = "sk-proj-Qw7r2REPLACEMENTnotreal";

fn ticket(n: u32) -> Ticket {
    Ticket::new(n)
}

/// A card with recordings 1 to `n` of 5 s, all marked for transcription.
fn queued_card(n: u32) -> MemVfs {
    let memos: Vec<(u32, u64)> = (1..=n).map(|k| (k, recording_bytes(5))).collect();
    let mut card = card_with(&memos);
    queue_on(&mut card, &(1..=n).collect::<Vec<_>>());
    card
}

/// Runs until the request for memo `n` is out.
fn run_until_in_flight(world: &mut World, n: u32) {
    for _ in 0..240 {
        if world.service.in_flight() == Some(id(n)) {
            return;
        }
        world.run_for(ms(250));
    }
    panic!("no request for memo {n} came out");
}

fn requests_of(world: &World, n: u32) -> usize {
    world
        .service
        .requests()
        .iter()
        .filter(|s| s.id == id(n))
        .count()
}

fn count_toasts(world: &World, kind: ToastKind) -> usize {
    toast_frames(world).iter().filter(|k| **k == kind).count()
}

fn page_settings(world: &mut World, n: u32, change: SettingsChange) -> Option<WebReply> {
    world.request(WebEvent::Settings {
        ticket: ticket(n),
        change,
    });
    world.run_for(ms(500));
    world.reply_to(ticket(n))
}

// --- a rejected key ----------------------------------------------------------------------

/// Memos 1 and 2 queued; the service refuses the key at the first request (memo 2, the newest).
fn refused(reply: Reply) -> World {
    let mut world = tx_world(queued_card(2), true);
    world.service.script(id(2), [reply]);
    world.run_for(ms(60_000));
    world
}

#[test]
fn a_rejected_key_pauses_the_queue_with_one_toast_and_the_attention_glyph() {
    let world = refused(Reply::KeyRejected);
    assert_eq!(world.service.requests().len(), 1, "no further request");
    assert_eq!(toast_frames(&world), [ToastKind::TxKeyRejected]);
    assert_eq!(glyph(&world), GlyphState::Attention);
    assert_eq!(state_of(&world, 2), MemoState::Queued);
    assert_eq!(
        state_of(&world, 1),
        MemoState::Queued,
        "a service problem never makes a memo failed"
    );
    assert_eq!(world.app.tx_config().problem, Some(Problem::KeyRejected));
    assert_eq!(
        world.settings.clone().tx_problem(),
        Ok(Some(Problem::KeyRejected)),
        "stored, so that a wake knows"
    );
    assert_eq!(world.net.radio(), Radio::Off);
}

#[test]
fn no_trigger_sends_while_the_problem_is_pending_not_even_after_a_sleep() {
    let mut world = refused(Reply::KeyRejected);
    record(&mut world, 3);
    world.run_for(ms(30_000));
    combo(&mut world);
    world.run_for(ms(30_000));
    assert_eq!(world.service.requests().len(), 1, "a new memo, the page");
    assert_eq!(
        world.app.tx().last_skip(),
        Some(SkipReason::ServiceProblem(Problem::KeyRejected)),
        "the reason is in the status"
    );
    assert_eq!(count_toasts(&world, ToastKind::TxKeyRejected), 1, "once");
    assert_eq!(glyph(&world), GlyphState::Attention);

    let mut next = world.wake(Persistence::Written);
    next.net.in_range = vec![home()];
    next.start();
    next.run_for(ms(60_000));
    assert!(net_commands(&next).is_empty(), "the radio is left alone");
    assert_eq!(glyph(&next), GlyphState::Attention);
    assert!(next.service.requests().is_empty());
}

#[test]
fn saving_a_new_key_on_the_page_resumes_the_queue() {
    let mut world = refused(Reply::KeyRejected);
    combo(&mut world);
    world.run_for(ms(5_000));
    let key = SettingsChange::SetApiKey(validate_key(NEW_KEY).expect("valid"));
    assert_eq!(page_settings(&mut world, 1, key), Some(WebReply::Saved));
    world.run_for(ms(60_000));
    assert_eq!(world.app.tx_config().problem, None);
    assert_eq!(world.service.requests().len(), 3, "memo 2 again, then 1");
    for n in [1, 2] {
        assert_eq!(state_of(&world, n), MemoState::Done, "memo {n}");
    }
    assert_eq!(glyph(&world), GlyphState::Absent);
    assert_eq!(world.settings.clone().tx_problem(), Ok(None));
    assert_eq!(world.settings.stored_api_key().as_deref(), Some(NEW_KEY));
    assert_eq!(count_toasts(&world, ToastKind::TxKeyRejected), 1);
}

#[test]
fn retry_on_the_page_resumes_the_queue_too() {
    let mut world = refused(Reply::KeyRejected);
    combo(&mut world);
    world.run_for(ms(5_000));
    assert_eq!(world.service.requests().len(), 1);
    world.request(WebEvent::Retry { ticket: ticket(2) });
    world.run_for(ms(60_000));
    assert_eq!(world.reply_to(ticket(2)), Some(WebReply::Saved));
    assert_eq!(glyph(&world), GlyphState::Absent);
    for n in [1, 2] {
        assert_eq!(state_of(&world, n), MemoState::Done, "memo {n}");
    }
}

#[test]
fn no_credit_pauses_the_queue_the_same_way_with_its_own_toast() {
    let mut world = refused(Reply::NoCredit);
    assert_eq!(toast_frames(&world), [ToastKind::TxNoCredit]);
    assert_eq!(glyph(&world), GlyphState::Attention);
    assert_eq!(world.service.requests().len(), 1);
    assert_eq!(state_of(&world, 2), MemoState::Queued);
    combo(&mut world);
    world.request(WebEvent::Retry { ticket: ticket(1) });
    world.run_for(ms(60_000));
    assert_eq!(state_of(&world, 2), MemoState::Done);
    assert_eq!(state_of(&world, 1), MemoState::Done);
}

// --- failures --------------------------------------------------------------------------

#[test]
fn a_timeout_counts_and_is_the_memos_last_try_of_the_session_the_others_go_on() {
    // No second try of a memo that ran into the timeout
    let mut world = tx_world(queued_card(2), true);
    world.service.script(id(2), [Reply::Hang]);
    world.run_for(ms(P_TX_TIMEOUT.get() + 60_000));
    assert_eq!(
        uploads(&world),
        [(2, 0), (1, 0)],
        "memo 1 goes after memo 2's timeout"
    );
    assert_eq!(state_of(&world, 2), MemoState::Queued);
    assert_eq!(world.app.tx().queue().fails(id(2)), 1);
    assert_eq!(state_of(&world, 1), MemoState::Done);
    assert_eq!(world.net.radio(), Radio::Off);
    assert_eq!(
        world.app.tx().last_end(),
        Some(EndReason::Empty),
        "not the awake limit"
    );
    assert_eq!(
        toast_frames(&world),
        [],
        "a transient failure shows nothing"
    );

    let mut next = world.wake(Persistence::Written);
    next.net.in_range = vec![home()];
    next.start();
    next.run_for(ms(60_000));
    assert_eq!(uploads(&next), [(2, 0)], "the next session sends it again");
    assert_eq!(state_of(&next, 2), MemoState::Done);
}

#[test]
fn a_memo_that_times_out_in_three_sessions_is_set_aside_and_no_session_runs_long() {
    // P_SET_ASIDE sessions in a row (transcription)
    let mut world = tx_world(queued_card(2), true);
    for session in 1..=P_SET_ASIDE {
        world.service.script(id(2), [Reply::Hang]);
        world.run_for(ms(P_TX_TIMEOUT.get() + 60_000));
        let tx = world.app.tx();
        assert_eq!(tx.last_end(), Some(EndReason::Empty), "session {session}");
        assert_eq!(tx.queue().fails(id(2)), session as u8 % P_SET_ASIDE as u8);
        if session < P_SET_ASIDE {
            world = world.wake(Persistence::Written);
            world.net.in_range = vec![home()];
            world.start();
        }
    }
    let reason = Reason::Transient(Class::Net(NetKind::Timeout));
    assert_eq!(state_of(&world, 2), MemoState::SetAside(reason));
    let mut next = world.wake(Persistence::Written);
    next.net.in_range = vec![home()];
    next.start();
    next.run_for(ms(60_000));
    assert_eq!(uploads(&next), [], "a set-aside memo is not sent by itself");
    assert_eq!(state_of(&next, 2), MemoState::SetAside(reason));
    assert_eq!(state_of(&next, 1), MemoState::Done);
}

#[test]
fn a_server_error_is_not_waited_for_the_next_memo_goes_and_the_memo_is_left_for_the_next_session() {
    // The wait before a retry holds nothing, so the session ends after memo 1
    let mut world = tx_world(queued_card(2), true);
    let server_error = || Reply::Transient {
        status: 503,
        retry_after: None,
    };
    world
        .service
        .script(id(2), [server_error(), server_error(), server_error()]);
    world.run_for(ms(2 * (P_TX_TIMEOUT.get() + P_TX_RETRY_WAIT.get())));
    assert_eq!(
        uploads(&world),
        [(2, 0), (1, 0)],
        "memo 1 goes meanwhile, memo 2 is not waited for"
    );
    assert_eq!(
        state_of(&world, 1),
        MemoState::Done,
        "the wait is memo 2's own"
    );
    assert_eq!(state_of(&world, 2), MemoState::Queued);
    assert_eq!(
        world.app.tx().queue().fails(id(2)),
        1,
        "the session counts once"
    );
    assert_eq!(world.net.radio(), Radio::Off);
    assert_eq!(
        toast_frames(&world),
        [],
        "a transient failure shows nothing"
    );

    let mut next = world.wake(Persistence::Written);
    next.net.in_range = vec![home()];
    next.start();
    next.run_for(ms(60_000));
    assert_eq!(uploads(&next), [(2, 0)], "the next session sends it again");
    assert_eq!(state_of(&next, 2), MemoState::Done);
}

#[test]
fn rejected_audio_fails_the_memo_and_an_empty_answer_means_no_speech() {
    let mut world = tx_world(queued_card(3), true);
    world
        .service
        .script(id(3), [Reply::Rejected(Reason::RejectedAudio)]);
    world.service.script(id(2), [Reply::Empty]);
    world.run_for(ms(60_000));
    assert_eq!(
        state_of(&world, 3),
        MemoState::Failed(Reason::RejectedAudio),
        "with the reason"
    );
    assert_eq!(state_of(&world, 2), MemoState::NoSpeech);
    assert_eq!(state_of(&world, 1), MemoState::Done);
    assert_eq!(transcript_of(&world, 3), None);
    assert_eq!(transcript_of(&world, 2), None, "no transcript file");
    assert_eq!(world.service.requests().len(), 3, "each exactly once");
    assert_eq!(glyph(&world), GlyphState::Absent);
    assert_eq!(world.net.radio(), Radio::Off);

    let mut next = world.wake(Persistence::Written);
    next.net.in_range = vec![home()];
    next.start();
    next.run_for(ms(60_000));
    assert!(
        next.service.requests().is_empty(),
        "not sent again automatically"
    );
    assert!(net_commands(&next).is_empty());
    assert_eq!(state_of(&next, 3), MemoState::Failed(Reason::RejectedAudio));
    assert_eq!(state_of(&next, 2), MemoState::NoSpeech);
}

#[test]
fn the_pages_process_again_queues_a_failed_memo_and_an_empty_one_again() {
    let mut world = tx_world(queued_card(3), true);
    world
        .service
        .script(id(3), [Reply::Rejected(Reason::RejectedAudio)]);
    world.service.script(id(2), [Reply::Empty]);
    world.run_for(ms(60_000));
    let sent = world.service.requests().len();

    combo(&mut world);
    world.run_for(ms(5_000));
    assert_eq!(world.service.requests().len(), sent, "opening the page");
    for (at, n) in [(1, 3), (2, 2)] {
        world.request(WebEvent::ProcessAgain {
            ticket: ticket(at),
            id: id(n),
        });
        world.run_for(ms(30_000));
        assert_eq!(world.reply_to(ticket(at)), Some(WebReply::Saved));
        assert_eq!(state_of(&world, n), MemoState::Done, "memo {n}");
        assert_eq!(
            transcript_of(&world, n).as_deref(),
            Some(format!("Transcript of memo {n}.").as_str())
        );
    }
    world.request(WebEvent::ProcessAgain {
        ticket: ticket(3),
        id: id(1),
    });
    world.run_for(ms(10_000));
    assert_eq!(world.reply_to(ticket(3)), Some(WebReply::Failed));
    assert_eq!(
        world.service.requests().len(),
        sent + 2,
        "a done memo is not sent again"
    );
}

// --- a capture while an upload runs ------------------------------------------------------

#[test]
fn a_capture_during_an_upload_has_no_gap_and_both_end_correctly() {
    let mut card = card_with(&[(1, recording_bytes(600))]);
    queue_on(&mut card, &[1]);
    let mut world = tx_world(card, true);
    run_until_in_flight(&mut world, 1);
    world.run_for(ms(10_000));
    assert_eq!(world.app.screen(), Screen::Home);

    start_recording(&mut world);
    world.run_for(ms(20_000));
    assert_eq!(
        world.service.in_flight(),
        Some(id(1)),
        "the upload goes on under the capture"
    );
    stop_recording(&mut world);
    let report = world.last_capture.expect("the capture ended");
    assert_eq!(report.end, CaptureEnd::User);
    assert_eq!(report.overruns, 0);
    let samples = samples_of(world.card(), 2);
    assert!(samples.len() > 20 * 16_000, "{} samples", samples.len());
    assert_gapless_counter(&samples, report.warm_samples);

    assert_eq!(world.app.screen(), Screen::Home);
    world.run_for(ms(240_000));
    assert!(
        !world
            .asked()
            .iter()
            .any(|e| matches!(e, Effect::Tx(TxCmd::Cancel(_)))),
        "the upload was never stopped"
    );
    assert_eq!(
        uploads(&world),
        [(1, 0), (1, 1), (1, 2), (2, 0)],
        "the new memo joins after the three parts of the long one (4 minutes each)"
    );
    assert_eq!(starts(&world), 1, "one session");
    for n in [1, 2] {
        assert_eq!(state_of(&world, n), MemoState::Done, "memo {n}");
        assert!(transcript_of(&world, n).is_some());
    }
    assert_eq!(world.net.radio(), Radio::Off);
}

// --- power loss ----------------------------------------------------------------------------

fn wavs(card: &MemVfs, numbers: &[u32]) -> Vec<Option<Vec<u8>>> {
    numbers
        .iter()
        .map(|n| card.contents(&format!("{}/R{n:07}.WAV", nota_core::card_root!())))
        .collect()
}

/// Every recording opens for playback and nothing is left half done.
fn assert_all_play(world: &World, numbers: &[u32]) {
    let mut lib = Library::new(world.card().clone());
    lib.scan().expect("a scan");
    for &n in numbers {
        assert!(lib.open_playback(id(n)).is_ok(), "recording {n} plays");
    }
}

#[test]
fn a_power_loss_during_the_upload_leaves_the_memo_queued_and_it_is_sent_once_more() {
    for keep in [Persistence::Written, Persistence::Synced] {
        let mut world = tx_world(queued_card(2), true);
        world.service.service_time = ms(20_000);
        run_until_in_flight(&mut world, 2);
        world.run_for(ms(3_000));
        let before = wavs(world.card(), &[1, 2]);

        let mut next = world.reboot(keep);
        next.net.in_range = vec![home()];
        assert_eq!(wavs(next.card(), &[1, 2]), before, "{keep:?}: untouched");
        assert_all_play(&next, &[1, 2]);
        for n in [1, 2] {
            assert_eq!(state_of(&next, n), MemoState::Queued);
            assert_eq!(transcript_of(&next, n), None);
        }
        next.start();
        next.run_for(ms(120_000));
        assert_eq!(uploads(&next), [(2, 0), (1, 0)], "{keep:?}: sent once more");
        for n in [1, 2] {
            assert_eq!(state_of(&next, n), MemoState::Done, "{keep:?}: memo {n}");
        }
    }
}

#[test]
fn a_power_loss_at_every_step_of_the_transcript_write_leaves_it_whole_or_none() {
    let expected = "Transcript of memo 1.";
    let mut cut_somewhere = 0;
    let mut finished = false;
    for torn in [false, true] {
        for keep in [Persistence::Written, Persistence::Synced] {
            for steps in 0..40 {
                let mut world = tx_world(queued_card(1), true);
                world.card().cut_power_after(steps, torn);
                world.run_for(ms(60_000));
                let survived = !world.card().is_dead();
                let recording = wavs(world.card(), &[1]);

                let mut next = world.reboot(keep);
                next.net.in_range = vec![home()];
                let label = format!("torn {torn}, {keep:?}, after {steps} changes");
                assert_eq!(wavs(next.card(), &[1]), recording, "{label}");
                assert_all_play(&next, &[1]);
                let state = state_of(&next, 1);
                match transcript_of(&next, 1) {
                    Some(text) => {
                        assert_eq!(text, expected, "never half a file; {label}");
                        assert_eq!(state, MemoState::Done, "{label}");
                    }
                    None => assert_eq!(state, MemoState::Queued, "{label}"),
                }
                next.start();
                next.run_for(ms(60_000));
                let sent_again = uploads(&next).len();
                assert_eq!(state_of(&next, 1), MemoState::Done, "{label}");
                assert_eq!(
                    transcript_of(&next, 1).as_deref(),
                    Some(expected),
                    "{label}"
                );
                if state == MemoState::Done {
                    assert_eq!(sent_again, 0, "nothing already done is sent again; {label}");
                } else {
                    assert_eq!(sent_again, 1, "queued: sent once more; {label}");
                    cut_somewhere += 1;
                }
                if survived {
                    finished = true;
                    break;
                }
            }
        }
    }
    assert!(finished, "the loop reached a write that no cut interrupts");
    assert!(
        cut_somewhere >= 4,
        "cuts that lost the transcript: {cut_somewhere}"
    );
}

// --- delete -----------------------------------------------------------------------------------

fn gone(world: &World, n: u32) {
    for path in [
        format!("{}/R{n:07}.WAV", nota_core::card_root!()),
        format!("{}/R{n:07}.TXT", nota_core::card_root!()),
        format!("{}/TX/R{n:07}.TXS", nota_core::card_root!()),
    ] {
        assert_eq!(world.card().contents(&path), None, "{path}");
    }
}

/// Memos 1 and 2 queued; the request for memo 2 is out and the service takes a long time.
fn uploading(page: bool) -> World {
    let mut world = tx_world(queued_card(2), true);
    world.service.service_time = ms(60_000);
    world.run_for(ms(500));
    if page {
        combo(&mut world);
    }
    run_until_in_flight(&mut world, 2);
    world
}

fn assert_upload_ended_and_the_rest_goes_on(mut world: World, radio: Radio) {
    assert!(
        world.asked().contains(&Effect::Tx(TxCmd::Cancel(id(2)))),
        "the upload ends"
    );
    assert_ne!(world.service.in_flight(), Some(id(2)));
    gone(&world, 2);
    world.service.service_time = ms(1_500);
    world.run_for(ms(240_000));
    assert_eq!(transcript_of(&world, 2), None, "its answer was discarded");
    gone(&world, 2);
    assert_eq!(state_of(&world, 1), MemoState::Done, "the queue goes on");
    assert_eq!(requests_of(&world, 2), 1);
    assert_eq!(world.net.radio(), radio);
}

#[test]
fn a_delete_on_the_device_while_the_memo_uploads_ends_the_upload() {
    let mut world = uploading(false);
    assert_eq!(world.selected(), Some(2));
    open_detail(&mut world);
    ask_delete(&mut world);
    short(&mut world, Button::A);
    world.run_for(ms(1_000));
    assert_eq!(world.app.screen(), Screen::Memos);
    assert_upload_ended_and_the_rest_goes_on(world, Radio::Off);
}

#[test]
fn a_delete_from_the_page_while_the_memo_uploads_ends_the_upload() {
    let mut world = uploading(true);
    world.request(WebEvent::DeleteRequested {
        ticket: ticket(1),
        id: id(2),
    });
    world.run_for(ms(1_000));
    assert_eq!(
        world.reply_to(ticket(1)),
        Some(WebReply::Deleted),
        "allowed"
    );
    assert_upload_ended_and_the_rest_goes_on(world, Radio::Station);
}

#[test]
fn a_delete_takes_the_transcript_and_the_state_with_it() {
    let mut world = tx_world(queued_card(2), true);
    world.run_for(ms(60_000));
    assert!(transcript_of(&world, 2).is_some() && transcript_of(&world, 1).is_some());
    assert!(world
        .card()
        .contents(nota_core::card_path!("TX/R0000002.TXS"))
        .is_some());
    combo(&mut world);
    world.request(WebEvent::DeleteRequested {
        ticket: ticket(1),
        id: id(1),
    });
    world.run_for(ms(1_000));
    assert_eq!(world.reply_to(ticket(1)), Some(WebReply::Deleted));
    gone(&world, 1);
    assert!(transcript_of(&world, 2).is_some(), "the other one stays");
    assert_eq!(state_of(&world, 2), MemoState::Done);
}

// --- off means off -----------------------------------------------------------------------------

#[test]
fn with_transcribe_off_nothing_is_queued_or_sent_and_transcribe_all_names_the_count() {
    let card = card_with(&[
        (1, recording_bytes(5)),
        (2, recording_bytes(5)),
        (3, recording_bytes(5)),
    ]);
    let mut world = World::new(boot(true, true), Some(card));
    world.net.in_range = vec![home()];
    world
        .settings
        .clone()
        .with_transcribe(false)
        .with_api_key(KEY)
        .with_organise(false);
    world.start();
    world.run_for(ms(1_000));
    record(&mut world, 3);
    assert_eq!(state_of(&world, 4), MemoState::NotQueued);
    assert!(world
        .card()
        .contents(nota_core::card_path!("TX/R0000004.TXS"))
        .is_none());

    let mut page = world.wake(Persistence::Written);
    page.net.in_range = vec![home()];
    page.start();
    page.run_for(ms(30_000));
    assert!(
        net_commands(&page).is_empty(),
        "a wake leaves the radio alone"
    );
    combo(&mut page);
    page.run_for(ms(30_000));
    assert!(page.service.requests().is_empty(), "the page is open");
    assert_eq!(glyph(&page), GlyphState::Absent);

    let on = SettingsChange::Transcribe(true);
    assert_eq!(page_settings(&mut page, 1, on), Some(WebReply::Saved));
    page.run_for(ms(30_000));
    assert!(
        page.service.requests().is_empty(),
        "turning it on queues nothing"
    );
    for n in 1..=4 {
        assert_eq!(state_of(&page, n), MemoState::NotQueued, "memo {n}");
    }

    page.request(WebEvent::TranscribeAll {
        ticket: ticket(2),
        count: 3,
    });
    page.run_for(ms(10_000));
    assert_eq!(
        page.reply_to(ticket(2)),
        Some(WebReply::Failed),
        "the count named was not the count"
    );
    assert!(page.service.requests().is_empty());

    page.request(WebEvent::TranscribeAll {
        ticket: ticket(3),
        count: 4,
    });
    page.run_for(ms(120_000));
    assert_eq!(page.reply_to(ticket(3)), Some(WebReply::Saved));
    assert_eq!(
        uploads(&page).iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        [4, 3, 2, 1],
        "newest first"
    );
    for n in 1..=4 {
        assert_eq!(state_of(&page, n), MemoState::Done, "memo {n}");
    }
}
