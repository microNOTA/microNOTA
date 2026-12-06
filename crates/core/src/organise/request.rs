// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The three organising request bodies and the hints for transcription.
//!
//! A body is one JSON object written by hand, so its bytes are fixed: the model,
//! `store: false`, the reasoning effort, the output limit, the developer rules, the context block
//! and transcript, and last the schema (the files of [`crate::organise::schema`], compiled in as
//! they are). Everything static comes first in the text; only the user message differs between
//! memos. Round 1 has no way to carry a task or an event: its builder takes none.
//!
//! `round1(&Context, transcript)`, `follow_up(recorded, &[ChangeDraft], &Candidates)` (`recorded`
//! is `recorded_block(&Context)`, the Recorded line and calendar the organiser keeps per job) and
//! `answer(&Context, question, Pending, candidates, transcript)` build the exact request bytes
//! (`Vec<u8>`; round 1 and the answer return `Err(Unsendable)` for an empty or
//! over-`K_ORG_TRANSCRIPT_MAX` transcript). `hints_of_kinds(vocab, projects, aliases)` builds the
//! spelling hints once (the aliases last): they go to transcription as `keywords[]`
//! (`keywords(names)` cleans them, `transcribe::request::Request::with_keywords` emits one field
//! each) and into round 1 as the `Spelling:` line of [`Context::spelling`], context that the prompt
//! hash does not cover, and the `Limits:` line ([`Limits::of`]). The developer rules are the
//! `*_RULES` consts; the goldens in `tests/golden/` hold `<MODEL>`, `<RULES>` and `<SCHEMA>`
//! placeholders. Candidates are numbered from 1 per list and never carry an id.

use crate::date::{local_date_time, CivilDate, Clock, LocalDateTime};
use crate::format::weekday_name;
use crate::organise::limits::Limits;
use crate::organise::resolve::DEVICE_QUESTION;
use crate::organise::schema::{
    ChangeDraft, ChangeKind, ANSWER_ROUND, ANSWER_ROUND_NAME, FOLLOW_UP, FOLLOW_UP_NAME, ROUND1,
    ROUND1_NAME,
};
use crate::params::{
    K_NAME_MAX, K_ORG_CAL_AFTER, K_ORG_CAL_BEFORE, K_ORG_EFFORT, K_ORG_OUTPUT_MAX,
    K_ORG_TRANSCRIPT_MAX, P_EDIT_CANDIDATES, P_HINTS_TOTAL_MAX, P_ORG_MODEL, P_TX_HINTS_MAX,
};
use crate::time::UnixSecs;
use crate::transcribe::session::HintKinds;
use crate::tz::TzRule;

/// The product's own names, the first spelling hints.
const PRODUCT_NAMES: [&str; 2] = ["microNOTA", "Nota"];

/// Longest title or phrase written into a request line.
const LINE_TEXT_MAX: usize = 80;

pub(crate) const ROUND1_RULES: &str = "You organise one voice memo for a personal task and calendar app. \
Write every text in the language the speaker used. Use only what the speaker said: when something is not said or you are not certain, \
answer null or an empty list, and never invent a date, a time or a name. Resolve every relative date (tomorrow, Thursday, next week) \
against the Recorded line of the user message and its calendar, never against today. \
'Next Tuesday' ('nächsten Dienstag') is the first Tuesday after the recording day: take it from the calendar lines. \
A time said without a day ('at 5 pm') is a time with a null date: never choose the day yourself, the app does. \
A part of the day (morning, noon, afternoon, evening, tonight) goes in day_part with the time null, unless the speaker also says a clock time ('early at eight'): then give the time and leave day_part null; 'the weekend' sets weekend to true \
with the date null. A request to remove an existing item ('delete the climbing appointment', 'take it off the list') is a change of \
kind delete, not done. When the speaker means every item that fits ('both', 'all of them') set all to true. \
A reminder that names a day but no time ('remind me tomorrow') is complete: give the day, leave the time null and ask no question. \
Everything the speaker says they have to do is a task of its own, also when it is named only in a reminder ('remind me tomorrow morning to water the tomatoes' is the task 'Water the tomatoes' with a reminder): never leave one out. \
Only when the speaker asks to be reminded ('remind me tomorrow at nine to call the bank', 'erinnere mich morgen früh') and names no other time for the task, \
the reminder's time or part of the day goes into the reminder alone: give the task the reminder's date and leave its due_time and day_part null. \
Without a request to be reminded, a time the speaker says ('tomorrow at three') is the task's due_time as usual. \
When the speaker says the word for tomorrow ('tomorrow', 'morgen', 'demain') or the day after tomorrow ('übermorgen'), in any language and at any time of day, \
give that date and set date_origin to tomorrow or day_after_tomorrow; 'heute Morgen' (this morning) is not tomorrow: it is today, with date_origin relative. \
A project that is new, named by the speaker under one of the listed top-level Projects ('a new project Gamma under Work'), is written as that project's name, ' › ' and the new name ('Work › Gamma'), the form the Projects line shows for a sub-project. \
A title of at most 40 characters. The Spelling line of the user message is the spelling to use: write a name or term it lists exactly as it is written there.";

