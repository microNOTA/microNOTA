// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The memos pages: `/` lists `P_WEB_PAGE` memos newest first as rows (number, the title `Memo 048`, the date
//! in the device's zone, the length), `/r/{n}` is the memo detail (the browser's player, the
//! download, the delete behind its confirmation page so it works without a script); newer/older
//! links page the list. Transcription adds the real transcript block to the detail and a state
//! badge or the first words to a row. Organising adds the generated title, the organise mark and
//! the filters to the list, and the result blocks (`pages::organise`) to the detail.

use nota_core::format::{
    fmt_duration, fmt_memo_title, fmt_number, fmt_recorded, fmt_status_word, StatusWord,
};
use nota_core::organise::queue::OrgState;
use nota_core::recording::{Meta, RecordingId};
use nota_core::time::UnixSecs;
use nota_core::transcribe::preview::ELLIPSIS;
use nota_core::transcribe::state::MemoState;
use nota_core::tz::TzRule;

use super::organise::{self, Offer};
use super::{
    clock_offer, form_error, layout, layout_more, strings, Back, Notice, Readouts, Section,
};
use crate::backend::{ListPage, MemoFilter, MemoOrg, MemoTx, RowMark, RowOrg, Transcript};
use crate::html::Html;

/// The longest run of a done memo's first words in a row, in characters; the row's own ellipsis
/// cuts what does not fit the width.
const FIRST_WORDS_MAX: usize = 80;

/// Where the list stands: the 1-based page and the number of pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paging {
    pub page: usize,
    pub pages: usize,
}

/// What the list page shows next to the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extras {
    pub notice: Option<Notice>,
    /// The clock is not set: offer the browser's time.
    pub offer_clock: bool,
    /// The number of memos *transcribe all* would queue, when it can queue them.
    pub transcribe_all: Option<u32>,
    /// The number of memos *organise all* would queue, when it can queue them.
    pub organise_all: Option<u32>,
}

/// What the list shows: the page of memos with their marks, the filter and the place in the
/// pages.
#[derive(Debug, Clone, Copy)]
pub struct Rows<'a> {
    pub list: &'a ListPage,
    pub marks: &'a [RowMark],
    pub orgs: &'a [RowOrg],
    pub filter: &'a MemoFilter,
    pub paging: Paging,
}

/// One memo as the detail shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Detail {
    pub id: RecordingId,
    pub recorded_at: Option<UnixSecs>,
    pub length_secs: u64,
}

/// The list page.
pub fn list(rows: &Rows<'_>, tz: &TzRule, extras: Extras, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    heading(&mut main, Some(rows.list.total), extras);
    filter_line(&mut main, rows.filter);
    if rows.list.rows.is_empty() {
        main.raw("<p class=\"empty\">")
            .text(if rows.filter.is_empty() {
                strings::EMPTY
            } else {
                strings::FILTER_EMPTY
            })
            .raw("</p>");
    } else {
        main.raw("<ol class=\"rows\">");
        for (at, meta) in rows.list.rows.iter().enumerate() {
            row(&mut main, meta, rows.marks.get(at), rows.orgs.get(at), tz);
        }
        main.raw("</ol>");
    }
    pager(&mut main, rows.paging, rows.filter);
    if !rows.list.rows.is_empty() {
        state_key(&mut main);
    }
    layout_more(
        Some(Section::Memos),
        strings::MEMOS,
        extras.notice,
        readouts,
        &main,
    )
}

/// The list page when there is no card.
pub fn no_card(extras: Extras, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    heading(&mut main, None, extras);
    main.raw("<p class=\"empty\">")
        .text(strings::NO_CARD)
        .raw("</p>");
    layout(
        Some(Section::Memos),
        strings::MEMOS,
        extras.notice,
        readouts,
        &main,
    )
}

