// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A question, drawn by the real `nota_ui::screens::question` from the sample views below: the text in BODY, the pending change in a LABEL line, the
//! candidates numbered in 18 px rows (so an answer can say "the second"), the answer's state, and
//! the cursor items as a row of pills at the bottom (`ANSWER` or `PLAY`, `YES` when offered,
//! `DROP`), the cursor's pill filled; the B long label follows the item (`REC`, `PLAY`, `YES`,
//! `DROP`).

use nota_core::agenda::model::{ChangeKind, QuestionId};
use nota_core::view::{AnswerState, CandidateLine, PendingView, QuestionItem, QuestionView};
use nota_core::Theme;
use nota_ui::screens::question::question;
use nota_ui::EN;

use super::{chrome, date};
use crate::{need, Fallible, Fixture};

// --- the sample questions ----------------------------------------------------------------------

fn candidate(
    number: u8,
    title: &str,
    day: Option<(u8, u8)>,
    minute: Option<u16>,
) -> Fallible<CandidateLine> {
    Ok(CandidateLine {
        number,
        title: title.to_string(),
        is_event: true,
        day: match day {
            Some((m, d)) => Some(date(m, d)?),
            None => None,
        },
        minute,
    })
}

pub(super) fn which_dentist(answer: AnswerState, cursor: usize) -> Fallible<QuestionView> {
    let items = if answer == AnswerState::None {
        vec![QuestionItem::Answer, QuestionItem::Drop]
    } else {
        vec![QuestionItem::Answer, QuestionItem::Play, QuestionItem::Drop]
    };
    Ok(QuestionView {
        id: need(QuestionId::new(1), "question id")?,
        text: Some("Which dentist appointment did you mean to move?".to_string()),
        pending: PendingView::Change {
            kind: ChangeKind::RescheduleEvent,
            new_date: Some(date(10, 29)?),
            new_minute: Some(15 * 60),
        },
        candidates: vec![
            candidate(1, "Dentist", Some((10, 22)), Some(15 * 60))?,
            candidate(2, "Dentist, check-up", Some((11, 5)), Some(9 * 60))?,
            candidate(3, "Dentist for Ana", Some((11, 12)), None)?,
        ],
        answer,
        items,
        cursor,
        playing: false,
        chrome: chrome(),
    })
}

fn repeat() -> Fallible<QuestionView> {
    Ok(QuestionView {
        id: need(QuestionId::new(2), "question id")?,
        text: Some("Repeat the sprint review every week until when?".to_string()),
        pending: PendingView::Series {
            title: "Sprint review".to_string(),
        },
        candidates: Vec::new(),
        answer: AnswerState::Failed,
        items: vec![QuestionItem::Answer, QuestionItem::Drop],
        cursor: 0,
        playing: false,
        chrome: chrome(),
    })
}

fn yes_offered() -> Fallible<QuestionView> {
    Ok(QuestionView {
        id: need(QuestionId::new(3), "question id")?,
        text: None,
        pending: PendingView::Change {
            kind: ChangeKind::Done,
            new_date: None,
            new_minute: None,
        },
        candidates: vec![candidate(
            1,
            "Send the invoice to Berger",
            Some((10, 21)),
            None,
        )?],
        answer: AnswerState::None,
        items: vec![QuestionItem::Answer, QuestionItem::Yes, QuestionItem::Drop],
        cursor: 1,
        playing: false,
        chrome: chrome(),
    })
}

/// An answer recorded and waiting: `PLAY` is the first item, and `YES` is offered after it.
fn answer_playing(playing: bool) -> Fallible<QuestionView> {
    let mut view = yes_offered()?;
    view.text = Some("Did you mean to mark the invoice as done?".to_string());
    view.answer = AnswerState::Waiting;
    view.items = vec![QuestionItem::Play, QuestionItem::Yes, QuestionItem::Drop];
    view.cursor = 0;
    view.playing = playing;
    Ok(view)
}

/// Ten candidates: only the rows above the items are drawn.
fn many_candidates() -> Fallible<QuestionView> {
    let mut view = which_dentist(AnswerState::None, 0)?;
    view.candidates = (1..=10)
        .map(|n| candidate(n, "Dentist", Some((10, 20 + (n % 7))), Some(15 * 60)))
        .collect::<Fallible<Vec<_>>>()?;
    Ok(view)
}

/// The model gave no words and nothing is to choose from: the device asks for the item.
fn device_words() -> Fallible<QuestionView> {
    Ok(QuestionView {
        id: need(QuestionId::new(4), "question id")?,
        text: None,
        pending: PendingView::Reminder {
            title: "Call the dentist".to_string(),
        },
        candidates: Vec::new(),
        answer: AnswerState::None,
        items: vec![QuestionItem::Answer, QuestionItem::Drop],
        cursor: 0,
        playing: false,
        chrome: chrome(),
    })
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let sheets = vec![
        (
            "ag_question",
            question(&which_dentist(AnswerState::None, 0)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_question_answer_waiting",
            question(&which_dentist(AnswerState::Waiting, 1)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_question_drop",
            question(&which_dentist(AnswerState::None, 1)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_question_repeat",
            question(&repeat()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_question_yes",
            question(&yes_offered()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_question_play",
            question(&answer_playing(false)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_question_play_pause",
            question(&answer_playing(true)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_question_many_candidates",
            question(&many_candidates()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_question_device_words",
            question(&device_words()?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_question_inverted",
            question(&which_dentist(AnswerState::None, 0)?, &EN),
            Theme::INVERTED,
        ),
    ];
    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(name, scene, theme))
        .collect())
}