pub(crate) const FOLLOW_UP_RULES: &str = "You match spoken changes to items that already exist. Each change is numbered from 0 and names the list \
its candidates come from; candidates are numbered from 1. For each change give the numbers of the candidates the speaker certainly means \
as matches and set clear to true: one number as a rule. A change marked 'all' needs no question: the speaker means every candidate that fits, \
also two that look the same, so give all their numbers as matches and set clear to true. Words like 'today' or 'tomorrow' in a change are relative to the \
Recorded line. If several could be meant for a change not marked 'all', also when two candidates look the same, set clear to \
false, list their numbers in possible and write one short question in the memo's language. If none fits, matches and possible are empty. \
Never guess.";

pub(crate) const ANSWER_RULES: &str = "A person answered, by voice, a question that a task and calendar app asked about one of their memos. \
Decide only whether the answer settles that question: resolve it (give matches, new_date or new_time as the question needs; matches \
holds one number, or several when the speaker says both or all), drop it (the speaker says never mind) or unclear (write one short \
follow-up question in the language of the answer). Ignore everything else in the answer. Resolve relative dates against the Recorded \
line and its calendar, never against today. A time without a day is a time with a null date. Never guess.";

/// What a request needs to know about the memo's moment and the user's vocabulary.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// When the memo was recorded; `None` when the clock was not set.
    pub recorded: Option<UnixSecs>,
    /// The zone's name for the model (`Europe/Berlin`).
    pub zone: &'a str,
    pub rule: &'a TzRule,
    /// Project names, most recently used first.
    pub projects: &'a [String],
    /// Tag names, most recently used first.
    pub tags: &'a [String],
    /// The spelling hints ([`hints`]), the `Spelling:` line of round 1.
    pub spelling: &'a [String],
}

/// Why a transcript is not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsendable {
    /// Empty, or only white space.
    NoTranscript,
    /// Longer than `K_ORG_TRANSCRIPT_MAX`.
    TooLong,
}

/// The lists a follow-up draws its candidates from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateSet {
    OpenTasks,
    DoneTasks,
    Events,
    /// Open tasks and events in one list: what a delete looks in.
    Items,
}

impl CandidateSet {
    /// The set a kind of change looks in.
    pub const fn of(kind: ChangeKind) -> CandidateSet {
        match kind {
            ChangeKind::Done | ChangeKind::RescheduleTask => CandidateSet::OpenTasks,
            ChangeKind::Reopen => CandidateSet::DoneTasks,
            ChangeKind::RescheduleEvent => CandidateSet::Events,
            ChangeKind::Delete => CandidateSet::Items,
        }
    }

    const fn heading(self) -> &'static str {
        match self {
            CandidateSet::OpenTasks => "Open tasks",
            CandidateSet::DoneTasks => "Done tasks",
            CandidateSet::Events => "Events",
            CandidateSet::Items => "Open tasks and events",
        }
    }

    const fn is_event(self) -> bool {
        matches!(self, CandidateSet::Events)
    }
}

/// An existing task or event offered as a candidate; the model sees its position, never an id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub title: String,
    /// A task's project (`Inbox` when none).
    pub project: Option<String>,
    pub date: Option<CivilDate>,
    pub clock: Option<Clock>,
    /// An event, where a list holds tasks and events together.
    pub event: bool,
}

