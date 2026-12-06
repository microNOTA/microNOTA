// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The questions pages: the waiting questions with their memo, pending change and candidates, one
//! question with the recording of its answer and the **yes** and **drop** it offers, the two days
//! of the small hours' question as buttons (also in a memo's result), and the
//! confirmation before a drop. The question's text is the model's and every title is the user's: it
//! goes through [`Html::text`] and nowhere else. A question without text is worded by the page.

use nota_core::agenda::model::QuestionId;
use nota_core::date::CivilDate;
use nota_core::format::{fmt_duration, fmt_memo_title, fmt_recorded};
use nota_core::tz::TzRule;

use super::{layout, strings, Notice, Readouts, Section};
use crate::backend::{MemoTx, PendingChange, WaitingQuestion};
use crate::html::Html;

/// The words of the question, or the page's own where the model gave none.
fn text_of(question: &WaitingQuestion) -> &str {
    if question.text.trim().is_empty() {
        strings::QUESTION_NO_TEXT
    } else {
        &question.text
    }
}

/// The title of the question's memo: the generated one, or `Memo 048`.
fn memo_title(question: &WaitingQuestion) -> String {
    let title = question.memo_title.trim();
    if title.is_empty() {
        fmt_memo_title(question.memo)
    } else {
        title.to_string()
    }
}

fn asked_line(question: &WaitingQuestion, tz: &TzRule) -> Option<String> {
    fmt_recorded(question.asked, tz).map(|when| strings::qst_asked(&when))
}

/// The list page (`/questions`), oldest first.
pub fn list(
    questions: &[WaitingQuestion],
    tz: &TzRule,
    notice: Option<Notice>,
    readouts: &Readouts,
) -> Html {
    let mut main = Html::new();
    main.raw("<div class=\"ttl\"><h1>")
        .text(strings::NAV_QUESTIONS)
        .raw("<small>")
        .text(&strings::qst_waiting(questions.len()))
        .raw("</small></h1><span class=\"lbl dim\">")
        .text(strings::QST_ORDER)
        .raw("</span></div>");
    if questions.is_empty() {
        main.raw("<p class=\"empty\">")
            .text(strings::QST_NONE)
            .raw("</p>");
    } else {
        main.raw("<ol class=\"rows\">");
        for question in questions {
            row(&mut main, question, tz);
        }
        main.raw("</ol>");
    }
    layout(
        Some(Section::Questions),
        strings::NAV_QUESTIONS,
        notice,
        readouts,
        &main,
    )
}

/// One row: the question over its memo and day, its pending change and its candidates.
fn row(main: &mut Html, question: &WaitingQuestion, tz: &TzRule) {
    let text = text_of(question);
    main.raw("<li><a class=\"row\" href=\"")
        .text(&strings::question_card_link(question.id))
        .raw("\" aria-label=\"")
        .text(strings::QST_OPEN_LABEL)
        .text(text)
        .raw("\"><span class=\"t\">")
        .text(text)
        .raw("<span class=\"s dim\">");
    main.text(&strings::qst_memo(&memo_title(question)));
    if let Some(asked) = asked_line(question, tz) {
        main.text(strings::SEP).text(&asked);
    }
    main.raw("</span><span class=\"s dim\">")
        .text(&strings::qst_pending(&question.pending))
        .raw("</span>");
    if !question.candidates.is_empty() {
        main.raw("<span class=\"s dim\">")
            .text(&strings::qst_candidate_titles(&question.candidates))
            .raw("</span>");
    }
    main.raw("</span><span class=\"r\">");
    if question.answer.is_some() {
        main.raw("<span class=\"pill\">")
            .text(strings::QST_ANSWERED_MARK)
            .raw("</span>");
    }
    main.raw("</span></a>");
    if let PendingChange::Day { began, other, .. } = question.pending {
        pick_forms(main, question.id, began, other);
    }
    main.raw("</li>");
}

/// The two buttons of the small hours' question, each naming its day: plain
/// forms, so they work without a script.
pub(super) fn pick_forms(main: &mut Html, id: QuestionId, began: CivilDate, other: CivilDate) {
    main.raw("<div class=\"actions\">");
    for (n, day) in [(1, began), (2, other)] {
        let day = strings::qst_pick_day(day);
        main.raw("<form method=\"post\" action=\"/q/")
            .display(id.get())
            .raw("/pick/")
            .display(n)
            .raw("\"><button type=\"submit\" aria-label=\"")
            .text(strings::QST_PICK_LABEL)
            .text(&day)
            .raw("\">")
            .text(&day)
            .raw("</button></form>");
    }
    main.raw("</div>");
}

fn open(main: &mut Html, label: &str) {
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(label)
        .raw("</span></div>");
}

fn paragraph(main: &mut Html, text: &str) {
    main.raw("<p class=\"dim\">").text(text).raw("</p>");
}

/// One question (`/q/{id}`): `answer` is the transcription of its answer recording, when it has
/// one.
pub fn detail(
    question: &WaitingQuestion,
    answer: Option<&MemoTx>,
    tz: &TzRule,
    notice: Option<Notice>,
    readouts: &Readouts,
) -> Html {
    layout(
        Some(Section::Questions),
        strings::NAV_QUESTIONS,
        notice,
        readouts,
        &detail_body(question, answer, tz),
    )
}

