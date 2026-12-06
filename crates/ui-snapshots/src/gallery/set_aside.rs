// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The set-aside sheet: a set-aside memo's two-line state with its reason, the `RETRY` stop between the strip and
//! `DELETE`, the toast `Queued`, the memo list's set-aside mark beside the transcription and organising marks, and an
//! answer recording set aside on its question. Every picture is the real drawer's scene over a view of the real
//! `nota_core::view` models: `memo_detail`, `memos`, `question` and `toast::over`. `walk` walks the screens.

use nota_core::agenda::model::{ChangeKind, QuestionId};
use nota_core::format::StatusWord;
use nota_core::nav::{Label, Rail};
use nota_core::organise::answer::OrgReason;
use nota_core::transcribe::answer::{Class, NetKind};
use nota_core::transcribe::session::Glyph;
use nota_core::transcribe::state::{MemoState, Reason};
use nota_core::tz::UTC;
use nota_core::view::ListHeader;
use nota_core::view::{
    AnswerState, CandidateLine, CardBody, CardKind, Chrome, Mark, MemoCardView, MemoDetailView,
    MemosKind, MemosView, PendingView, PlayState, Preview, QuestionItem, QuestionView, Subject,
    ToastKind, ToastView,
};
use nota_core::{BatteryReading, Theme};
use nota_ui::screens::memo_card::memo_card;
use nota_ui::screens::memo_detail::memo_detail;
use nota_ui::screens::memos::memos;
use nota_ui::screens::question::question;
use nota_ui::screens::toast;
use nota_ui::{Scene, EN};

use crate::{at, id, model, need, Dates, Fallible, Fixture};

fn battery() -> BatteryReading {
    BatteryReading::new(3900, 80).unwrap_or_else(BatteryReading::none)
}

fn chrome() -> Chrome {
    Chrome {
        battery: battery(),
        web: None,
        rail: Rail::Expanded,
        glyph: Glyph::ABSENT,
    }
}

/// The memo that was set aside, no title yet (`Memo 048`), the cursor on item `cursor`: `PLAY` 0, `RETRY` 1,
/// `DELETE` 2 while the preview says set aside.
fn bench(cursor: usize, preview: Preview) -> Fallible<MemoDetailView> {
    Ok(MemoDetailView {
        subject: Subject {
            id: id(48)?,
            recorded_at: Some(at(22, 9, 10)?),
            tz: UTC,
        },
        title: "Memo 048".to_string(),
        length_secs: 185,
        play: PlayState::Stopped,
        elapsed_secs: 0,
        cursor,
        preview,
        battery: battery(),
        web: None,
        rail: Rail::Expanded,
        glyph: Glyph::ABSENT,
        chord: Some(Label::Text),
    })
}

/// A memo set aside in transcription for the failure `class`.
fn aside(cursor: usize, class: Class) -> Fallible<Scene> {
    let state = MemoState::SetAside(Reason::Transient(class));
    Ok(memo_detail(&bench(cursor, Preview::State(state))?, &EN))
}

