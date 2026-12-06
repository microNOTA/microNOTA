// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The memo screen's views end to end in virtual time: the short chord cycles workbench, transcript
//! and summary, the transcript is read once into the slot, paged with B short and A short (clamped),
//! `n/m`, A long BACK, and the text is dropped when the memo screen closes. The sim's pager is a
//! fixed-pitch stand-in (`nota_sim::pager`: 4 lines of 20 characters), so the pages here are the
//! `App`'s, not the font's.

mod common;

use common::org::{memo_op, org_device, seed, MONDAY};
use common::{
    chord_long, chord_short, id, long, open_memos, queue_on, recording_bytes, short, state_of,
};
use nota_core::agenda::journal::{Op, TagRow};
use nota_core::app::{Effect, Screen, StoreCmd};
use nota_core::format::StatusWord;
use nota_core::nav::{Label, Rail};
use nota_core::transcribe::state::MemoState;
use nota_core::view::{
    CardBody, CardKind, MemoCardView, MemoDetailView, MemoView, PlayState, SummaryBlock, ViewModel,
    WorkbenchView,
};
use nota_core::Button;
use nota_sim::{card_with, ms, Reply, World};
use nota_storage::MemVfs;

/// Twenty words of 19 characters: a line each, five pages of four lines.
fn five_pages() -> String {
    (0..20)
        .map(|n| format!("{}{:02}", "w".repeat(17), n))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Memo 2's result: four bullets, a tag and two people, in a memo that made one task.
fn result_with_a_summary() -> Op {
    let Op::Commit {
        mut memo,
        mut outcome,
    } = memo_op(2, &[(1, "Call")], &[])
    else {
        unreachable!("memo_op makes a commit")
    };
    memo.summary = [
        "Call back",
        "Book the train",
        "Dentist on Thursday",
        "Oat milk",
    ]
    .map(String::from)
    .to_vec();
    memo.labels = vec![5];
    memo.people = vec!["Ana".to_string(), "Ben".to_string()];
    outcome.tags = vec![TagRow {
        id: 5,
        title: "sprint".to_string(),
        changed: 1_759_000_000,
    }];
    Op::Commit { memo, outcome }
}

/// Memo 2 has a result and a five-page transcript; memos 1 and 3 have neither.
fn device(op: Op) -> World {
    let mut card: MemVfs = card_with(&[1, 2, 3].map(|n| (n, recording_bytes(30))));
    card.put(
        nota_core::card_path!("R0000002.TXT"),
        five_pages().as_bytes(),
    );
    seed(&mut card, vec![op]);
    org_device(card, MONDAY, true, false)
}

fn view_of(world: &World) -> ViewModel {
    match world.app.view() {
        ViewModel::Toast { under, .. } => *under,
        other => other,
    }
}

fn card_of(world: &World) -> MemoCardView {
    match view_of(world) {
        ViewModel::MemoCard(card) => card,
        other => panic!("the card: {other:?}"),
    }
}

fn bench_of(world: &World) -> WorkbenchView {
    match view_of(world) {
        ViewModel::Workbench(view) => view,
        other => panic!("the workbench: {other:?}"),
    }
}

fn detail_of(world: &World) -> MemoDetailView {
    match view_of(world) {
        ViewModel::MemoDetail(view) => view,
        other => panic!("the memo detail: {other:?}"),
    }
}

/// The memo list is newest first: 3, 2, 1. Memo 2 is the second row.
fn open_memo_2(world: &mut World) {
    open_memos(world);
    short(world, Button::B);
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
}

fn open_memo_3(world: &mut World) {
    open_memos(world);
    long(world, Button::B);
    assert_eq!(world.app.screen(), Screen::MemoDetail);
}

fn lines(card: &MemoCardView) -> Vec<String> {
    match &card.body {
        CardBody::Lines(lines) => lines.clone(),
        other => panic!("lines: {other:?}"),
    }
}

/// A memo with a five-page transcript. The short chord on its workbench shows `1/5`, B short `2/5`,
/// another short chord the summary, another the workbench, the long chord Home.
#[test]
fn the_chord_cycles_the_views_and_b_short_turns_the_pages() {
    let mut world = device(result_with_a_summary());
    open_memo_2(&mut world);
    assert_eq!(world.app.memo_view(), MemoView::Main);
    assert_eq!(bench_of(&world).chord, Some(Label::Text));
    assert_eq!(world.app.labels().chord, Some(Label::Text));

    chord_short(&mut world);
    assert_eq!(world.app.memo_view(), MemoView::Transcript { page: 0 });
    let card = card_of(&world);
    assert_eq!(
        (card.kind, card.page, card.pages),
        (CardKind::Transcript, 0, 5)
    );
    assert_eq!(card.number, 2);
    assert_eq!(card.chord, Label::Gist);
    assert_eq!(lines(&card).len(), 4);
    assert!(lines(&card)[0].ends_with("00"));
    let labels = world.app.labels();
    assert_eq!(labels.a, [None, Some(Label::Back)], "no previous page yet");
    assert_eq!(labels.b, [Some(Label::Down), None]);
    assert_eq!(labels.chord, Some(Label::Gist));
    assert_eq!(world.app.rail(), Rail::Expanded);

    short(&mut world, Button::B);
    let card = card_of(&world);
    assert_eq!((card.page, card.pages), (1, 5), "2/5");
    assert!(lines(&card)[0].ends_with("04"));
    assert_eq!(world.app.labels().a, [Some(Label::Up), Some(Label::Back)]);

    chord_short(&mut world);
    let card = card_of(&world);
    assert_eq!((card.kind, card.chord), (CardKind::Summary, Label::Memo));
    assert_eq!(world.app.memo_view(), MemoView::Summary { page: 0 });

    chord_short(&mut world);
    assert_eq!(world.app.memo_view(), MemoView::Main);
    assert_eq!(bench_of(&world).title, "Memo 2");

    chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.app.path().places().len(), 1, "the path is cleared");
}