/// The memo detail (`/r/{n}`).
pub fn detail(
    memo: &Detail,
    tx: &MemoTx,
    org: &MemoOrg,
    offer: Offer,
    tz: &TzRule,
    notice: Option<Notice>,
    readouts: &Readouts,
) -> Html {
    let title = organise::title_of(memo.id, org);
    let length = fmt_duration(memo.length_secs);
    let mut main = Html::new();
    main.raw("<div class=\"eyebrow lbl\"><span>")
        .text(strings::EYEBROW_MEMO)
        .raw(" ")
        .text(&fmt_number(memo.id.number()))
        .raw("</span><span>")
        .text(&date_of(memo.recorded_at, tz))
        .raw("</span><span>")
        .text(&length)
        .raw("</span></div><h2 class=\"big\">")
        .text(&title)
        .raw("</h2>");
    organise::pills(&mut main, org);
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::BLOCK_AUDIO)
        .raw("</span><span>")
        .text(&length)
        .raw("</span></div><audio controls preload=\"none\" src=\"/r/")
        .display(memo.id.number())
        .raw(".wav\" aria-label=\"")
        .text(strings::PLAY_LABEL)
        .text(&title)
        .raw("\"></audio><p class=\"actions\"><a class=\"button\" href=\"/r/")
        .display(memo.id.number())
        .raw(".wav?dl=1\" download>")
        .text(strings::DOWNLOAD)
        .raw("</a><a class=\"button danger\" href=\"/r/")
        .display(memo.id.number())
        .raw("/delete\" data-confirm=\"")
        .text(&strings::delete_question(&title))
        .raw("\">")
        .text(strings::DELETE)
        .raw("</a></p></section>");
    organise::sections(&mut main, memo.id, org, offer, tz);
    transcript_block(&mut main, memo.id, tx, tz);
    layout(Some(Section::Memos), &title, notice, readouts, &main)
}

/// The confirmation before a delete; `page` is where the list goes back to after
/// the delete, the cancel link returns to the memo.
pub fn confirm_delete(
    id: RecordingId,
    recorded_at: Option<UnixSecs>,
    length_secs: u64,
    page: usize,
    tz: &TzRule,
    readouts: &Readouts,
) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::DELETE_TITLE)
        .raw("</h1><section class=\"card\"><p class=\"eyebrow lbl\"><span>")
        .text(strings::EYEBROW_MEMO)
        .raw(" ")
        .text(&fmt_number(id.number()))
        .raw("</span><span>")
        .text(&date_of(recorded_at, tz))
        .raw("</span><span>")
        .text(&fmt_duration(length_secs))
        .raw("</span></p><p class=\"when\">")
        .text(&fmt_memo_title(id))
        .raw("</p><p>")
        .text(strings::DELETE_QUESTION)
        .raw("</p><form method=\"post\" action=\"/r/")
        .display(id.number())
        .raw("/delete\"><input type=\"hidden\" name=\"page\" value=\"")
        .display(page)
        .raw("\"><button type=\"submit\" class=\"danger\">")
        .text(strings::DELETE)
        .raw("</button> <a class=\"button\" href=\"/r/")
        .display(id.number())
        .raw("\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Memos),
        strings::DELETE_TITLE,
        None,
        readouts,
        &main,
    )
}

/// `Thu 22 Oct 14:32`, or the no-date word when the clock was not set at the capture.
fn date_of(recorded_at: Option<UnixSecs>, tz: &TzRule) -> String {
    fmt_recorded(recorded_at, tz).unwrap_or_else(|| strings::NO_DATE.to_string())
}

fn heading(main: &mut Html, total: Option<usize>, extras: Extras) {
    main.raw("<div class=\"ttl\"><h1>").text(strings::MEMOS);
    if let Some(total) = total {
        main.raw("<small>").display(total).raw("</small>");
    }
    main.raw("</h1><span class=\"lbl dim\">")
        .text(strings::NEWEST_FIRST)
        .raw("</span></div>");
    if extras.offer_clock {
        clock_offer(main, Back::Memos);
    }
    if let Some(count) = extras.transcribe_all {
        main.raw("<p class=\"actions\"><a class=\"button\" href=\"/tx/all\">")
            .text(&strings::tx_all_link(count))
            .raw("</a></p>");
    }
    if let Some(count) = extras.organise_all {
        main.raw("<p class=\"actions\"><a class=\"button\" href=\"/org/all\">")
            .text(&strings::org_all_link(count))
            .raw("</a></p>");
    }
}