/// The candidate lists of a follow-up, nearest date first and already filtered by the caller.
#[derive(Debug, Clone, Copy, Default)]
pub struct Candidates<'a> {
    pub open_tasks: &'a [Candidate],
    pub done_tasks: &'a [Candidate],
    pub events: &'a [Candidate],
    pub items: &'a [Candidate],
}

impl<'a> Candidates<'a> {
    fn of(&self, set: CandidateSet) -> &'a [Candidate] {
        let all = match set {
            CandidateSet::OpenTasks => self.open_tasks,
            CandidateSet::DoneTasks => self.done_tasks,
            CandidateSet::Events => self.events,
            CandidateSet::Items => self.items,
        };
        &all[..all.len().min(P_EDIT_CANDIDATES)]
    }
}

/// What a question is waiting for.
#[derive(Debug, Clone, Copy)]
pub enum Pending<'a> {
    /// An unapplied change.
    Change(&'a ChangeDraft),
    /// Anything else, in a line (a series without an end, a reminder without a time).
    Text(&'a str),
}

/// Round 1: the transcript with the recording's moment, its calendar, the user's names and the
/// limits of this memo (`Limits:`, by the transcript's length).
pub fn round1(ctx: &Context, transcript: &str) -> Result<Vec<u8>, Unsendable> {
    check_transcript(transcript)?;
    let mut user = context_block(ctx, true);
    user.push('\n');
    user.push_str(&Limits::of(transcript.len()).line());
    user.push_str("\n\n");
    user.push_str(transcript);
    Ok(body(ROUND1_NAME, ROUND1, ROUND1_RULES, &user))
}

/// The Recorded line and the calendar of a memo, for the requests that come after round 1 (the
/// follow-up must resolve "today's appointment" against the recording day).
pub fn recorded_block(ctx: &Context) -> String {
    context_block(ctx, false)
}

/// The follow-up: all of a memo's changes with the candidates of the lists they need. Candidates are
/// numbered from 1 per list, changes from 0; the answer names them by those numbers. `recorded` is
/// [`recorded_block`] of the memo.
pub fn follow_up(recorded: &str, changes: &[ChangeDraft], candidates: &Candidates) -> Vec<u8> {
    let mut lines = Vec::new();
    let mut used = Vec::new();
    for (index, change) in changes.iter().enumerate() {
        let set = CandidateSet::of(change.kind);
        if !used.contains(&set) {
            used.push(set);
        }
        lines.push(format!(
            "{index}. {} · {}",
            change_text(change),
            set.heading().to_lowercase()
        ));
    }
    let mut user = format!("{recorded}\n\nChanges:\n{}", lines.join("\n"));
    for set in [
        CandidateSet::OpenTasks,
        CandidateSet::DoneTasks,
        CandidateSet::Events,
        CandidateSet::Items,
    ] {
        if used.contains(&set) {
            user.push_str("\n\n");
            user.push_str(&candidate_list(set, candidates.of(set)));
        }
    }
    body(FOLLOW_UP_NAME, FOLLOW_UP, FOLLOW_UP_RULES, &user)
}

/// An answer to a question: the question, what it waits for, its candidates when the change needs
/// them, and the answer's transcript.
pub fn answer(
    ctx: &Context,
    question: &str,
    pending: Pending,
    candidates: Option<(CandidateSet, &[Candidate])>,
    transcript: &str,
) -> Result<Vec<u8>, Unsendable> {
    check_transcript(transcript)?;
    let pending = match pending {
        Pending::Change(change) => change_text(change),
        Pending::Text(text) => line_text(text, K_NAME_MAX * 4),
    };
    let question = if question.trim().is_empty() {
        DEVICE_QUESTION
    } else {
        question
    };
    let mut user = context_block(ctx, false);
    user.push_str(&format!(
        "\n\nQuestion: {}\nWaiting for: {pending}",
        line_text(question, K_NAME_MAX * 4)
    ));
    if let Some((set, list)) = candidates {
        user.push_str("\n\n");
        user.push_str(&candidate_list(
            set,
            &list[..list.len().min(P_EDIT_CANDIDATES)],
        ));
    }
    user.push_str("\n\nAnswer:\n");
    user.push_str(transcript);
    Ok(body(ANSWER_ROUND_NAME, ANSWER_ROUND, ANSWER_RULES, &user))
}

/// What the service rejects removed (`<`, `>`, CR and LF: it refuses the whole request otherwise),
/// cut to `K_NAME_MAX` characters; `None` when nothing is left.
fn clean_name(name: &str) -> Option<String> {
    let clean: String = name
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | '\r' | '\n'))
        .collect();
    let clean: String = clean.trim().chars().take(K_NAME_MAX).collect();
    (!clean.trim().is_empty()).then_some(clean)
}

