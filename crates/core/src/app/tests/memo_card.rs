// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo screen's views in the application: the chord cycles the views of a memo without a result, the read of
//! the transcript holds the press back until the text is here, a page follows its text when the
//! rail changes the card's size, and the text goes with the view. A pager whose width depends on
//! the rail stands in for the drawer.

use super::playback::detail;
use super::*;
use crate::nav::{Label, Rail};
use crate::paging::{Pager, TextBox, TranscriptError, TranscriptText};
use crate::view::{CardBody, CardKind, MemoView};

/// 10 characters a line on the expanded rail, 20 on the slim one; 6 pixels a character.
fn text(rail: Rail) -> TextBox {
    TextBox {
        lines: 4,
        width: if rail == Rail::Expanded { 60 } else { 120 },
    }
}

fn measure(text: &str) -> i32 {
    text.chars().count() as i32 * 6
}

fn blocks(_: Rail, _: &[crate::view::SummaryBlock]) -> Vec<crate::paging::PageStart> {
    vec![crate::paging::PageStart::FIRST]
}

fn pager() -> Pager {
    Pager {
        text,
        measure,
        blocks,
        bench: |_, _, bullets| crate::paging::Fit {
            lines: bullets.len(),
            rows: 5,
        },
    }
}

/// `word00 word01 … word39`: a line of the expanded card each (10 pages), three of the slim one's
/// (12 words a page, 4 pages by 12 lines of 3).
fn forty_words() -> TranscriptText {
    let words: Vec<String> = (0..40).map(|n| format!("word{n:02}")).collect();
    TranscriptText::new(&words.join(" "))
}

fn card(rig: &Rig) -> crate::view::MemoCardView {
    match rig.view() {
        ViewModel::MemoCard(card) => card,
        other => panic!("the card: {other:?}"),
    }
}

/// The detail of memo 3 with the pager set, the chord pressed and the text delivered.
fn transcript_open() -> Rig {
    let mut rig = detail();
    rig.app.set_pager(pager());
    rig.chord_short(3_000);
    rig.store(3_100, StoreEvent::Transcript(id(3), Ok(forty_words())));
    rig
}

#[test]
fn the_press_that_opens_the_transcript_waits_for_the_text() {
    let mut rig = detail();
    rig.app.set_pager(pager());
    let fx = rig.chord_short(3_000);
    assert!(
        has(&fx, &Effect::Store(StoreCmd::Transcript(id(3)))),
        "{fx:?}"
    );
    assert_eq!(Rig::renders(&fx), 0, "no card without its text: {fx:?}");
    assert_eq!(rig.app.memo_view(), MemoView::Transcript { page: 0 });
    let fx = rig.store(3_100, StoreEvent::Transcript(id(3), Ok(forty_words())));
    assert_eq!(Rig::renders(&fx), 1, "{fx:?}");
    let card = card(&rig);
    assert_eq!(
        (card.kind, card.page, card.pages),
        (CardKind::Transcript, 0, 10)
    );
}

#[test]
fn a_page_follows_its_text_when_the_rail_collapses() {
    let mut rig = transcript_open();
    for n in 0..4 {
        rig.short(Button::B, 3_500 + 400 * n);
    }
    let before = card(&rig);
    assert_eq!((before.page, before.pages), (4, 10));
    let CardBody::Lines(lines) = &before.body else {
        panic!("lines")
    };
    assert_eq!(lines[0], "word16", "ten characters: one word to a line");
    rig.advance_to(20_000);
    assert_eq!(rig.app.rail(), Rail::Slim);
    let after = card(&rig);
    assert_eq!(after.pages, 4, "three words to a line, twelve to a page");
    assert_eq!(after.page, 1, "the page that holds word16");
    let CardBody::Lines(lines) = &after.body else {
        panic!("lines")
    };
    assert!(lines.join(" ").contains("word16"), "{lines:?}");
}