/// The tag and the project the list is narrowed to, with the way back to all memos.
fn filter_line(main: &mut Html, filter: &MemoFilter) {
    if filter.is_empty() {
        return;
    }
    main.raw("<p class=\"meta filter\">");
    if let Some(tag) = &filter.tag {
        main.raw("<span class=\"lbl\">")
            .text(strings::FILTER_TAG)
            .raw("</span> ")
            .text(tag)
            .raw(" ");
    }
    if let Some(project) = &filter.project {
        main.raw("<span class=\"lbl\">")
            .text(strings::FILTER_PROJECT)
            .raw("</span> ")
            .text(project)
            .raw(" ");
    }
    main.raw("<a href=\"/\">")
        .text(strings::FILTER_CLEAR)
        .raw("</a></p>");
}

/// The confirmation of **transcribe all**: it names the count and says that each
/// send can cost money. `stale` = the form that led here named another number, and nothing was
/// queued.
pub fn confirm_transcribe_all(count: u32, stale: bool, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>").text(strings::TX_ALL_TITLE).raw("</h1>");
    if stale {
        form_error(&mut main, strings::TX_ALL_STALE);
    }
    main.raw("<section class=\"card\"><p>")
        .text(&strings::tx_all_question(count))
        .raw("</p><p>")
        .text(strings::TX_ALL_COST)
        .raw("</p><form method=\"post\" action=\"/tx/all\"><input type=\"hidden\" name=\"confirm\" value=\"")
        .display(count)
        .raw("\"><button type=\"submit\">")
        .text(&strings::tx_all_button(count))
        .raw("</button> <a class=\"button\" href=\"/\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Memos),
        strings::TX_ALL_TITLE,
        None,
        readouts,
        &main,
    )
}

/// One row: a link to the detail; number, title over the date, the length at the right.
fn row(main: &mut Html, meta: &Meta, mark: Option<&RowMark>, org: Option<&RowOrg>, tz: &TzRule) {
    let id = meta.id();
    let title = org
        .and_then(|org| org.title.as_deref())
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map_or_else(|| fmt_memo_title(id), str::to_string);
    main.raw("<li><a class=\"row\" href=\"/r/")
        .display(id.number())
        .raw("\" aria-label=\"")
        .text(strings::OPEN_LABEL)
        .text(&title)
        .raw("\"><span class=\"num\">")
        .text(&fmt_number(id.number()))
        .raw("</span><span class=\"t\">")
        .text(&title)
        .raw("<span class=\"s dim\">")
        .text(&date_of(meta.recorded_at(), tz))
        .raw("</span>");
    if let Some(words) = mark.and_then(done_words) {
        main.raw("<span class=\"s\">").text(&words).raw("</span>");
    }
    main.raw("</span><span class=\"r\">");
    tx_icon(main, mark.map_or(MemoState::NotQueued, |mark| mark.state));
    org_icon(main, org.map_or(OrgState::NotOrganised, |org| org.state));
    main.raw("<span class=\"len\">")
        .text(&fmt_duration(meta.length_secs()))
        .raw("</span></span></a></li>");
}

/// A done memo's first words under the date; every other state is an icon.
fn done_words(mark: &RowMark) -> Option<String> {
    let words = first_words(mark.first_words.as_deref()?);
    (mark.state == MemoState::Done && !words.is_empty()).then_some(words)
}

/// The two state icons of a row: the shape says the state, the hidden text and the
/// `title` name it.
fn icon(main: &mut Html, shape: &'static str, step: &'static str, words: &str) {
    main.raw(shape)
        .raw(step)
        .text(words)
        .raw(strings::ST_TEXT_OPEN)
        .text(words)
        .raw(strings::ST_CLOSE);
}