/// The names that go to transcription as spelling hints, cleaned (see [`clean_name`]), empty ones
/// skipped, at most `P_HINTS_TOTAL_MAX` in the order given.
pub fn keywords<S: AsRef<str>>(names: &[S]) -> Vec<String> {
    names
        .iter()
        .filter_map(|name| clean_name(name.as_ref()))
        .take(P_HINTS_TOTAL_MAX)
        .collect()
}

/// The spelling hints of one upload and of round 1's `Spelling:` line:
/// the product's names, the user's vocabulary in its order, then the projects (most recently used
/// first, at most `P_TX_HINTS_MAX` of them); cleaned as [`keywords`] does, a name that repeats an
/// earlier one apart from case dropped, cut at `P_HINTS_TOTAL_MAX`. The words are the user's own
/// and are never logged.
pub fn hints<V: AsRef<str>, P: AsRef<str>>(vocab: &[V], projects: &[P]) -> Vec<String> {
    hints_of_kinds(vocab, projects, &[] as &[&str]).0
}

/// [`hints`] with the projects' aliases, after every project name so
/// that the cut at `P_HINTS_TOTAL_MAX` takes aliases before names, and how many of each kind it
/// kept. The caller passes the aliases of the projects it passes, in their order.
pub fn hints_of_kinds<V: AsRef<str>, P: AsRef<str>, A: AsRef<str>>(
    vocab: &[V],
    projects: &[P],
    aliases: &[A],
) -> (Vec<String>, HintKinds) {
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    let mut kinds = HintKinds::default();
    let product = PRODUCT_NAMES.iter().map(|n| (*n, 0));
    let vocab = vocab.iter().map(|n| (n.as_ref(), 1));
    let projects = projects
        .iter()
        .take(P_TX_HINTS_MAX)
        .map(|n| (n.as_ref(), 2));
    let aliases = aliases.iter().map(|n| (n.as_ref(), 3));
    for (name, kind) in product.chain(vocab).chain(projects).chain(aliases) {
        if out.len() == P_HINTS_TOTAL_MAX {
            break;
        }
        let Some(name) = clean_name(name) else {
            continue;
        };
        let folded = name.to_lowercase();
        if !seen.contains(&folded) {
            seen.push(folded);
            out.push(name);
            match kind {
                0 => kinds.product += 1,
                1 => kinds.vocab += 1,
                2 => kinds.projects += 1,
                _ => kinds.aliases += 1,
            }
        }
    }
    (out, kinds)
}

fn check_transcript(transcript: &str) -> Result<(), Unsendable> {
    if transcript.trim().is_empty() {
        return Err(Unsendable::NoTranscript);
    }
    if transcript.len() as u64 > K_ORG_TRANSCRIPT_MAX.get() {
        return Err(Unsendable::TooLong);
    }
    Ok(())
}

