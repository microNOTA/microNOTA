// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The organising on the page: the memo detail's result blocks (title, summary, tags and people,
//! the tasks and events the memo made, the changes it applied with their **undo**, its questions,
//! the model and the time) or the organise state with its reason and the **organise** button, and
//! the two confirmations (organise all, undo anyway). Every word of the result is generated text:
//! it goes through [`Html::text`] and nowhere else.

use nota_core::format::{fmt_memo_title, fmt_recorded};
use nota_core::organise::queue::OrgState;
use nota_core::recording::RecordingId;
use nota_core::transcribe::answer::Class;
use nota_core::tz::TzRule;

use super::{form_error, layout, strings, Readouts, Section};
use crate::backend::{ChangeLine, MemoOrg, MemoResult, QuestionLine};
use crate::html::Html;
use crate::http::percent_encode;

/// What the organising block of the detail says for a memo that is not organised (the one
/// **process again** button sits in the transcript block until the transcript is
/// done and here after it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// The **process again** button.
    Again,
    /// There is no transcript yet.
    NeedsTranscript,
    /// `ORGANISE` or `TRANSCRIBE` is off, or no key is saved.
    Unavailable,
}

/// The title of the memo: the generated one, or `Memo 048`.
pub fn title_of(id: RecordingId, org: &MemoOrg) -> String {
    org.result
        .as_ref()
        .map(|result| result.title.trim())
        .filter(|title| !title.is_empty())
        .map_or_else(|| fmt_memo_title(id), str::to_string)
}

/// The tags, projects and people under the title: a tag and a project open the list narrowed to
/// them.
pub fn pills(main: &mut Html, org: &MemoOrg) {
    let Some(result) = &org.result else {
        return;
    };
    if result.tags.is_empty() && result.projects.is_empty() && result.people.is_empty() {
        return;
    }
    main.raw("<div class=\"pills\">");
    for tag in &result.tags {
        main.raw("<a class=\"pill\" href=\"/?tag=")
            .text(&percent_encode(tag))
            .raw("\" title=\"")
            .text(strings::FILTER_BY_TAG)
            .text(tag)
            .raw("\">")
            .text(tag)
            .raw("</a>");
    }
    for project in &result.projects {
        main.raw("<a class=\"pill\" href=\"/?project=")
            .text(&percent_encode(project))
            .raw("\" title=\"")
            .text(strings::FILTER_BY_PROJECT)
            .text(project)
            .raw("\">")
            .text(project)
            .raw("</a>");
    }
    for person in &result.people {
        main.raw("<span class=\"pill\" title=\"")
            .text(strings::WORD_PEOPLE)
            .raw("\">")
            .text(person)
            .raw("</span>");
    }
    main.raw("</div>");
}

/// The blocks of the organising: the result of an organised memo, else the state and the button.
pub fn sections(main: &mut Html, id: RecordingId, org: &MemoOrg, offer: Offer, tz: &TzRule) {
    match (&org.state, &org.result) {
        (OrgState::Organised, Some(result)) => result_sections(main, id, result, tz),
        (OrgState::Organised, None) => {
            open(main, strings::BLOCK_ORGANISING);
            paragraph(main, strings::RESULT_UNREADABLE);
            main.raw("</section>");
        }
        (state, _) => state_section(main, id, *state, org.retry, offer),
    }
}

fn open(main: &mut Html, label: &str) {
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(label)
        .raw("</span></div>");
}

fn paragraph(main: &mut Html, text: &str) {
    main.raw("<p class=\"dim\">").text(text).raw("</p>");
}

/// Not organised, queued, working or failed: the state in words, and the button where it may be
/// pressed (a not organised, failed or set aside memo; an organised one offers
/// nothing new).
fn state_section(
    main: &mut Html,
    id: RecordingId,
    state: OrgState,
    retry: Option<Class>,
    offer: Offer,
) {
    open(main, strings::BLOCK_ORGANISING);
    match state {
        OrgState::Queued => match retry {
            Some(class) => paragraph(
                main,
                &format!(
                    "{} {}",
                    strings::ORG_QUEUED,
                    strings::will_retry_line(class)
                ),
            ),
            None => paragraph(main, strings::ORG_QUEUED),
        },
        OrgState::Working => paragraph(main, strings::ORG_WORKING),
        OrgState::Failed(reason) => paragraph(main, &strings::org_failed(reason)),
        OrgState::SetAside(reason) => paragraph(main, &strings::org_set_aside(reason)),
        OrgState::NotOrganised | OrgState::Organised => paragraph(main, strings::ORG_NOT_ORGANISED),
    }
    if matches!(
        state,
        OrgState::NotOrganised | OrgState::Failed(_) | OrgState::SetAside(_)
    ) {
        match offer {
            Offer::Again => super::memos::again_button(main, id),
            Offer::NeedsTranscript => paragraph(main, strings::ORG_NEEDS_TRANSCRIPT),
            Offer::Unavailable => paragraph(main, strings::ORG_UNAVAILABLE),
        }
    }
    main.raw("</section>");
}

fn result_sections(main: &mut Html, id: RecordingId, result: &MemoResult, tz: &TzRule) {
    let when = fmt_recorded(result.at, tz);
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::BLOCK_SUMMARY)
        .raw("</span><span>")
        .text(&strings::organised_line(when.as_deref(), &result.model))
        .raw("</span></div>");
    if result.summary.is_empty() {
        paragraph(main, strings::NO_SUMMARY);
    } else {
        main.raw("<ul class=\"bul\">");
        for bullet in &result.summary {
            main.raw("<li>").text(bullet).raw("</li>");
        }
        main.raw("</ul>");
    }
    main.raw("</section>");
    extracted(main, result);
    changes(main, id, result);
    questions(main, &result.questions);
    notes(main, &result.notes);
}