#[test]
fn a_page_beyond_a_shorter_table_is_clamped() {
    let mut rig = transcript_open();
    for n in 0..9 {
        rig.short(Button::B, 3_300 + 200 * n);
    }
    assert_eq!(card(&rig).page, 9);
    rig.advance_to(20_000);
    let card = card(&rig);
    assert_eq!(
        (card.page, card.pages),
        (3, 4),
        "the last page of the new table"
    );
}

#[test]
fn the_text_is_asked_once_and_dropped_when_the_view_is_left() {
    let mut rig = transcript_open();
    assert_eq!(rig.app.transcript_held(), Some(id(3)));
    for n in 0..3 {
        let fx = rig.short(Button::B, 3_500 + 400 * n);
        assert!(!fx
            .iter()
            .any(|e| matches!(e, Effect::Store(StoreCmd::Transcript(_)))));
    }
    rig.chord_short(6_000);
    assert_eq!(rig.app.memo_view(), MemoView::Summary { page: 0 });
    assert_eq!(rig.app.transcript_held(), None, "the summary needs no text");
    rig.chord_short(7_000);
    rig.chord_short(8_000);
    rig.store(8_100, StoreEvent::Transcript(id(3), Ok(forty_words())));
    assert_eq!(rig.app.transcript_held(), Some(id(3)));
    rig.long(Button::A, 9_000);
    assert_eq!(rig.app.screen(), Screen::Memos);
    assert_eq!(rig.app.transcript_held(), None, "gone with the memo screen");
    assert_eq!(rig.app.memo_view(), MemoView::Main);
}

#[test]
fn an_answer_for_another_memo_or_a_late_one_is_dropped() {
    let mut rig = detail();
    rig.app.set_pager(pager());
    rig.chord_short(3_000);
    let fx = rig.store(3_050, StoreEvent::Transcript(id(2), Ok(forty_words())));
    assert_eq!(Rig::renders(&fx), 0, "memo 3's text has not come: {fx:?}");
    let fx = rig.store(3_100, StoreEvent::Transcript(id(3), Ok(forty_words())));
    assert_eq!(Rig::renders(&fx), 1);
    rig.chord_short(3_500);
    rig.store(3_600, StoreEvent::Transcript(id(3), Ok(forty_words())));
    assert_eq!(rig.app.transcript_held(), None, "the view was left");
}

#[test]
fn a_missing_file_and_a_card_error_are_words() {
    let mut rig = detail();
    rig.app.set_pager(pager());
    rig.chord_short(3_000);
    rig.store(
        3_100,
        StoreEvent::Transcript(id(3), Err(TranscriptError::Missing)),
    );
    assert_eq!(
        card(&rig).body,
        CardBody::State(crate::format::StatusWord::NotTranscribed)
    );
    let mut rig = detail();
    rig.app.set_pager(pager());
    rig.chord_short(3_000);
    rig.store(
        3_100,
        StoreEvent::Transcript(id(3), Err(TranscriptError::Card)),
    );
    assert_eq!(
        card(&rig).body,
        CardBody::State(crate::format::StatusWord::CardError)
    );
}

#[test]
fn a_card_without_a_pager_shows_the_state_word_and_never_pages() {
    let mut rig = detail();
    rig.chord_short(3_000);
    rig.store(3_100, StoreEvent::Transcript(id(3), Ok(forty_words())));
    let card = card(&rig);
    assert_eq!((card.page, card.pages), (0, 1));
    assert!(matches!(card.body, CardBody::State(_)));
}

#[test]
fn the_chord_word_names_the_view_it_leads_to_on_every_view() {
    let mut rig = transcript_open();
    assert_eq!(rig.app.labels().chord, Some(Label::Gist));
    rig.chord_short(4_000);
    assert_eq!(rig.app.labels().chord, Some(Label::Memo));
    rig.chord_short(5_000);
    assert_eq!(rig.app.labels().chord, Some(Label::Text));
    assert!(matches!(rig.view(), ViewModel::MemoDetail(_)));
}