/// What the question page shows inside the shell, and what the edit card holds.
pub fn detail_body(question: &WaitingQuestion, answer: Option<&MemoTx>, tz: &TzRule) -> Html {
    let text = text_of(question);
    let mut main = Html::new();
    main.raw("<div class=\"eyebrow lbl\"><span>")
        .text(strings::QST_EYEBROW)
        .raw("</span>");
    if let Some(asked) = asked_line(question, tz) {
        main.raw("<span>").text(&asked).raw("</span>");
    }
    main.raw("</div><h2 class=\"big\">").text(text).raw("</h2>");
    memo_block(&mut main, question);
    pending_block(&mut main, question);
    candidates_block(&mut main, question);
    answer_block(&mut main, question, answer, tz);
    actions(&mut main, question);
    main
}

fn memo_block(main: &mut Html, question: &WaitingQuestion) {
    open(main, strings::QST_BLOCK_MEMO);
    main.raw("<p><a href=\"/r/")
        .display(question.memo.number())
        .raw("\">")
        .text(&memo_title(question))
        .raw("</a></p></section>");
}

fn pending_block(main: &mut Html, question: &WaitingQuestion) {
    open(main, strings::QST_BLOCK_PENDING);
    main.raw("<p>")
        .text(&strings::qst_pending(&question.pending))
        .raw("</p>");
    if let PendingChange::Change { phrase, .. } = &question.pending {
        if !phrase.is_empty() {
            main.raw("<p class=\"dim\">")
                .text(strings::QST_WORDS)
                .text(phrase)
                .raw("</p>");
        }
    }
    main.raw("</section>");
}

fn candidates_block(main: &mut Html, question: &WaitingQuestion) {
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::QST_BLOCK_CANDIDATES)
        .raw("</span><span>")
        .text(&strings::qst_candidates_count(question.candidates.len()))
        .raw("</span></div>");
    if question.candidates.is_empty() {
        paragraph(main, strings::QST_NO_CANDIDATES);
    } else {
        main.raw("<ul class=\"bul\">");
        for candidate in &question.candidates {
            main.raw("<li><a href=\"")
                .text(&strings::qst_item_link(candidate.item))
                .raw("\">")
                .text(&strings::qst_candidate(candidate))
                .raw("</a> <span class=\"s dim\">")
                .text(strings::qst_kind(candidate.item))
                .raw("</span></li>");
        }
        main.raw("</ul>");
    }
    main.raw("</section>");
}

/// The recording of the answer, playable, with its transcript once it has one; or why there is
/// none.
fn answer_block(
    main: &mut Html,
    question: &WaitingQuestion,
    transcription: Option<&MemoTx>,
    tz: &TzRule,
) {
    let Some(answer) = question.answer else {
        open(main, strings::QST_BLOCK_ANSWER);
        paragraph(main, strings::QST_NO_ANSWER);
        main.raw("</section>");
        return;
    };
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::QST_BLOCK_ANSWER)
        .raw("</span><span>")
        .text(&fmt_duration(answer.length_secs))
        .raw("</span></div><audio controls preload=\"none\" src=\"/r/")
        .display(answer.id.number())
        .raw(".wav\" aria-label=\"")
        .text(strings::QST_ANSWER_LABEL)
        .text(text_of(question))
        .raw("\"></audio>");
    match transcription.and_then(|tx| tx.transcript.as_ref()) {
        Some(transcript) => {
            main.raw("<p class=\"meta\">").text(strings::TRANSCRIBED);
            if let Some(when) = fmt_recorded(transcript.at, tz) {
                main.raw(" ").text(&when);
            }
            main.raw("</p><div class=\"tx\">");
            for part in strings::qst_paragraphs(&transcript.text) {
                main.raw("<p>").text(part).raw("</p>");
            }
            main.raw("</div>");
        }
        None => paragraph(main, strings::QST_ANSWER_WAITING),
    }
    paragraph(main, strings::QST_ANSWER_KEPT);
    main.raw("</section>");
}

/// **Yes** where it is offered and **drop**.
fn actions(main: &mut Html, question: &WaitingQuestion) {
    if question.yes_offered {
        paragraph(main, strings::QST_YES_NOTE);
    }
    if let PendingChange::Day { began, other, .. } = question.pending {
        paragraph(main, strings::QST_PICK_NOTE);
        pick_forms(main, question.id, began, other);
    }
    main.raw("<div class=\"actions\">");
    if question.yes_offered {
        main.raw("<form method=\"post\" action=\"/q/")
            .display(question.id.get())
            .raw("/yes\"><button type=\"submit\">")
            .text(strings::QST_YES)
            .raw("</button></form> ");
    }
    main.raw("<a class=\"button danger\" href=\"/q/")
        .display(question.id.get())
        .raw("/drop\">")
        .text(strings::QST_DROP)
        .raw("</a></div>");
}

/// The confirmation before a drop.
pub fn confirm_drop(question: &WaitingQuestion, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::QST_DROP_TITLE)
        .raw("</h1><section class=\"card\"><p class=\"when\">")
        .text(text_of(question))
        .raw("</p><p>")
        .text(strings::QST_DROP_QUESTION)
        .raw("</p><form method=\"post\" action=\"/q/")
        .display(question.id.get())
        .raw("/drop\"><button type=\"submit\" class=\"danger\">")
        .text(strings::QST_DROP)
        .raw("</button> <a class=\"button\" href=\"/q/")
        .display(question.id.get())
        .raw("\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Questions),
        strings::QST_DROP_TITLE,
        None,
        readouts,
        &main,
    )
}