fn tx_icon(main: &mut Html, state: MemoState) {
    let step = strings::ST_TRANSCRIPTION;
    let said = |state| strings::state_words(step, state);
    let (shape, words) = match state {
        MemoState::NotQueued => (strings::ST_NONE, said(strings::ST_NOT_QUEUED)),
        MemoState::Queued => (strings::ST_WAIT, said(strings::ST_WAITING)),
        MemoState::Working => (strings::ST_WORK, said(strings::ST_WORKING)),
        MemoState::Done => (strings::ST_DONE, said(strings::ST_DONE_WORD)),
        MemoState::NoSpeech => (strings::ST_NO_SPEECH, said(strings::ST_NO_SPEECH_WORD)),
        MemoState::Failed(reason) => (strings::ST_FAIL, strings::state_failed(step, reason)),
        MemoState::SetAside(_) => (strings::ST_ASIDE, said(strings::ST_SET_ASIDE_WORD)),
    };
    icon(main, shape, strings::ST_TX_ATTR, &words);
}

fn org_icon(main: &mut Html, state: OrgState) {
    let step = strings::ST_ORGANISING;
    let said = |state| strings::state_words(step, state);
    let (shape, words) = match state {
        OrgState::NotOrganised => (strings::ST_NONE, said(strings::ST_NOT_ORGANISED)),
        OrgState::Queued => (strings::ST_WAIT, said(strings::ST_WAITING)),
        OrgState::Working => (strings::ST_WORK, said(strings::ST_WORKING)),
        OrgState::Organised => (strings::ST_DONE, said(strings::ST_DONE_WORD)),
        OrgState::Failed(reason) => (strings::ST_FAIL, strings::state_failed(step, reason)),
        OrgState::SetAside(_) => (strings::ST_ASIDE, said(strings::ST_SET_ASIDE_WORD)),
    };
    icon(main, shape, strings::ST_ORG_ATTR, &words);
}

/// The key under the list: which icon is which state.
fn state_key(main: &mut Html) {
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::KEY_TITLE)
        .raw("</span></div><p class=\"dim\">")
        .text(strings::KEY_ORDER)
        .raw("</p><ul class=\"stkey\">");
    for (shape, words) in [
        (strings::ST_NONE, strings::KEY_NONE),
        (strings::ST_WAIT, strings::KEY_WAIT),
        (strings::ST_WORK, strings::KEY_WORK),
        (strings::ST_DONE, strings::KEY_DONE),
        (strings::ST_FAIL, strings::KEY_FAIL),
        (strings::ST_ASIDE, strings::KEY_ASIDE),
        (strings::ST_NO_SPEECH, strings::KEY_NO_SPEECH),
    ] {
        main.raw("<li>")
            .raw(shape)
            .raw(strings::ST_KEY_ICON_END)
            .text(words)
            .raw("</li>");
    }
    main.raw("</ul></section>");
}

/// `text` on one line, cut at a word after at most [`FIRST_WORDS_MAX`] characters, with an
/// ellipsis when more follows.
fn first_words(text: &str) -> String {
    let mut out = String::new();
    let mut used = 0;
    for word in text.split_whitespace() {
        let gap = usize::from(used > 0);
        let width = word.chars().count();
        if used + gap + width > FIRST_WORDS_MAX {
            if used == 0 {
                out.extend(word.chars().take(FIRST_WORDS_MAX));
            }
            out.push(ELLIPSIS);
            return out;
        }
        if gap == 1 {
            out.push(' ');
        }
        out.push_str(word);
        used += gap + width;
    }
    out
}