/// The page clamps at both ends: A short on the first page and B short on the last do nothing
/// (and are not labelled).
#[test]
fn the_pages_do_not_wrap() {
    let mut world = device(result_with_a_summary());
    open_memo_2(&mut world);
    chord_short(&mut world);

    short(&mut world, Button::A);
    assert_eq!(card_of(&world).page, 0, "A short on the first page");
    for expected in 1..5 {
        short(&mut world, Button::B);
        assert_eq!(card_of(&world).page, expected);
    }
    assert_eq!(world.app.labels().b, [None, None], "the last page");
    short(&mut world, Button::B);
    assert_eq!(card_of(&world).page, 4, "B short on the last page");
    for expected in (0..4).rev() {
        short(&mut world, Button::A);
        assert_eq!(card_of(&world).page, expected);
    }
}

/// A card of several pages keeps the expanded rail on its last page, where B has nothing left to
/// do; the collapse after `P_RAIL_COLLAPSE` is the rail's own.
#[test]
fn the_last_page_keeps_the_expanded_rail_until_it_collapses_by_itself() {
    let mut world = device(result_with_a_summary());
    open_memo_2(&mut world);
    chord_short(&mut world);
    for _ in 0..4 {
        world.press(Button::B, ms(120));
        world.run_for(ms(300));
    }
    assert_eq!(card_of(&world).page, 4);
    assert_eq!(world.app.labels().b, [None, None]);
    assert_eq!(world.app.rail(), Rail::Expanded);
    world.run_for(ms(4_000));
    assert_eq!(world.app.rail(), Rail::Slim, "the collapse timer");
    assert_eq!(card_of(&world).page, 4, "the page stays");
}

/// The summary: bullets, tags and people in blocks, paged (the sim fits three blocks to a page).
#[test]
fn the_summary_lists_bullets_then_tags_and_people() {
    let mut world = device(result_with_a_summary());
    open_memo_2(&mut world);
    chord_short(&mut world);
    chord_short(&mut world);
    let first = card_of(&world);
    assert_eq!((first.page, first.pages), (0, 2));
    assert_eq!(
        first.body,
        CardBody::Blocks {
            blocks: vec![
                SummaryBlock::Bullet("Call back".into()),
                SummaryBlock::Bullet("Book the train".into()),
                SummaryBlock::Bullet("Dentist on Thursday".into()),
            ],
            skip: 0
        }
    );
    short(&mut world, Button::B);
    let last = card_of(&world);
    assert_eq!(
        last.body,
        CardBody::Blocks {
            blocks: vec![
                SummaryBlock::Bullet("Oat milk".into()),
                SummaryBlock::Tags("sprint".into()),
                SummaryBlock::People("Ana, Ben".into()),
            ],
            skip: 0
        }
    );
    assert_eq!(world.app.labels().chord, Some(Label::Memo));
}