fn json(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

fn body(name: &str, schema: &str, rules: &str, user: &str) -> Vec<u8> {
    format!(
        "{{\"model\":{},\"store\":false,\"reasoning\":{{\"effort\":{}}},\"max_output_tokens\":{K_ORG_OUTPUT_MAX},\
\"input\":[{{\"role\":\"developer\",\"content\":{}}},{{\"role\":\"user\",\"content\":{}}}],\
\"text\":{{\"format\":{{\"type\":\"json_schema\",\"name\":{},\"strict\":true,\"schema\":{schema}}}}}}}",
        json(P_ORG_MODEL),
        json(K_ORG_EFFORT),
        json(rules),
        json(user),
        json(name),
    )
    .into_bytes()
}

/// `Recorded:` with the calendar, then the user's names; a memo without a recording time says
/// `unknown` and gets no calendar.
fn context_block(ctx: &Context, with_names: bool) -> String {
    let recorded = ctx.recorded.and_then(|t| local_date_time(t, ctx.rule));
    let mut block = match recorded {
        Some(at) => format!(
            "Recorded: {} {} {} ({})\nCalendar:\n{}",
            weekday_name(at.weekday()),
            at.date,
            at.clock,
            line_text(ctx.zone, K_NAME_MAX),
            calendar(at)
        ),
        None => String::from("Recorded: unknown"),
    };
    if with_names {
        block.push('\n');
        block.push_str(&names_line("Projects", ctx.projects));
        block.push('\n');
        block.push_str(&names_line("Tags", ctx.tags));
        block.push('\n');
        block.push_str(&names_line("Spelling", ctx.spelling));
    }
    block
}

/// One line per day from `K_ORG_CAL_BEFORE` days before the recording day to `K_ORG_CAL_AFTER` after,
/// `Fri 2026-10-23 (+1)`.
fn calendar(at: LocalDateTime) -> String {
    let mut lines = Vec::new();
    for offset in -i64::from(K_ORG_CAL_BEFORE)..=i64::from(K_ORG_CAL_AFTER) {
        if let Some(date) = at.date.add_days(offset) {
            lines.push(format!(
                "{} {date} ({offset:+})",
                weekday_name(date.weekday())
            ));
        }
    }
    lines.join("\n")
}

fn names_line(label: &str, names: &[String]) -> String {
    if names.is_empty() {
        return format!("{label}: (none)");
    }
    let names: Vec<String> = names.iter().map(|n| line_text(n, K_NAME_MAX)).collect();
    format!("{label}: {}", names.join(", "))
}

/// Control characters become spaces so a name cannot break a line, and the text is cut.
fn line_text(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    flat.trim().chars().take(max).collect()
}

/// `done · "the dentist task"`, with the new date and time of a reschedule.
fn change_text(change: &ChangeDraft) -> String {
    let kind = match change.kind {
        ChangeKind::Done => "done",
        ChangeKind::Reopen => "reopen",
        ChangeKind::RescheduleTask => "reschedule_task",
        ChangeKind::RescheduleEvent => "reschedule_event",
        ChangeKind::Delete => "delete",
    };
    let phrase = line_text(&change.phrase, LINE_TEXT_MAX).replace('"', "'");
    let mut text = format!("{kind} · \"{phrase}\"");
    if change.all {
        text.push_str(" · all");
    }
    if let Some(date) = &change.new_date {
        text.push_str(&format!(" · new date {}", line_text(date, 10)));
    }
    if let Some(time) = &change.new_time {
        text.push_str(&format!(" · new time {}", line_text(time, 5)));
    }
    text
}

/// `Open tasks:` and a numbered line per candidate, `1. Call the dentist · Inbox · due 2026-10-23`.
fn candidate_list(set: CandidateSet, list: &[Candidate]) -> String {
    if list.is_empty() {
        return format!("{}: (none)", set.heading());
    }
    let mut text = format!("{}:", set.heading());
    for (index, candidate) in list.iter().enumerate() {
        text.push_str(&format!(
            "\n{}. {}",
            index + 1,
            candidate_text(set, candidate)
        ));
    }
    text
}

fn candidate_text(set: CandidateSet, candidate: &Candidate) -> String {
    let title = line_text(&candidate.title, LINE_TEXT_MAX);
    let when = candidate.date.map(|date| match candidate.clock {
        Some(clock) => format!("{date} {clock}"),
        None => date.to_string(),
    });
    let when_or_none = || when.clone().unwrap_or_else(|| "no date".into());
    if set.is_event() {
        return format!("{title} · {}", when_or_none());
    }
    if candidate.event {
        return format!("{title} · event · {}", when_or_none());
    }
    let project = candidate
        .project
        .as_deref()
        .map_or_else(|| "Inbox".to_string(), |p| line_text(p, K_NAME_MAX));
    let due = when.map_or_else(|| "no date".to_string(), |when| format!("due {when}"));
    format!("{title} · {project} · {due}")
}
