// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memo screen's views: the
//! workbench with the chord's word (`TEXT`, `GIST`, `MEMO`: the view it leads to), the transcript
//! in ROW and the summary in BODY with the workbench's bullets, then `TAGS` and `PEOPLE`, in the big
//! card (`screens::card::big_card`, the dialog's frame and hard shadow nearly full size) with the view's name
//! and `n/m` on its top line, paged by `nota_core::paging::pages`, and the state word of a memo
//! without one. B short is the next page and A short the previous, labelled `DOWN` and `UP` only
//! where they act; A long BACK. A card of one page gives B no gesture: the slim rail.

use nota_core::format::StatusWord;
use nota_core::nav::{Label, Rail};
use nota_core::paging::{page_lines, pages, summary_page};
use nota_core::transcribe::session::Glyph;
use nota_core::transcribe::state::Reason;
use nota_core::view::{CardBody, CardKind, Chrome, MemoCardView, PlayState, Stop, SummaryBlock};
use nota_core::{BatteryReading, Theme};
use nota_ui::screens::memo_card::memo_card;
use nota_ui::screens::workbench::workbench;
use nota_ui::{pager, Scene, EN};

use super::super::workbench::organised;
use crate::Fixture;

use super::super::Fallible;

const TRANSCRIPT: &str = "Okay so for the sprint review on Thursday we need the demo build on \
    the board by noon, Ana takes the slides and I will write up the open questions about the \
    battery. The dentist called, the appointment moves to next Thursday at three, so I have to \
    leave the review a bit early. Remind me to bring the insurance card. Also we still have to \
    order oat milk for the office and book the train to Hamburg for the workshop in November, \
    ideally the early one on Monday so we are there before ten.";

/// „Anführungszeichen“, `’`, `äöüß`, a dash, the euro and the degree sign on the card.
const GERMAN: &str = "Ana sagte: „Die Anführungszeichen müssen stimmen“ und ’s war \
    schön – größer als 12° oder 5 € ¿Qué tal? Übung, Äpfel, Öl, Straße; café, Zoë, Łukasz.";

const GERMAN_BULLETS: [&str; 3] = [
    "„Anführungszeichen“ prüfen",
    "Größe 12° – Preis 5 €",
    "Äpfel, Öl und Übung für Müller & Söhne",
];

/// Bullets of many lines, wrapped in full and going on over the second page.
const LONG_BULLETS: [&str; 3] = [
    "Demo build on the board by noon, Ana brings the slides",
    "Dentist moved to next Thursday at 15:00, so leave the review early and bring the insurance card",
    "Book the early train to Hamburg on Monday, two seats",
];

const BULLETS: [&str; 6] = [
    "Demo build on the board by noon",
    "Ana takes the slides",
    "Dentist moved to next Thursday at 15:00",
    "Bring the insurance card",
    "Order oat milk",
    "Book the train to Hamburg for Monday",
];

fn chrome(rail: Rail) -> Chrome {
    Chrome {
        battery: BatteryReading::new(3900, 80).unwrap_or_else(BatteryReading::none),
        web: None,
        rail,
        glyph: Glyph::ABSENT,
    }
}

/// The transcript's card on `rail`: page `page` (clamped) of the sample transcript.
fn text_card(rail: Rail, page: usize) -> MemoCardView {
    text_card_of(TRANSCRIPT, rail, page)
}

fn text_card_of(text: &str, rail: Rail, page: usize) -> MemoCardView {
    let pager = pager();
    let room = (pager.text)(rail);
    let starts = pages(text, room.lines, room.width, pager.measure);
    let pages = starts.len().max(1);
    let page = page.min(pages - 1);
    let lines = page_lines(text, &starts, page, room.lines, room.width, pager.measure);
    card(
        CardKind::Transcript,
        CardBody::Lines(lines),
        (page, pages),
        rail,
    )
}

/// The summary's card on `rail`: page `page` (clamped) of the sample summary.
fn summary_card(rail: Rail, page: usize) -> MemoCardView {
    summary_card_of(&BULLETS, rail, page)
}

fn summary_card_of(bullets: &[&str], rail: Rail, page: usize) -> MemoCardView {
    let mut blocks: Vec<SummaryBlock> = bullets
        .iter()
        .map(|b| SummaryBlock::Bullet((*b).to_string()))
        .collect();
    blocks.push(SummaryBlock::Tags("sprint, dentist, travel".to_string()));
    blocks.push(SummaryBlock::People("Ana, Ben".to_string()));
    summary_blocks_card(&blocks, rail, page)
}

fn summary_blocks_card(blocks: &[SummaryBlock], rail: Rail, page: usize) -> MemoCardView {
    let starts = (pager().blocks)(rail, blocks);
    let pages = starts.len().max(1);
    let page = page.min(pages - 1);
    card(
        CardKind::Summary,
        summary_page(blocks, &starts, page),
        (page, pages),
        rail,
    )
}