/// The transcript block: the text in paragraphs with the
/// line of when and by which model, and the download; or the memo's state in words. Every word
/// of the text is escaped.
fn transcript_block(main: &mut Html, id: RecordingId, tx: &MemoTx, tz: &TzRule) {
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::BLOCK_TRANSCRIPT)
        .raw("</span></div>");
    match (&tx.transcript, tx.state) {
        (Some(transcript), _) => transcript_text(main, id, transcript, tz),
        (None, MemoState::Working) => {
            main.raw("<p class=\"dim\">")
                .text(strings::UPLOADING)
                .raw("</p>");
        }
        (None, MemoState::Done) => {
            main.raw("<p class=\"dim\">")
                .text(strings::TRANSCRIPT_UNREADABLE)
                .raw("</p>");
        }
        (None, MemoState::SetAside(reason)) => {
            main.raw("<p class=\"dim\">")
                .text(&strings::set_aside_line(reason))
                .raw("</p>");
        }
        (None, MemoState::Queued) => {
            let line = tx.retry.map_or_else(
                || fmt_status_word(StatusWord::of(MemoState::Queued)),
                strings::will_retry_line,
            );
            main.raw("<p class=\"dim\">").text(&line).raw("</p>");
        }
        (None, state) => {
            main.raw("<p class=\"dim\">")
                .text(&fmt_status_word(StatusWord::of(state)))
                .raw("</p>");
        }
    }
    if transcribes_again(tx.state) {
        again_button(main, id);
    }
    main.raw("</section>");
}

/// **Process again**: the memo's one button. It starts from the first step with
/// no result, so the transcript block shows it for a memo that was never queued, failed, had no
/// speech or was set aside, and the organising block for a transcribed one that is not organised;
/// a queued, working or finished memo offers none.
pub(super) fn again_button(main: &mut Html, id: RecordingId) {
    main.raw("<form method=\"post\" action=\"/r/")
        .display(id.number())
        .raw("/again\"><button type=\"submit\">")
        .text(strings::PROCESS_AGAIN)
        .raw("</button></form>");
}

/// Whether the transcript block carries the button: the transcription is not done and can run.
fn transcribes_again(state: MemoState) -> bool {
    matches!(
        state,
        MemoState::NotQueued | MemoState::Failed(_) | MemoState::SetAside(_) | MemoState::NoSpeech
    )
}

fn transcript_text(main: &mut Html, id: RecordingId, transcript: &Transcript, tz: &TzRule) {
    main.raw("<p class=\"meta\">").text(strings::TRANSCRIBED);
    if let Some(when) = fmt_recorded(transcript.at, tz) {
        main.raw(" ").text(&when);
    }
    if !transcript.model.is_empty() {
        main.text(strings::SEP).text(&transcript.model);
    }
    main.raw("</p><div class=\"tx\">");
    for paragraph in paragraphs(&transcript.text) {
        main.raw("<p>").text(&paragraph).raw("</p>");
    }
    main.raw("</div><p class=\"actions\"><a class=\"button\" href=\"/r/")
        .display(id.number())
        .raw(".txt\" download>")
        .text(strings::DOWNLOAD_TRANSCRIPT)
        .raw("</a></p>");
}

/// The text split at its blank lines; the line breaks inside a paragraph stay.
fn paragraphs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines().chain(std::iter::once("")) {
        let line = line.trim();
        if line.is_empty() {
            if !lines.is_empty() {
                out.push(lines.join(strings::LINE_BREAK));
                lines.clear();
            }
        } else {
            lines.push(line);
        }
    }
    out
}

fn pager(main: &mut Html, paging: Paging, filter: &MemoFilter) {
    if paging.pages <= 1 {
        return;
    }
    main.raw("<nav class=\"pager\" aria-label=\"")
        .text(strings::PAGER_LABEL)
        .raw("\">");
    if paging.page > 1 {
        main.raw("<a rel=\"prev\" href=\"")
            .text(&strings::list_link(paging.page - 1, filter))
            .raw("\">")
            .text(strings::NEWER)
            .raw("</a>");
    }
    main.raw(" <span>")
        .text(&strings::page_of(paging.page, paging.pages))
        .raw("</span> ");
    if paging.page < paging.pages {
        main.raw("<a rel=\"next\" href=\"")
            .text(&strings::list_link(paging.page + 1, filter))
            .raw("\">")
            .text(strings::OLDER)
            .raw("</a>");
    }
    main.raw("</nav>");
}