/// A result with nothing in it says so; a memo without a result says why not.
#[test]
fn a_summary_without_content_or_result_says_its_state() {
    let mut world = device(memo_op(2, &[(1, "Call")], &[]));
    open_memo_2(&mut world);
    chord_short(&mut world);
    chord_short(&mut world);
    assert_eq!(card_of(&world).body, CardBody::State(StatusWord::NoSummary));

    let mut world = device(memo_op(2, &[(1, "Call")], &[]));
    open_memo_3(&mut world);
    assert_eq!(
        detail_of(&world).chord,
        Some(Label::Text),
        "the detail is Main"
    );
    chord_short(&mut world);
    assert_eq!(
        card_of(&world).body,
        CardBody::State(StatusWord::NotTranscribed),
        "no transcript: the memo's state word"
    );
    assert_eq!(
        world.app.rail(),
        Rail::Slim,
        "a state word is one page: B has nothing to do"
    );
    chord_short(&mut world);
    let card = card_of(&world);
    assert_eq!(card.body, CardBody::State(StatusWord::NotOrganised));
    assert_eq!((card.page, card.pages), (0, 1));
    chord_short(&mut world);
    assert_eq!(world.app.memo_view(), MemoView::Main);
    assert_eq!(detail_of(&world).chord, Some(Label::Text));
}

/// A long is BACK to where the memo screen came from, and the text goes with the memo screen.
#[test]
fn the_text_is_held_only_while_its_view_is_on_show() {
    let mut world = device(result_with_a_summary());
    assert_eq!(world.app.transcript_held(), None);
    open_memo_2(&mut world);
    assert_eq!(
        world.app.transcript_held(),
        None,
        "the workbench needs none"
    );
    chord_short(&mut world);
    let id = world.app.transcript_held();
    assert_eq!(id.map(|id| id.number()), Some(2));

    chord_short(&mut world);
    assert_eq!(world.app.transcript_held(), None, "the summary needs none");
    chord_short(&mut world);
    chord_short(&mut world);
    assert!(world.app.transcript_held().is_some());

    long(&mut world, Button::A);
    assert_eq!(world.app.screen(), Screen::Memos, "BACK to the list");
    assert_eq!(
        world.app.transcript_held(),
        None,
        "dropped with the memo screen"
    );
    assert_eq!(world.app.memo_view(), MemoView::Main);

    long(&mut world, Button::B);
    assert_eq!(world.app.memo_view(), MemoView::Main, "Main at every open");
    assert!(matches!(view_of(&world), ViewModel::Workbench(_)));
}

#[test]
fn the_long_chord_and_the_sleep_drop_the_text_too() {
    let mut world = device(result_with_a_summary());
    open_memo_2(&mut world);
    chord_short(&mut world);
    assert!(world.app.transcript_held().is_some());
    chord_long(&mut world);
    assert_eq!(world.app.screen(), Screen::Home);
    assert_eq!(world.app.transcript_held(), None);

    open_memo_2(&mut world);
    chord_short(&mut world);
    assert!(world.app.transcript_held().is_some());
    world.run_for(ms(300_000));
    assert_eq!(world.app.screen(), Screen::Standby, "the idle sleep");
    assert_eq!(world.app.transcript_held(), None);
}

/// The text is read once per opening of the view: paging asks the card for nothing.
#[test]
fn the_card_is_read_once_per_opening() {
    let mut world = device(result_with_a_summary());
    open_memo_2(&mut world);
    let reads = |world: &World| {
        world
            .asked()
            .iter()
            .filter(|fx| matches!(fx, Effect::Store(StoreCmd::Transcript(_))))
            .count()
    };
    assert_eq!(reads(&world), 0);
    chord_short(&mut world);
    short(&mut world, Button::B);
    short(&mut world, Button::B);
    short(&mut world, Button::A);
    assert_eq!(reads(&world), 1);
    chord_short(&mut world);
    chord_short(&mut world);
    chord_short(&mut world);
    assert_eq!(reads(&world), 2, "a second opening reads again");
}