/// The tasks and events the memo made, each linking to its section.
fn extracted(main: &mut Html, result: &MemoResult) {
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::BLOCK_EXTRACTED)
        .raw("</span><span>")
        .text(&strings::extracted(
            u32::try_from(result.tasks.len()).unwrap_or(u32::MAX),
            u32::try_from(result.events.len()).unwrap_or(u32::MAX),
        ))
        .raw("</span></div>");
    if result.tasks.is_empty() && result.events.is_empty() {
        paragraph(main, strings::NO_ITEMS);
    }
    if !result.tasks.is_empty() {
        main.raw("<ul class=\"bul\">");
        for task in &result.tasks {
            main.raw("<li><a href=\"")
                .text(&strings::task_card_link(task.id))
                .raw("\">")
                .text(&task.title)
                .raw("</a></li>");
        }
        main.raw("</ul>");
    }
    if !result.events.is_empty() {
        main.raw("<ul class=\"bul\">");
        for event in &result.events {
            main.raw("<li><a href=\"")
                .text(&strings::event_card_link(event.id))
                .raw("\">")
                .text(&event.title)
                .raw("</a></li>");
        }
        main.raw("</ul>");
    }
    paragraph(main, strings::ORG_RECORD_NOTE);
    main.raw("</section>");
}

/// The changes the memo applied, each with its **undo**.
fn changes(main: &mut Html, id: RecordingId, result: &MemoResult) {
    if result.changes.is_empty() {
        return;
    }
    open(main, strings::BLOCK_CHANGES);
    main.raw("<ul class=\"bul changes\">");
    for change in &result.changes {
        change_item(main, id, change);
    }
    main.raw("</ul></section>");
}

fn change_item(main: &mut Html, id: RecordingId, change: &ChangeLine) {
    main.raw("<li><span class=\"t\">")
        .text(&strings::change_title(
            change.kind,
            &change.title,
            change.more,
        ))
        .raw("</span>");
    let values = strings::change_values(change.before, change.after);
    if !values.is_empty() {
        main.raw(" <span class=\"s dim\">")
            .text(&values)
            .raw("</span>");
    }
    if !change.phrase.is_empty() {
        main.raw(" <span class=\"s dim\">")
            .text(&change.phrase)
            .raw("</span>");
    }
    if change.undone {
        main.raw(" <span class=\"s dim\">")
            .text(strings::UNDONE)
            .raw("</span>");
    } else {
        main.raw(" <form method=\"post\" action=\"/r/")
            .display(id.number())
            .raw("/undo/")
            .display(change.id.get())
            .raw("\"><button type=\"submit\">")
            .text(strings::UNDO)
            .raw("</button></form>");
    }
    main.raw("</li>");
}

fn questions(main: &mut Html, questions: &[QuestionLine]) {
    if questions.is_empty() {
        return;
    }
    open(main, strings::BLOCK_QUESTIONS);
    main.raw("<ul class=\"bul\">");
    for question in questions {
        let text = if question.text.trim().is_empty() {
            strings::QUESTION_NO_TEXT
        } else {
            &question.text
        };
        main.raw("<li><a href=\"")
            .text(&strings::question_card_link(question.id))
            .raw("\">")
            .text(text)
            .raw("</a>");
        if let Some((began, other)) = question.day {
            super::questions::pick_forms(main, question.id, began, other);
        }
        main.raw("</li>");
    }
    main.raw("</ul></section>");
}

fn notes(main: &mut Html, notes: &[String]) {
    if notes.is_empty() {
        return;
    }
    open(main, strings::BLOCK_NOTES);
    main.raw("<ul class=\"bul\">");
    for note in notes {
        main.raw("<li>").text(note).raw("</li>");
    }
    main.raw("</ul></section>");
}

/// The confirmation of **organise all**: it names the count and says that each
/// request can cost money. `stale` = the form that led here named another number, and nothing
/// was queued.
pub fn confirm_all(count: u32, stale: bool, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>").text(strings::ORG_ALL_TITLE).raw("</h1>");
    if stale {
        form_error(&mut main, strings::ORG_ALL_STALE);
    }
    main.raw("<section class=\"card\"><p>")
        .text(&strings::org_all_question(count))
        .raw("</p><p>")
        .text(strings::ORG_ALL_COST)
        .raw("</p><form method=\"post\" action=\"/org/all\"><input type=\"hidden\" name=\"confirm\" value=\"")
        .display(count)
        .raw("\"><button type=\"submit\">")
        .text(&strings::org_all_button(count))
        .raw("</button> <a class=\"button\" href=\"/\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Memos),
        strings::ORG_ALL_TITLE,
        None,
        readouts,
        &main,
    )
}

/// `Changed since. Undo anyway?`: the item was edited after the change. The
/// second request says `anyway=1`; the cancel link returns to the memo.
pub fn confirm_undo(memo: RecordingId, change: &ChangeLine, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>").text(strings::UNDO_TITLE).raw("</h1>");
    main.raw("<section class=\"card\"><p class=\"when\">")
        .text(&strings::change_title(change.kind, &change.title, change.more))
        .raw("</p><p>")
        .text(strings::UNDO_CHANGED_SINCE)
        .raw("</p><form method=\"post\" action=\"/r/")
        .display(memo.number())
        .raw("/undo/")
        .display(change.id.get())
        .raw("\"><input type=\"hidden\" name=\"anyway\" value=\"1\"><button type=\"submit\" class=\"danger\">")
        .text(strings::UNDO_ANYWAY)
        .raw("</button> <a class=\"button\" href=\"/r/")
        .display(memo.number())
        .raw("\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Memos),
        strings::UNDO_TITLE,
        None,
        readouts,
        &main,
    )
}