/// The reasons a memo can be set aside for, from the class of the last failure.
fn reasons() -> [(&'static str, Class); 6] {
    [
        ("timeout", Class::Net(NetKind::Timeout)),
        ("lost", Class::Net(NetKind::Lost)),
        ("source", Class::Net(NetKind::Source)),
        ("http503", Class::http(503)),
        ("http200", Class::http(200)),
        ("incomplete", Class::Incomplete),
    ]
}

// --- the cards -----------------------------------------------------------------------------------------

/// The transcript card of a memo set aside in transcription and the summary card of one set aside in organising:
/// the same two lines, in place of the text.
fn card(kind: CardKind, word: StatusWord) -> Scene {
    let view = MemoCardView {
        kind,
        body: CardBody::State(word),
        page: 0,
        pages: 1,
        number: 48,
        chord: match kind {
            CardKind::Transcript => Label::Gist,
            CardKind::Summary => Label::Memo,
        },
        chrome: Chrome {
            rail: Rail::Slim,
            ..chrome()
        },
    };
    memo_card(&view, &EN)
}

/// The transcript card the moment the text has arrived under the open view: the text in
/// place of the state word it showed while the transcription ran.
fn card_text_arrived() -> Scene {
    let view = MemoCardView {
        kind: CardKind::Transcript,
        body: CardBody::Lines(
            [
                "Pick up the parcel",
                "on Friday, then call",
                "the plumber about the",
                "dripping tap and ask",
                "for a time on Monday.",
            ]
            .map(String::from)
            .to_vec(),
        ),
        page: 0,
        pages: 1,
        number: 48,
        chord: Label::Memo,
        chrome: Chrome {
            rail: Rail::Slim,
            ..chrome()
        },
    };
    memo_card(&view, &EN)
}

// --- the memo list ---------------------------------------------------------------------------------

/// The marks of the list side by side: none, pending, set aside, failed, no speech, one on the cursor.
fn list(cursor: u32) -> Fallible<Scene> {
    let model = model(12, cursor, Dates::Known)?;
    let header = ListHeader {
        battery: battery(),
        web: None,
        glyph: Default::default(),
    };
    let mut view = MemosView::from_model(MemosKind::Normal, &model, header, Rail::Expanded, UTC);
    for (row, (title, mark)) in view.rows.iter_mut().zip([
        ("Sprint review prep, dentist", Mark::None),
        ("Groceries and oat milk", Mark::Pending),
        ("Climbing at the gym", Mark::SetAside),
        ("Call with Ana", Mark::Failed),
        ("Dentist moved to Thursday", Mark::NoSpeech),
        ("Memo 007", Mark::None),
    ]) {
        row.title = title.to_string();
        row.mark = mark;
    }
    Ok(memos(&view, &EN))
}

// --- the question's answer -----------------------------------------------------------------------------

fn candidate(number: u8, title: &str) -> CandidateLine {
    CandidateLine {
        number,
        title: title.to_string(),
        is_event: true,
        day: None,
        minute: None,
    }
}

/// An answer recording that was set aside: the state `Answer set aside` and `RETRY` first, in the place of
/// `ANSWER` (as `PLAY` takes it while an answer waits), `YES` when offered, `DROP`. Four pills do not fit the row.
fn answer_aside(yes: bool, cursor: usize) -> Fallible<Scene> {
    let mut items = vec![QuestionItem::Retry];
    if yes {
        items.push(QuestionItem::Yes);
    }
    items.push(QuestionItem::Drop);
    let view = QuestionView {
        id: need(QuestionId::new(1), "question id")?,
        text: Some("Did you mean to mark the invoice as done?".to_string()),
        pending: PendingView::Change {
            kind: ChangeKind::Done,
            new_date: None,
            new_minute: None,
        },
        candidates: if yes {
            vec![candidate(1, "Send the invoice to Berger")]
        } else {
            Vec::new()
        },
        answer: AnswerState::SetAside,
        items,
        cursor,
        playing: false,
        chrome: chrome(),
    };
    Ok(question(&view, &EN))
}

// --- the sheet -------------------------------------------------------------------------------------------

pub(crate) fn fixtures() -> Fallible<Vec<Fixture>> {
    let timeout = reasons()[0].1;
    let mut sheets: Vec<(String, Scene, Theme)> = vec![
        (
            "set_aside_play".to_string(),
            aside(0, timeout)?,
            Theme::NORMAL,
        ),
        (
            "set_aside_retry".to_string(),
            aside(1, timeout)?,
            Theme::NORMAL,
        ),
        (
            "set_aside_retry_inverted".to_string(),
            aside(1, timeout)?,
            Theme::INVERTED,
        ),
        (
            "set_aside_delete".to_string(),
            aside(2, timeout)?,
            Theme::NORMAL,
        ),
        ("set_aside_list_marks".to_string(), list(12)?, Theme::NORMAL),
        (
            "set_aside_list_marks_inverted".to_string(),
            list(12)?,
            Theme::INVERTED,
        ),
        (
            "set_aside_list_marks_cursor".to_string(),
            list(9)?,
            Theme::NORMAL,
        ),
        (
            "set_aside_answer".to_string(),
            answer_aside(false, 0)?,
            Theme::NORMAL,
        ),
        (
            "set_aside_answer_yes".to_string(),
            answer_aside(true, 0)?,
            Theme::NORMAL,
        ),
        (
            "set_aside_answer_yes_drop".to_string(),
            answer_aside(true, 2)?,
            Theme::NORMAL,
        ),
    ];
    let tx = StatusWord::SetAside(Reason::Transient(Class::http(503)));
    let org = StatusWord::organise(OrgReason::Transient(timeout));
    sheets.push((
        "set_aside_card_text".to_string(),
        card(CardKind::Transcript, tx),
        Theme::NORMAL,
    ));
    sheets.push((
        "set_aside_card_text_arrived".to_string(),
        card_text_arrived(),
        Theme::NORMAL,
    ));
    sheets.push((
        "set_aside_card_summary".to_string(),
        card(CardKind::Summary, org),
        Theme::NORMAL,
    ));
    // a queued memo after a failed try: `Will retry` and why, not `Waiting for Wi-Fi`
    sheets.push((
        "set_aside_card_text_retry".to_string(),
        card(
            CardKind::Transcript,
            StatusWord::queued(Some(Class::http(503))),
        ),
        Theme::NORMAL,
    ));
    sheets.push((
        "set_aside_card_summary_retry".to_string(),
        card(
            CardKind::Summary,
            StatusWord::queued(Some(Class::Incomplete)),
        ),
        Theme::NORMAL,
    ));
    sheets.push((
        "set_aside_detail_retry".to_string(),
        memo_detail(
            &bench(0, Preview::WillRetry(Class::Net(NetKind::Timeout)))?,
            &EN,
        ),
        Theme::NORMAL,
    ));
    for (name, class) in reasons().into_iter().skip(1) {
        sheets.push((format!("set_aside_{name}"), aside(0, class)?, Theme::NORMAL));
    }
    // after `RETRY` the memo waits again: no state line of a set-aside memo, no `RETRY` row, the cursor on `PLAY`
    let waiting = bench(0, Preview::State(MemoState::Queued))?;
    let toast = ToastView {
        kind: ToastKind::Queued,
        countdown: Some(5),
    };
    sheets.push((
        "set_aside_toast_queued".to_string(),
        toast::over(memo_detail(&waiting, &EN), &toast, &EN),
        Theme::NORMAL,
    ));
    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(&name, scene, theme))
        .collect())
}