/// A card that cannot be read says `Card error`, not an error screen.
#[test]
fn a_card_that_cannot_be_read_shows_card_error() {
    let mut world = device(result_with_a_summary());
    open_memo_2(&mut world);
    world.card().cut_power();
    chord_short(&mut world);
    assert_eq!(card_of(&world).body, CardBody::State(StatusWord::CardError));
}

/// The cards have no play control: a running playback is paused when the view leaves the
/// workbench, and the workbench has it paused.
#[test]
fn a_running_playback_pauses_when_a_card_opens() {
    let mut world = device(result_with_a_summary());
    open_memo_2(&mut world);
    long(&mut world, Button::B); // PLAY on the first stop
    assert_eq!(bench_of(&world).play, PlayState::Playing);
    chord_short(&mut world);
    assert!(matches!(view_of(&world), ViewModel::MemoCard(_)));
    chord_short(&mut world);
    chord_short(&mut world);
    assert_eq!(bench_of(&world).play, PlayState::Paused);
}

/// A memo whose transcript is still to come waits for it, if organising is on; with `ORGANISE` off
/// it will never be organised, and the card says so. Its transcript card says `Waiting for Wi-Fi`
/// (the state word of transcription).
#[test]
fn a_memo_waiting_for_its_transcript_says_so_on_both_cards() {
    for (organise, summary) in [
        (true, StatusWord::WaitingForTranscript),
        (false, StatusWord::NotOrganised),
    ] {
        let mut card: MemVfs = card_with(&[(1, recording_bytes(30)), (3, recording_bytes(30))]);
        queue_on(&mut card, &[3]);
        let mut world = org_device(card, MONDAY, organise, false);
        open_memo_3(&mut world);
        chord_short(&mut world);
        assert_eq!(
            card_of(&world).body,
            CardBody::State(StatusWord::WaitingForWifi)
        );
        chord_short(&mut world);
        assert_eq!(card_of(&world).body, CardBody::State(summary), "{organise}");
    }
}

/// The transcript view is on show while the transcription runs; when the text arrives the view
/// shows it, without leaving the view.
#[test]
fn the_transcript_view_fills_in_by_itself_when_the_transcription_arrives() {
    let mut card: MemVfs = card_with(&[(1, recording_bytes(30)), (3, recording_bytes(30))]);
    queue_on(&mut card, &[3]);
    let mut world = org_device(card, MONDAY, false, true);
    world.service.service_time = ms(8_000);
    world.service.script(
        id(3),
        [Reply::Text("Pick up the parcel on Friday".to_string())],
    );
    open_memo_3(&mut world);
    chord_short(&mut world);
    assert!(
        matches!(view_of(&world), ViewModel::MemoCard(_)),
        "the transcript view is on show"
    );
    assert!(
        matches!(card_of(&world).body, CardBody::State(_)),
        "no text yet: {:?}",
        card_of(&world).body
    );
    while state_of(&world, 3) != MemoState::Done && world.now() < ms(40_000) {
        world.run_for(ms(500));
    }
    assert_eq!(
        state_of(&world, 3),
        MemoState::Done,
        "the transcription finished under the open view"
    );
    world.run_for(ms(500));
    assert_eq!(world.app.transcript_held(), Some(id(3)));
    assert_eq!(
        lines(&card_of(&world)).join(" "),
        "Pick up the parcel on Friday",
        "the text arrived under the open view"
    );
    assert_eq!(world.app.memo_view().page(), 0);
}

/// Any other view stays as it is when the state changes under it (the summary shows its own state words).
#[test]
fn a_state_change_leaves_the_summary_view_where_it_is() {
    let mut card: MemVfs = card_with(&[(1, recording_bytes(30)), (3, recording_bytes(30))]);
    queue_on(&mut card, &[3]);
    let mut world = org_device(card, MONDAY, true, true);
    world.service.service_time = ms(8_000);
    world.service.script(
        id(3),
        [Reply::Text("Pick up the parcel on Friday".to_string())],
    );
    open_memo_3(&mut world);
    chord_short(&mut world);
    chord_short(&mut world);
    assert!(matches!(world.app.memo_view(), MemoView::Summary { .. }));
    world.run_for(ms(15_000));
    assert!(matches!(world.app.memo_view(), MemoView::Summary { .. }));
    assert_eq!(
        world.app.transcript_held(),
        None,
        "no transcript is read for the summary"
    );
}