fn state_card(kind: CardKind, word: StatusWord) -> MemoCardView {
    card(kind, CardBody::State(word), (0, 1), Rail::Slim)
}

fn card(kind: CardKind, body: CardBody, (page, pages): (usize, usize), rail: Rail) -> MemoCardView {
    let chord = match kind {
        CardKind::Transcript => Label::Gist,
        CardKind::Summary => Label::Memo,
    };
    MemoCardView {
        kind,
        body,
        page,
        pages,
        number: 48,
        chord,
        chrome: chrome(rail),
    }
}

/// A card of one page gives B no gesture, so the device shows it on the slim rail.
fn on_rail(make: impl Fn(Rail) -> MemoCardView) -> MemoCardView {
    let expanded = make(Rail::Expanded);
    if expanded.pages == 1 {
        make(Rail::Slim)
    } else {
        expanded
    }
}

fn scene(card: &MemoCardView) -> Scene {
    memo_card(card, &EN)
}

/// The workbench of the sample memo with the chord's word of its next view.
fn bench(rail: Rail) -> Fallible<Scene> {
    let mut view = organised(Stop::Play, PlayState::Stopped)?;
    view.chrome.rail = rail;
    Ok(workbench(&view, &EN))
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut sheets: Vec<(String, Scene, Theme)> = Vec::new();
    let mut add = |name: &str, scene: Scene, theme: Theme| {
        sheets.push((format!("views_{name}"), scene, theme));
    };

    add("memo", bench(Rail::Expanded)?, Theme::NORMAL);
    add("memo_inverted", bench(Rail::Expanded)?, Theme::INVERTED);
    add("memo_slim", bench(Rail::Slim)?, Theme::NORMAL);

    let count = text_card(Rail::Expanded, 0).pages;
    for page in 0..count {
        let card = on_rail(|rail| text_card(rail, page));
        add(&format!("text_{}", page + 1), scene(&card), Theme::NORMAL);
    }
    let first = scene(&on_rail(|rail| text_card(rail, 0)));
    add("text_1_inverted", first, Theme::INVERTED);
    add(
        "text_slim_1",
        scene(&text_card(Rail::Slim, 0)),
        Theme::NORMAL,
    );
    add(
        "text_slim_2",
        scene(&text_card(Rail::Slim, 1)),
        Theme::NORMAL,
    );
    for (name, word) in [
        ("not_transcribed", StatusWord::NotTranscribed),
        ("waiting", StatusWord::WaitingForWifi),
        ("transcribing", StatusWord::Transcribing),
        ("no_speech", StatusWord::NoSpeech),
        ("failed", StatusWord::Failed(Reason::RejectedAudio)),
    ] {
        let card = state_card(CardKind::Transcript, word);
        add(&format!("text_{name}"), scene(&card), Theme::NORMAL);
    }

    let summary_count = summary_card(Rail::Expanded, 0).pages;
    for page in 0..summary_count {
        let card = on_rail(|rail| summary_card(rail, page));
        add(
            &format!("summary_{}", page + 1),
            scene(&card),
            Theme::NORMAL,
        );
    }
    let first = scene(&on_rail(|rail| summary_card(rail, 0)));
    add("summary_1_inverted", first, Theme::INVERTED);
    add(
        "summary_slim_1",
        scene(&summary_card(Rail::Slim, 0)),
        Theme::NORMAL,
    );
    let long: Vec<SummaryBlock> = LONG_BULLETS
        .iter()
        .map(|b| SummaryBlock::Bullet((*b).to_string()))
        .collect();
    let long_count = summary_blocks_card(&long, Rail::Expanded, 0).pages;
    for page in 0..long_count {
        let card = on_rail(|rail| summary_blocks_card(&long, rail, page));
        add(
            &format!("summary_long_{}", page + 1),
            scene(&card),
            Theme::NORMAL,
        );
    }
    for page in 0..summary_blocks_card(&long, Rail::Slim, 0).pages {
        let card = summary_blocks_card(&long, Rail::Slim, page);
        add(
            &format!("summary_long_slim_{}", page + 1),
            scene(&card),
            Theme::NORMAL,
        );
    }
    for (name, word) in [
        ("not_organised", StatusWord::NotOrganised),
        ("waiting", StatusWord::WaitingForTranscript),
    ] {
        let card = state_card(CardKind::Summary, word);
        add(&format!("summary_{name}"), scene(&card), Theme::NORMAL);
    }

    add(
        "chars_text",
        scene(&on_rail(|rail| text_card_of(GERMAN, rail, 0))),
        Theme::NORMAL,
    );
    add(
        "chars_summary",
        scene(&on_rail(|rail| summary_card_of(&GERMAN_BULLETS, rail, 0))),
        Theme::NORMAL,
    );

    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(&name, scene, theme))
        .collect())
}
