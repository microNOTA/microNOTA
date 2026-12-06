// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The evaluation set: loads `tools/evalset/cases/`, writes
//! the exact request bodies the device would send, and scores stored answers through `classify` and
//! `check`, per case group.
//!
//! * `cargo test -p nota-core --test evalset -- --ignored write` writes `target/evalset/requests/`.
//! * `cargo test -p nota-core --test evalset -- --nocapture stored_answers` prints the score of the
//!   answers in `tools/evalset/answers/<model>-<effort>/` (`EVALSET_ANSWERS_DIR` names another directory).
//!
//! The scorer judges nothing: the go criteria are read from its report by the paid run. It does
//! replace nothing of the device's rules: an answer is classified and checked by the production code and
//! only then compared with the expectation of the case.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::fs;
use std::path::{Path, PathBuf};

use nota_core::agenda::arena::Id;
use nota_core::agenda::journal::Op;
use nota_core::agenda::model::{
    Agenda, Event, EventId, ItemRef, ProjectId, Source, Task, TaskBody, TaskId, When,
    NOTE_ALREADY_LISTED,
};
use nota_core::date::{to_utc, CivilDate, Clock, LocalDateTime};
use nota_core::normalise;
use nota_core::organise::answer::check::{
    check, CheckCtx, Checked, EventEnd, EventItem, QuestionKind, ReminderSpec, TaskItem,
};
use nota_core::organise::answer::{classify, OrgOutcome};
use nota_core::organise::commit::{build, BuildEnv};
use nota_core::organise::dayparts::Defaults;
use nota_core::organise::limits::Limits;
use nota_core::organise::request::{self, Candidate, Candidates, Context};
use nota_core::organise::resolve::{same_item, Offer};
use nota_core::organise::rounds::Commit;
use nota_core::organise::schema::{ChangeDraft, ChangeKind, DateOrigin, FollowUp, Round1};
use nota_core::params::{K_ORG_EFFORT, P_CAPACITY, P_EDIT_CANDIDATES, P_ORG_MODEL};
use nota_core::recording::RecordingId;
use nota_core::time::UnixSecs;
use nota_core::transcribe::answer::Headers;
use nota_core::tz::{self, TzRule};
use nota_core::tzdb;
use serde::Deserialize;

// --- The case format (tools/evalset/README.md) ------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: String,
    group: String,
    lang: String,
    #[serde(default)]
    note: Option<String>,
    /// A case the answer key is unsure of; the report lists these for the user.
    #[serde(default)]
    borderline: Option<String>,
    transcript: String,
    /// Local `YYYY-MM-DD HH:MM`; `null` is a memo recorded while the clock was not set.
    recorded: Option<String>,
    zone: String,
    /// Documentation only: when the memo is organised. The request carries no "today".
    #[serde(default)]
    organised: Option<String>,
    #[serde(default)]
    projects: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    existing: Existing,
    expect: Expect,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Existing {
    #[serde(default)]
    tasks: Vec<ExistingTask>,
    #[serde(default)]
    events: Vec<ExistingEvent>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExistingTask {
    title: String,
    project: Option<String>,
    due: Option<String>,
    time: Option<String>,
    #[serde(default)]
    done: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExistingEvent {
    title: String,
    start: Option<String>,
    time: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Expect {
    #[serde(default)]
    tasks: Vec<ExpTask>,
    #[serde(default)]
    events: Vec<ExpEvent>,
    #[serde(default)]
    changes: Vec<ExpChange>,
    /// Kinds, in any order: `series_end`, `series_cap`, `series_rule`, `reminder_time`, `change`.
    #[serde(default)]
    questions: Vec<String>,
    /// The tasks of the key are found by their title words anywhere in the answer, which may hold more (a long memo's
    /// sub-actions: the model splits them differently from sample to sample); a task of the answer that no key task
    /// matches still may not carry a date.
    #[serde(default)]
    loose_tasks: bool,
    /// With `loose_tasks`: at least this many tasks and summary bullets survive the device's check.
    #[serde(default)]
    min_tasks: usize,
    #[serde(default)]
    min_summary: usize,
    #[serde(default)]
    must_not: MustNot,
    /// The titles the memo's result says `Already on the list` for, in order. Present
    /// (even empty): the memo is committed by the device's own `commit::build` against an agenda made
    /// from `existing`. Absent: not checked. Not with `changes`.
    already_listed: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpTask {
    /// Lower-case words the title must contain.
    words: Vec<String>,
    due: Option<String>,
    /// A date the memo only implies ("danach" after an item dated tomorrow): the task may carry it, worked out from a
    /// relative word, or none; any other date is wrong or invented. Absent: not allowed.
    maybe_due: Option<String>,
    time: Option<String>,
    origin: DateOrigin,
    /// `Inbox` or a project name (matched by `normalise::key`); absent: not checked.
    project: Option<String>,
    /// The existing top-level project a new sub-project is filed under (`Work › Gamma`); absent: not checked.
    parent: Option<String>,
    priority: Option<u8>,
    reminders: Option<usize>,
    /// The reminders in order, as the device works them out; absent: not checked.
    remind: Option<Vec<ExpReminder>>,
    repeat: Option<ExpRepeat>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ExpReminder {
    At { date: String, time: String },
    Before(u32),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpRepeat {
    instances: usize,
    last: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpEvent {
    words: Vec<String>,
    start: Option<String>,
    time: Option<String>,
    origin: DateOrigin,
    /// Absent: not checked.
    end: Option<ExpEnd>,
    /// Absent: not checked.
    remind: Option<Vec<ExpReminder>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ExpEnd {
    Point,
    Length(u32),
    Until { date: String, time: Option<String> },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpChange {
    kind: ChangeKind,
    phrase: String,
    new_date: Option<String>,
    new_time: Option<String>,
    /// The 1-based position of the clear match in the candidate list the follow-up carries.
    #[serde(rename = "match")]
    matched: Option<u32>,
    /// The speaker says "both" or "all of them": the follow-up line says `· all`.
    #[serde(default)]
    all: bool,
    /// Several positions that are one item twice, applied without a question (needs `all`).
    #[serde(default)]
    matches: Vec<u32>,
    /// Several candidates could be meant: a question, nothing changed.
    #[serde(default)]
    question: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MustNot {
    /// Lower-case words that must not appear in any task or event title.
    #[serde(default)]
    words: Vec<String>,
    /// No date at all in the result (an unsure date is dropped).
    #[serde(default)]
    any_date: bool,
}

// --- Loading -----------------------------------------------------------------------------------

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn cases_dir() -> PathBuf {
    repo().join("tools/evalset/cases")
}

fn answers_dir() -> PathBuf {
    match std::env::var_os("EVALSET_ANSWERS_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => repo().join(format!(
            "tools/evalset/answers/{P_ORG_MODEL}-{K_ORG_EFFORT}"
        )),
    }
}

fn load_cases() -> Vec<Case> {
    let mut files: Vec<PathBuf> = fs::read_dir(cases_dir())
        .expect("tools/evalset/cases")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    files
        .iter()
        .map(|path| {
            let text = fs::read_to_string(path).expect("a readable case");
            let case: Case =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            assert_eq!(case.id, stem, "{}: the id is the file name", path.display());
            case
        })
        .collect()
}

fn date(text: &str) -> Result<CivilDate, String> {
    CivilDate::parse(text).ok_or_else(|| format!("not a date: {text:?}"))
}

fn clock(text: &str) -> Result<Clock, String> {
    Clock::parse(text).ok_or_else(|| format!("not a time: {text:?}"))
}

fn opt_date(text: &Option<String>) -> Result<Option<CivilDate>, String> {
    text.as_deref().map(date).transpose()
}

fn opt_clock(text: &Option<String>) -> Result<Option<Clock>, String> {
    text.as_deref().map(clock).transpose()
}

fn local(text: &str) -> Result<LocalDateTime, String> {
    let (day, time) = text
        .split_once(' ')
        .ok_or_else(|| format!("not a local date and time: {text:?}"))?;
    Ok(LocalDateTime {
        date: date(day)?,
        clock: clock(time)?,
    })
}

struct Moment {
    rule: TzRule,
    recorded: Option<LocalDateTime>,
    instant: Option<UnixSecs>,
}

fn moment(case: &Case) -> Result<Moment, String> {
    let text = tzdb::rule_text(&case.zone).ok_or_else(|| format!("unknown zone {}", case.zone))?;
    let rule = tz::parse(text).map_err(|e| format!("{e:?}"))?;
    let recorded = case.recorded.as_deref().map(local).transpose()?;
    let instant = recorded.map(|at| to_utc(at.date, Some(at.clock), &rule));
    Ok(Moment {
        rule,
        recorded,
        instant,
    })
}

// --- Candidates and the request bodies -----------------------------------------------------------

struct Lists {
    open_tasks: Vec<Candidate>,
    done_tasks: Vec<Candidate>,
    events: Vec<Candidate>,
    /// Open tasks, then events: what a delete looks in.
    items: Vec<Candidate>,
}

/// Nearest date first, undated last; events from the recording day on. The device's
/// own rule is `agenda::change::candidates`; this mirrors it for the cases.
fn lists(case: &Case, recorded: Option<LocalDateTime>) -> Result<Lists, String> {
    let base = recorded.map(|at| at.date);
    let order = |mut list: Vec<Candidate>| {
        let distance = |c: &Candidate| match (c.date, base) {
            (Some(d), Some(b)) => Some((d.days() - b.days()).unsigned_abs()),
            (Some(_), None) => Some(0),
            (None, _) => None,
        };
        list.sort_by_key(|c| (distance(c).is_none(), distance(c)));
        list.truncate(P_EDIT_CANDIDATES);
        list
    };
    let (mut open_tasks, mut done_tasks, mut events) = (vec![], vec![], vec![]);
    for task in &case.existing.tasks {
        let candidate = Candidate {
            title: task.title.clone(),
            project: task.project.clone(),
            date: opt_date(&task.due)?,
            clock: opt_clock(&task.time)?,
            event: false,
        };
        if task.done {
            done_tasks.push(candidate);
        } else {
            open_tasks.push(candidate);
        }
    }
    for event in &case.existing.events {
        let candidate = Candidate {
            title: event.title.clone(),
            project: None,
            date: opt_date(&event.start)?,
            clock: opt_clock(&event.time)?,
            event: true,
        };
        let upcoming = match (candidate.date, base) {
            (Some(d), Some(b)) => d >= b,
            _ => true,
        };
        if upcoming {
            events.push(candidate);
        }
    }
    let items = order(open_tasks.iter().chain(&events).cloned().collect());
    Ok(Lists {
        items,
        open_tasks: order(open_tasks),
        done_tasks: order(done_tasks),
        events: order(events),
    })
}

impl Lists {
    /// The candidates a kind of change looks in (a delete: open tasks and events together).
    fn of(&self, kind: ChangeKind) -> &[Candidate] {
        match kind {
            ChangeKind::Done | ChangeKind::RescheduleTask => &self.open_tasks,
            ChangeKind::Reopen => &self.done_tasks,
            ChangeKind::RescheduleEvent => &self.events,
            ChangeKind::Delete => &self.items,
        }
    }

    fn len_for(&self, kind: ChangeKind) -> usize {
        self.of(kind).len()
    }
}

/// The device's own rule: the numbered candidates are one item listed more than once.
fn one_item_twice(list: &[Candidate], numbers: &[i64]) -> bool {
    let offers: Vec<Offer> = numbers
        .iter()
        .map(|&n| {
            let shown = list[n as usize - 1].clone();
            let item = if shown.event {
                ItemRef::Event(EventId::from_raw(n as u32))
            } else {
                ItemRef::Task(TaskId::from_raw(n as u32))
            };
            Offer { item, shown }
        })
        .collect();
    same_item(&offers.iter().collect::<Vec<_>>())
}

fn drafts(case: &Case) -> Vec<ChangeDraft> {
    case.expect
        .changes
        .iter()
        .map(|c| ChangeDraft {
            kind: c.kind,
            phrase: c.phrase.clone(),
            all: c.all,
            new_date: c.new_date.clone(),
            new_time: c.new_time.clone(),
            day_part: None,
            weekend: false,
            date_origin: if c.new_date.is_some() {
                DateOrigin::Explicit
            } else {
                DateOrigin::Unknown
            },
        })
        .collect()
}

/// `(name, body)` per request of a case: round 1, and the follow-up built from the expected changes.
fn requests(case: &Case) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let at = moment(case)?;
    let spelling = request::hints(&[] as &[&str], &case.projects);
    let ctx = Context {
        recorded: at.instant,
        zone: &case.zone,
        rule: &at.rule,
        projects: &case.projects,
        tags: &case.tags,
        spelling: &spelling,
    };
    let round1 = request::round1(&ctx, &case.transcript).map_err(|e| format!("{e:?}"))?;
    let mut out = vec![("round1", round1)];
    if !case.expect.changes.is_empty() {
        let lists = lists(case, at.recorded)?;
        let body = request::follow_up(
            &request::recorded_block(&ctx),
            &drafts(case),
            &Candidates {
                open_tasks: &lists.open_tasks,
                done_tasks: &lists.done_tasks,
                events: &lists.events,
                items: &lists.items,
            },
        );
        out.push(("follow_up", body));
    }
    Ok(out)
}

// --- Validation ------------------------------------------------------------------------------------

fn problems(case: &Case) -> Vec<String> {
    let mut found = Vec::new();
    let mut note = |what: &str, result: Result<(), String>| {
        if let Err(e) = result {
            found.push(format!("{what}: {e}"));
        }
    };
    let check_date = |text: &Option<String>| opt_date(text).map(|_| ());
    let check_time = |text: &Option<String>| opt_clock(text).map(|_| ());
    note("moment", moment(case).map(|_| ()));
    for (what, text) in [("note", &case.note), ("borderline", &case.borderline)] {
        let empty = text.as_deref().is_some_and(|t| t.trim().is_empty());
        note(what, if empty { Err("empty".into()) } else { Ok(()) });
    }
    if let (Some(organised), Some(recorded)) = (&case.organised, &case.recorded) {
        let later = match (local(organised), local(recorded)) {
            (Ok(o), Ok(r)) => o >= r,
            _ => false,
        };
        note(
            "organised",
            if later {
                Ok(())
            } else {
                Err("not a time at or after the recording".into())
            },
        );
    }
    note(
        "lang",
        if ["en", "de"].contains(&case.lang.as_str()) {
            Ok(())
        } else {
            Err(format!("{:?} is not en or de", case.lang))
        },
    );
    note(
        "text",
        if case.transcript.trim().is_empty() || case.group.trim().is_empty() {
            Err("empty transcript or group".into())
        } else {
            Ok(())
        },
    );
    for task in &case.existing.tasks {
        note("existing task", check_date(&task.due));
        note("existing task", check_time(&task.time));
    }
    for event in &case.existing.events {
        note("existing event", check_date(&event.start));
        note("existing event", check_time(&event.time));
    }
    for task in &case.expect.tasks {
        note("task", check_date(&task.due));
        note("task", check_time(&task.time));
        note("task", non_empty(&task.words));
        if let Some(r) = &task.repeat {
            note("repeat", date(&r.last).map(|_| ()));
        }
    }
    for event in &case.expect.events {
        note("event", check_date(&event.start));
        note("event", check_time(&event.time));
        note("event", non_empty(&event.words));
        if let Some(ExpEnd::Until { date: d, time }) = &event.end {
            note("end", date(d).map(|_| ()));
            note("end", check_time(time));
        }
    }
    for task in &case.expect.tasks {
        note("remind", reminders(task.remind.as_deref()).map(|_| ()));
    }
    for event in &case.expect.events {
        note("remind", reminders(event.remind.as_deref()).map(|_| ()));
    }
    note(
        "already_listed",
        if case.expect.already_listed.is_some() && !case.expect.changes.is_empty() {
            Err("not together with changes".into())
        } else {
            Ok(())
        },
    );
    let lists = lists(case, moment(case).ok().and_then(|m| m.recorded));
    for change in &case.expect.changes {
        note("change", check_date(&change.new_date));
        note("change", check_time(&change.new_time));
        if let (Some(n), Ok(lists)) = (change.matched, &lists) {
            let fits = (1..=lists.len_for(change.kind)).contains(&(n as usize));
            note(
                "change",
                if fits && !change.question && change.matches.is_empty() {
                    Ok(())
                } else {
                    Err(format!(
                        "match {n} is not a candidate, or the change is also a question or has matches"
                    ))
                },
            );
        }
        if let (false, Ok(lists)) = (change.matches.is_empty(), &lists) {
            let len = lists.len_for(change.kind);
            let fits = change
                .matches
                .iter()
                .all(|&n| (1..=len).contains(&(n as usize)));
            let distinct =
                change.matches.iter().collect::<BTreeSet<_>>().len() == change.matches.len();
            note(
                "change",
                if fits && distinct && change.matches.len() > 1 && change.all && !change.question {
                    Ok(())
                } else {
                    Err("matches are two or more distinct candidates of a change marked all, not a question".into())
                },
            );
        }
        if change.all && change.matched.is_none() && change.matches.is_empty() && !change.question {
            note("change", Err("a change marked all matches several".into()));
        }
    }
    for kind in &case.expect.questions {
        let known = [
            "series_end",
            "series_cap",
            "series_rule",
            "reminder_time",
            "change",
            "day",
        ];
        note(
            "question",
            if known.contains(&kind.as_str()) {
                Ok(())
            } else {
                Err(format!("unknown kind {kind:?}"))
            },
        );
    }
    found
}

fn reminders(want: Option<&[ExpReminder]>) -> Result<Option<Vec<ReminderSpec>>, String> {
    want.map(|list| {
        list.iter()
            .map(|r| match r {
                ExpReminder::At { date: d, time } => Ok(ReminderSpec::At {
                    date: date(d)?,
                    clock: clock(time)?,
                }),
                ExpReminder::Before(minutes) => Ok(ReminderSpec::Before(*minutes)),
            })
            .collect()
    })
    .transpose()
}

fn non_empty(words: &[String]) -> Result<(), String> {
    if words.is_empty() || words.iter().any(|w| w.trim().is_empty()) {
        Err("words must be a list of non-empty words".into())
    } else {
        Ok(())
    }
}

// --- Scoring -----------------------------------------------------------------------------------------

#[derive(Debug)]
struct Score {
    id: String,
    group: String,
    failures: Vec<String>,
    /// A date in the result where the key expects none.
    invented: bool,
}

impl Score {
    fn ok(&self) -> bool {
        self.failures.is_empty()
    }
}

struct Run {
    failures: Vec<String>,
    invented: bool,
}

impl Run {
    fn is<T: PartialEq + Debug>(&mut self, what: String, got: T, want: T) {
        if got != want {
            self.failures
                .push(format!("{what}: got {got:?}, want {want:?}"));
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone)]
enum Verdict {
    Match(u32),
    /// Several positions that are one item twice, for a change marked `all`.
    Several(Vec<u32>),
    Question,
    NotFound,
}

fn question_name(kind: QuestionKind) -> &'static str {
    match kind {
        QuestionKind::SeriesEnd => "series_end",
        QuestionKind::SeriesCap => "series_cap",
        QuestionKind::SeriesRule => "series_rule",
        QuestionKind::ReminderTime => "reminder_time",
        QuestionKind::Day => "day",
    }
}

fn has_words(title: &str, words: &[String]) -> bool {
    let title = title.to_lowercase();
    words.iter().all(|w| title.contains(&w.to_lowercase()))
}

fn score_case(case: &Case, round1: &[u8], follow_up: Option<&[u8]>) -> Score {
    let mut run = Run {
        failures: Vec::new(),
        invented: false,
    };
    if let Err(e) = judge(case, round1, follow_up, &mut run) {
        run.failures.push(e);
    }
    Score {
        id: case.id.clone(),
        group: case.group.clone(),
        failures: run.failures,
        invented: run.invented,
    }
}

fn judge(
    case: &Case,
    round1: &[u8],
    follow_up: Option<&[u8]>,
    run: &mut Run,
) -> Result<(), String> {
    let at = moment(case)?;
    let draft = match classify::<Round1>(200, &Headers::default(), round1) {
        OrgOutcome::Answer(draft) => draft,
        other => return Err(format!("round 1 is {}, not an answer", other.class())),
    };
    let slots = |capacity: u32, used: usize| (capacity as usize).saturating_sub(used);
    let ctx = CheckCtx {
        recorded: at.recorded,
        projects: &case.projects,
        project_aliases: &[],
        project_parents: &[],
        tags: &case.tags,
        project_slots: slots(P_CAPACITY.projects, case.projects.len()),
        tag_slots: slots(P_CAPACITY.tags, case.tags.len()),
        questions_waiting: 0,
        defaults: key_defaults(),
    };
    let checked = check(draft, &ctx, Limits::of(case.transcript.len()))
        .map_err(|e| format!("round 1 has no text for a {:?} question", e.kind))?;
    tasks(case, &checked, run)?;
    events(case, &checked, run)?;
    let mut questions: Vec<String> = checked
        .questions
        .iter()
        .map(|q| question_name(q.kind).to_string())
        .collect();
    questions.extend(changes(case, &checked, at.recorded, follow_up, run)?);
    questions.sort();
    let mut want = case.expect.questions.clone();
    want.sort();
    run.is("questions".into(), questions, want);
    must_not(case, &checked, run);
    already_listed(case, &at, &checked, run)
}

/// The settings the answer keys are written against: a key says
/// "09:00" for `P_MORNING` and an hour for `P_EVT_LEN`, so a changed default shows up here, not as
/// a model regression.
fn key_defaults() -> Defaults {
    Defaults::default()
}

/// Commits the checked memo with the device's own `commit::build` against an agenda made
/// from `existing` and compares the titles the result says `Already on the list` for.
fn already_listed(
    case: &Case,
    at: &Moment,
    checked: &Checked,
    run: &mut Run,
) -> Result<(), String> {
    let Some(want) = &case.expect.already_listed else {
        return Ok(());
    };
    let agenda = agenda_of(case)?;
    let commit = Commit {
        memo: RecordingId::new(1).ok_or("recording id")?,
        result: checked.clone(),
        changes: Vec::new(),
        usage: Default::default(),
    };
    let env = BuildEnv {
        now: at.instant.or(Some(UnixSecs::new(1_790_000_000))),
        zone: &case.zone,
        rule: &at.rule,
        model: P_ORG_MODEL,
        audio: None,
    };
    let Op::Commit { memo, outcome } = build(&agenda, &commit, &env) else {
        return Err("commit::build did not make a commit".into());
    };
    let found: Vec<String> = memo
        .notes
        .iter()
        .filter_map(|n| n.strip_prefix(NOTE_ALREADY_LISTED))
        .map(str::to_owned)
        .collect();
    run.is("already listed".into(), found, want.clone());
    let items = checked.tasks.len() + checked.events.len();
    run.is(
        "items made".into(),
        outcome.tasks.len() + outcome.events.len(),
        items.saturating_sub(want.len()),
    );
    Ok(())
}

/// The tasks and events a case already holds, as the agenda the device would commit into.
fn agenda_of(case: &Case) -> Result<Agenda, String> {
    let e = |e: nota_core::agenda::model::Error| format!("{e:?}");
    let mut agenda = Agenda::new();
    let zone = agenda.intern_zone(&case.zone).map_err(e)?;
    let when = |day: &Option<String>, time: &Option<String>| -> Result<Option<When>, String> {
        Ok(opt_date(day)?.map(|date| When {
            date,
            clock: time.as_deref().and_then(Clock::parse),
            zone,
        }))
    };
    for task in &case.existing.tasks {
        let title = agenda.add_text(&task.title).map_err(e)?;
        let body = TaskBody {
            due: when(&task.due, &task.time)?,
            ..TaskBody::new(title, ProjectId::INBOX)
        };
        let id = agenda
            .add_task(|id| Task::new(id, body, Source::Page, UnixSecs::new(1_000)))
            .map_err(e)?;
        if let Some(stored) = agenda.task_mut(id) {
            stored.done = task.done;
        }
    }
    for event in &case.existing.events {
        let title = agenda.add_text(&event.title).map_err(e)?;
        let start = when(&event.start, &event.time)?;
        agenda
            .add_event(|id| {
                let mut stored = Event::new(id, title, Source::Page, UnixSecs::new(1_000));
                stored.start = start;
                stored
            })
            .map_err(e)?;
    }
    Ok(agenda)
}

/// `loose_tasks` (a long diary): the key names a few tasks by one word each, the answer may hold more and date
/// them as the memo does; what the case proves is that the long limits keep at least `min_tasks` tasks and
/// `min_summary` bullets. No date is judged here (the strict cases do that).
fn loose_tasks(case: &Case, checked: &Checked, run: &mut Run) {
    let mut used = vec![false; checked.tasks.len()];
    for w in &case.expect.tasks {
        let found = (0..checked.tasks.len())
            .find(|&i| !used[i] && has_words(&checked.tasks[i].title, &w.words));
        match found {
            Some(i) => used[i] = true,
            None => run
                .failures
                .push(format!("no task with the words {:?}", w.words)),
        }
    }
    if checked.tasks.len() < case.expect.min_tasks {
        run.failures.push(format!(
            "{} tasks, at least {} wanted",
            checked.tasks.len(),
            case.expect.min_tasks
        ));
    }
    if checked.summary.len() < case.expect.min_summary {
        run.failures.push(format!(
            "{} summary bullets, at least {} wanted",
            checked.summary.len(),
            case.expect.min_summary
        ));
    }
}

fn tasks(case: &Case, checked: &Checked, run: &mut Run) -> Result<(), String> {
    let want = &case.expect.tasks;
    if case.expect.loose_tasks {
        loose_tasks(case, checked, run);
        return Ok(());
    }
    for (i, got) in checked.tasks.iter().enumerate() {
        if got.due.date.is_some()
            && want
                .get(i)
                .is_none_or(|w| w.due.is_none() && !implied(got, w))
        {
            run.invented = true;
        }
    }
    run.is("task count".into(), checked.tasks.len(), want.len());
    if checked.tasks.len() != want.len() {
        return Ok(());
    }
    for (i, (got, want)) in checked.tasks.iter().zip(want).enumerate() {
        task(i, got, want, run)?;
    }
    Ok(())
}

/// The task carries the date its key only allows as implied by the memo (`maybe_due`).
fn implied(got: &TaskItem, want: &ExpTask) -> bool {
    got.due.date.is_some() && got.due.date == opt_date(&want.maybe_due).ok().flatten()
}

fn task(i: usize, got: &TaskItem, want: &ExpTask, run: &mut Run) -> Result<(), String> {
    let at = format!("task {i}");
    if !has_words(&got.title, &want.words) {
        run.failures
            .push(format!("{at}: the title lacks {:?}", want.words));
    }
    if implied(got, want) {
        run.is(format!("{at} time"), got.due.clock, opt_clock(&want.time)?);
        origin_is(run, &at, got.due.origin, DateOrigin::Relative);
    } else {
        run.is(format!("{at} due"), got.due.date, opt_date(&want.due)?);
        run.is(format!("{at} time"), got.due.clock, opt_clock(&want.time)?);
        origin_is(run, &at, got.due.origin, want.origin);
    }
    if let Some(project) = &want.project {
        let key = normalise::key(project);
        let wanted = (key != "inbox").then_some(key);
        let found = got.project.as_ref().map(|p| normalise::key(&p.name));
        run.is(format!("{at} project"), found, wanted);
    }
    if let Some(parent) = &want.parent {
        let found = got
            .project
            .as_ref()
            .and_then(|p| p.parent.as_deref())
            .map(normalise::key);
        run.is(
            format!("{at} parent project"),
            found,
            Some(normalise::key(parent)),
        );
    }
    if let Some(priority) = want.priority {
        run.is(format!("{at} priority"), got.priority, priority);
    }
    if let Some(reminders) = want.reminders {
        run.is(format!("{at} reminders"), got.reminders.len(), reminders);
    }
    if let Some(spec) = reminders(want.remind.as_deref())? {
        run.is(format!("{at} remind"), got.reminders.clone(), spec);
    }
    let found = got
        .repeat
        .as_ref()
        .map(|r| (r.dates.len(), r.dates.last().copied()));
    let wanted = match &want.repeat {
        Some(r) => Some((r.instances, Some(date(&r.last)?))),
        None => None,
    };
    run.is(format!("{at} repeat"), found, wanted);
    Ok(())
}

/// A key of `relative` means "worked out from a relative word" and also accepts the two words
/// the newer prompt asks for (`tomorrow`, `day_after_tomorrow`; the stored answers of before say `relative`); a key naming the
/// word wants exactly that word, which is how the small-hours cases pin it.
fn origin_is(run: &mut Run, at: &str, got: DateOrigin, want: DateOrigin) {
    if want == DateOrigin::Relative && got.is_word() {
        return;
    }
    run.is(format!("{at} origin"), got, want);
}

fn events(case: &Case, checked: &Checked, run: &mut Run) -> Result<(), String> {
    let want = &case.expect.events;
    for (i, got) in checked.events.iter().enumerate() {
        if got.start.date.is_some() && want.get(i).is_none_or(|w| w.start.is_none()) {
            run.invented = true;
        }
    }
    run.is("event count".into(), checked.events.len(), want.len());
    if checked.events.len() != want.len() {
        return Ok(());
    }
    for (i, (got, want)) in checked.events.iter().zip(want).enumerate() {
        event(i, got, want, run)?;
    }
    Ok(())
}

fn event(i: usize, got: &EventItem, want: &ExpEvent, run: &mut Run) -> Result<(), String> {
    let at = format!("event {i}");
    if !has_words(&got.title, &want.words) {
        run.failures
            .push(format!("{at}: the title lacks {:?}", want.words));
    }
    run.is(
        format!("{at} start"),
        got.start.date,
        opt_date(&want.start)?,
    );
    run.is(
        format!("{at} time"),
        got.start.clock,
        opt_clock(&want.time)?,
    );
    origin_is(run, &at, got.start.origin, want.origin);
    if let Some(spec) = reminders(want.remind.as_deref())? {
        run.is(format!("{at} remind"), got.reminders.clone(), spec);
    }
    let wanted = match &want.end {
        None => return Ok(()),
        Some(ExpEnd::Point) => EventEnd::Point,
        Some(ExpEnd::Length(minutes)) => EventEnd::Length(*minutes),
        Some(ExpEnd::Until { date: d, time }) => EventEnd::Until {
            date: date(d)?,
            clock: opt_clock(time)?,
        },
    };
    run.is(format!("{at} end"), got.end, wanted);
    Ok(())
}

/// Compares the changes of round 1, then the follow-up's verdict on each; returns the questions the
/// verdicts raise.
fn changes(
    case: &Case,
    checked: &Checked,
    recorded: Option<LocalDateTime>,
    follow_up: Option<&[u8]>,
    run: &mut Run,
) -> Result<Vec<String>, String> {
    let want = &case.expect.changes;
    for (i, got) in checked.changes.iter().enumerate() {
        if got.new_date.is_some() && want.get(i).is_none_or(|w| w.new_date.is_none()) {
            run.invented = true;
        }
    }
    run.is("change count".into(), checked.changes.len(), want.len());
    if checked.changes.len() != want.len() {
        return Ok(vec![]);
    }
    for (i, (got, want)) in checked.changes.iter().zip(want).enumerate() {
        let at = format!("change {i}");
        run.is(format!("{at} kind"), got.kind, want.kind);
        run.is(format!("{at} all"), got.all, want.all);
        run.is(
            format!("{at} date"),
            got.new_date,
            opt_date(&want.new_date)?,
        );
        run.is(
            format!("{at} time"),
            got.new_time,
            opt_clock(&want.new_time)?,
        );
    }
    if want.is_empty() {
        return Ok(vec![]);
    }
    let Some(body) = follow_up else {
        run.failures.push("the follow-up answer is missing".into());
        return Ok(vec![]);
    };
    let answer = match classify::<FollowUp>(200, &Headers::default(), body) {
        OrgOutcome::Answer(answer) => answer,
        other => {
            run.failures
                .push(format!("the follow-up is {}, not an answer", other.class()));
            return Ok(vec![]);
        }
    };
    let lists = lists(case, recorded)?;
    let mut questions = Vec::new();
    for (i, expected) in want.iter().enumerate() {
        let found = answer.changes.iter().find(|c| c.change == i as i64);
        let offered = lists.of(expected.kind);
        let verdict = match found {
            Some(c)
                if c.clear
                    && !c.matches.is_empty()
                    && c.matches
                        .iter()
                        .all(|&n| (1..=offered.len() as i64).contains(&n)) =>
            {
                match c.matches[..] {
                    [n] => Verdict::Match(n as u32),
                    _ if expected.all && one_item_twice(offered, &c.matches) => {
                        Verdict::Several(c.matches.iter().map(|&n| n as u32).collect())
                    }
                    _ => Verdict::Question,
                }
            }
            Some(c) if c.possible.len() > 1 => Verdict::Question,
            _ => Verdict::NotFound,
        };
        let wanted = match (expected.matched, expected.question) {
            (Some(n), _) => Verdict::Match(n),
            (None, true) => Verdict::Question,
            _ if !expected.matches.is_empty() => Verdict::Several(expected.matches.clone()),
            (None, false) => Verdict::NotFound,
        };
        let asked = verdict == Verdict::Question;
        run.is(format!("change {i} match"), verdict, wanted);
        if asked {
            questions.push("change".to_string());
        }
    }
    Ok(questions)
}

fn must_not(case: &Case, checked: &Checked, run: &mut Run) {
    let titles = checked
        .tasks
        .iter()
        .map(|t| t.title.as_str())
        .chain(checked.events.iter().map(|e| e.title.as_str()));
    for title in titles {
        let lower = title.to_lowercase();
        for word in &case.expect.must_not.words {
            if lower.contains(&word.to_lowercase()) {
                run.failures
                    .push(format!("must not appear: {word:?} in a title"));
            }
        }
    }
    if case.expect.must_not.any_date && has_any_date(checked) {
        run.invented = true;
        run.failures
            .push("must not hold any date, but one is set".into());
    }
}

fn has_any_date(checked: &Checked) -> bool {
    let task = |t: &TaskItem| t.due.date.is_some() || t.repeat.is_some() || !t.reminders.is_empty();
    let event = |e: &EventItem| {
        e.start.date.is_some() || !matches!(e.end, EventEnd::Point) || !e.reminders.is_empty()
    };
    checked.tasks.iter().any(task)
        || checked.events.iter().any(event)
        || checked.changes.iter().any(|c| c.new_date.is_some())
}

/// The report: one line per group, the totals, the cases with a failure.
fn report(scores: &[Score]) -> String {
    if scores.is_empty() {
        return "evalset: 0 cases with stored answers".to_string();
    }
    let mut groups: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for score in scores {
        let entry = groups.entry(score.group.as_str()).or_default();
        entry.1 += 1;
        entry.0 += usize::from(score.ok());
    }
    let mut text = format!("evalset: {} cases with stored answers\n", scores.len());
    for (group, (ok, total)) in &groups {
        text.push_str(&format!("  {group:<24} {ok}/{total}\n"));
    }
    let ok = scores.iter().filter(|s| s.ok()).count();
    let invented: Vec<&str> = scores
        .iter()
        .filter(|s| s.invented)
        .map(|s| s.id.as_str())
        .collect();
    text.push_str(&format!(
        "  right in full: {ok}/{} ({:.0} %)\n  invented date: {}\n",
        scores.len(),
        100.0 * ok as f64 / scores.len() as f64,
        if invented.is_empty() {
            "none".to_string()
        } else {
            invented.join(", ")
        }
    ));
    for score in scores.iter().filter(|s| !s.ok()) {
        text.push_str(&format!("  {} [{}]\n", score.id, score.group));
        for failure in &score.failures {
            text.push_str(&format!("      {failure}\n"));
        }
    }
    text
}

/// Scores every case that has a stored `<id>.round1.json`; an answer file no case owns is an error.
fn score_stored(cases: &[Case], dir: &PathBuf) -> Result<Vec<Score>, String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(vec![]);
    };
    let mut known: Vec<String> = Vec::new();
    for case in cases {
        known.push(format!("{}.round1.json", case.id));
        known.push(format!("{}.follow_up.json", case.id));
    }
    for entry in entries {
        let name = entry
            .map_err(|e| e.to_string())?
            .file_name()
            .to_string_lossy()
            .into_owned();
        let answer = name.ends_with(".round1.json") || name.ends_with(".follow_up.json");
        if answer && !known.contains(&name) {
            return Err(format!("{name}: no case has this id"));
        }
    }
    let mut scores = Vec::new();
    for case in cases {
        let Ok(round1) = fs::read(dir.join(format!("{}.round1.json", case.id))) else {
            continue;
        };
        let follow_up = fs::read(dir.join(format!("{}.follow_up.json", case.id))).ok();
        scores.push(score_case(case, &round1, follow_up.as_deref()));
    }
    Ok(scores)
}

/// The cases that have no stored round-1 answer yet (new cases wait for the next recording; they are
/// reported, not scored).
fn without_answers(cases: &[Case], dir: &Path) -> Vec<String> {
    cases
        .iter()
        .filter(|c| !dir.join(format!("{}.round1.json", c.id)).exists())
        .map(|c| c.id.clone())
        .collect()
}

// --- Tests -----------------------------------------------------------------------------------------

#[test]
fn every_case_is_well_formed() {
    let cases = load_cases();
    assert!(!cases.is_empty(), "tools/evalset/cases has no case");
    let mut ids: Vec<&str> = cases.iter().map(|c| c.id.as_str()).collect();
    ids.dedup();
    assert_eq!(ids.len(), cases.len(), "an id is used twice");
    for case in &cases {
        let found = problems(case);
        assert!(found.is_empty(), "case {}: {found:?}", case.id);
    }
}

/// The set has 30 to 100 cases, in German and English, and every kind of memo it is meant to
/// cover; removing the last case of a kind fails here.
#[test]
fn the_set_covers_every_kind_of_memo_it_should() {
    let cases = load_cases();
    assert!((30..=100).contains(&cases.len()), "{} cases", cases.len());
    for lang in ["en", "de"] {
        let n = cases.iter().filter(|c| c.lang == lang).count();
        assert!(n >= 10, "{n} cases in {lang}");
    }
    let groups: BTreeSet<&str> = cases.iter().map(|c| c.group.as_str()).collect();
    for group in [
        "relative-date",
        "weekday",
        "next-week",
        "midnight",
        "dst",
        "organised-later",
        "deadline",
        "event",
        "completion",
        "idea",
        "reminder",
        "repeat",
        "change",
        "project",
        "no-clock",
    ] {
        assert!(groups.contains(group), "no case in the group {group}");
    }
    let any = |f: &dyn Fn(&Case) -> bool| cases.iter().any(f);
    let kinds = |c: &Case, k: ChangeKind| c.expect.changes.iter().any(|ch| ch.kind == k);
    assert!(
        any(&|c| c.expect.tasks.iter().any(|t| t.repeat.is_some())),
        "a repeat with an end"
    );
    assert!(
        any(&|c| c.expect.questions.contains(&"series_end".to_string())),
        "a repeat without an end"
    );
    assert!(
        any(&|c| c.expect.questions.contains(&"series_cap".to_string())),
        "a repeat over the cap"
    );
    assert!(
        any(&|c| c.expect.questions.contains(&"change".to_string())),
        "an unclear change"
    );
    for kind in [
        ChangeKind::Done,
        ChangeKind::Reopen,
        ChangeKind::RescheduleTask,
        ChangeKind::RescheduleEvent,
    ] {
        assert!(any(&|c| kinds(c, kind)), "no change of kind {kind:?}");
    }
    assert!(
        any(&|c| c.expect.changes.iter().any(|ch| ch.matched.is_some())),
        "a clear match"
    );
    assert!(
        any(&|c| c.recorded.is_none()),
        "a memo without a recording time"
    );
    assert!(any(&|c| c.organised.is_some()), "a memo organised later");
    assert!(
        any(&|c| c
            .expect
            .tasks
            .iter()
            .any(|t| t.reminders.is_some_and(|n| n > 0))),
        "a remind me"
    );
    assert!(
        any(&|c| c
            .expect
            .tasks
            .iter()
            .any(|t| t.project.as_deref().is_some_and(|p| p != "Inbox"))),
        "a project"
    );
    assert!(any(&|c| c.expect.must_not.any_date), "an unsure date");
    assert!(
        any(&|c| c.expect.tasks.is_empty()
            && c.expect.events.is_empty()
            && c.expect.changes.is_empty()),
        "nothing to organise"
    );
}

#[test]
fn every_case_builds_the_requests_the_device_would_send() {
    for case in load_cases() {
        let bodies = requests(&case).unwrap_or_else(|e| panic!("case {}: {e}", case.id));
        let shapes: Vec<&str> = bodies.iter().map(|(name, _)| *name).collect();
        let want: &[&str] = if case.expect.changes.is_empty() {
            &["round1"]
        } else {
            &["round1", "follow_up"]
        };
        assert_eq!(shapes, want, "case {}", case.id);
        for (name, body) in &bodies {
            let value: serde_json::Value = serde_json::from_slice(body).expect("JSON");
            assert_eq!(value["store"], false, "{} {name}", case.id);
            assert_eq!(value["model"], P_ORG_MODEL);
        }
        let first: serde_json::Value = serde_json::from_slice(&bodies[0].1).expect("JSON");
        let user = first["input"][1]["content"].as_str().unwrap_or_default();
        assert!(user.ends_with(&case.transcript), "case {}", case.id);
        assert_eq!(
            user.starts_with("Recorded: unknown"),
            case.recorded.is_none(),
            "case {}",
            case.id
        );
    }
}

#[test]
fn a_follow_up_numbers_the_candidates_nearest_date_first() {
    let case = case_from(CHANGE_CASE);
    let bodies = requests(&case).expect("requests");
    let value: serde_json::Value = serde_json::from_slice(&bodies[1].1).expect("JSON");
    let user = value["input"][1]["content"].as_str().unwrap_or_default();
    assert!(
        user.contains("Open tasks:\n1. Pay the rent · Inbox · due 2026-10-23\n2. Call the dentist · Inbox · due 2026-10-30\n3. Buy milk · Inbox · no date"),
        "{user}"
    );
}

/// Writes the request bodies for the paid run: `-- --ignored write`.
#[test]
#[ignore = "writes target/evalset/requests/ for tools/evalset/run.py"]
fn write() {
    let dir = repo().join("target/evalset/requests");
    fs::create_dir_all(&dir).expect("create the directory");
    for old in fs::read_dir(&dir).expect("read the directory") {
        let path = old.expect("an entry").path();
        if path.extension().is_some_and(|e| e == "json") {
            fs::remove_file(path).expect("remove an old request");
        }
    }
    let mut count = 0;
    for case in load_cases() {
        for (name, body) in requests(&case).unwrap_or_else(|e| panic!("case {}: {e}", case.id)) {
            fs::write(dir.join(format!("{}.{name}.json", case.id)), body).expect("write a request");
            count += 1;
        }
    }
    println!("evalset: {count} requests in {}", dir.display());
}

// --- The prompt hash: stored answers go stale when a rule or a schema changes -----------

fn sha256(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 64];
        for (i, word) in block.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [
                t1.wrapping_add(t2),
                v[0],
                v[1],
                v[2],
                v[3].wrapping_add(t1),
                v[4],
                v[5],
                v[6],
            ];
        }
        for (slot, add) in h.iter_mut().zip(v) {
            *slot = slot.wrapping_add(add);
        }
    }
    h.iter().map(|word| format!("{word:08x}")).collect()
}

/// The rules (the developer message) and the schema (`text.format`) of each kind of request, which
/// every case of a kind shares, hashed in a fixed order.
fn prompt_hash() -> String {
    let mut kinds: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for case in load_cases() {
        for (name, body) in requests(&case).expect("requests") {
            let value: serde_json::Value = serde_json::from_slice(&body).expect("JSON");
            kinds.entry(name).or_default().insert(format!(
                "{}\n{}",
                value["input"][0]["content"].as_str().unwrap_or_default(),
                value["text"]
            ));
        }
    }
    let mut text = String::new();
    for (kind, variants) in &kinds {
        assert_eq!(
            variants.len(),
            1,
            "the {kind} request differs between cases"
        );
        text.push_str(&format!(
            "{kind}\n{}\n",
            variants.first().expect("one variant")
        ));
    }
    sha256(text.as_bytes())
}

#[test]
fn sha256_agrees_with_the_published_vectors() {
    assert_eq!(
        sha256(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
}

/// The stored answers answer the prompt they were recorded with: a changed rule or schema fails here
/// until the answers are re-recorded (consent per run) and `UPDATE_PROMPT_SHA=1` writes the new hash.
///
/// One exception: the agent has no key, so a change of the prompt may merge before
/// the user runs the paid re-record. Then `PROMPT.pending` holds the hash of the changed prompt, the
/// test passes and says so, and `UPDATE_PROMPT_SHA=1` (the last step of the re-record script) writes
/// `PROMPT.sha` and removes the marker. A pending file with any other hash fails.
#[test]
fn the_stored_answers_were_recorded_with_this_prompt() {
    if std::env::var_os("EVALSET_ANSWERS_DIR").is_some() {
        return;
    }
    let path = answers_dir().join("PROMPT.sha");
    let pending = answers_dir().join("PROMPT.pending");
    let now = prompt_hash();
    if std::env::var_os("UPDATE_PROMPT_SHA").is_some() {
        fs::write(&path, format!("{now}\n")).expect("write PROMPT.sha");
        let _ = fs::remove_file(&pending);
        return;
    }
    let recorded = fs::read_to_string(&path).unwrap_or_default();
    if recorded.trim() == now {
        assert!(
            !pending.exists(),
            "{} is left over: the answers match the prompt",
            pending.display()
        );
        return;
    }
    let waiting = fs::read_to_string(&pending).unwrap_or_default();
    assert_eq!(
        waiting.trim(),
        now,
        "the rules or schemas changed since the answers were recorded (or {} is missing): re-record \
         with tools/evalset/run.py, then UPDATE_PROMPT_SHA=1",
        path.display()
    );
    println!(
        "evalset: the stored answers were recorded with an older prompt: the re-record is pending"
    );
}

#[test]
fn stored_answers_are_scored_per_group() {
    let cases = load_cases();
    let scores = score_stored(&cases, &answers_dir()).unwrap_or_else(|e| panic!("{e}"));
    println!("{}", report(&scores));
    let missing = without_answers(&cases, &answers_dir());
    if !missing.is_empty() {
        println!(
            "evalset: {} cases without stored answers, not scored: {}",
            missing.len(),
            missing.join(", ")
        );
    }
    if std::env::var_os("EVALSET_ANSWERS_DIR").is_none() {
        let recorded: Vec<Case> = cases
            .into_iter()
            .filter(|c| !AWAITING_RECORDING.contains(&c.id.as_str()))
            .collect();
        go_criteria(&recorded, &scores);
    }
}

fn score_of(id: usize, group: &str, wrong: bool, invented: bool) -> Score {
    Score {
        id: format!("{id:03}"),
        group: group.to_string(),
        failures: if wrong { vec!["x".to_string()] } else { vec![] },
        invented,
    }
}

fn fake_cases(n: usize) -> Vec<Case> {
    (0..n).map(|_| case_from(TASK_CASE)).collect()
}

#[test]
fn the_go_criteria_pass_at_ninety_percent_with_no_wrong_date() {
    let mut scores: Vec<Score> = (0..10)
        .map(|i| score_of(i, "change", false, false))
        .collect();
    scores[3] = score_of(3, "change", true, false);
    go_criteria(&fake_cases(10), &scores);
}

#[test]
#[should_panic(expected = "date cases wrong")]
fn the_go_criteria_fail_on_one_wrong_date_case() {
    let mut scores: Vec<Score> = (0..20)
        .map(|i| score_of(i, "change", false, false))
        .collect();
    scores[0] = score_of(0, "dst", true, false);
    go_criteria(&fake_cases(20), &scores);
}

#[test]
#[should_panic(expected = "invented dates")]
fn the_go_criteria_fail_on_an_invented_date() {
    let mut scores: Vec<Score> = (0..20)
        .map(|i| score_of(i, "change", false, false))
        .collect();
    scores[0] = score_of(0, "idea", true, true);
    go_criteria(&fake_cases(20), &scores);
}

#[test]
#[should_panic(expected = "cases right in full")]
fn the_go_criteria_fail_below_ninety_percent() {
    let mut scores: Vec<Score> = (0..10)
        .map(|i| score_of(i, "change", false, false))
        .collect();
    scores[0] = score_of(0, "change", true, false);
    scores[1] = score_of(1, "change", true, false);
    go_criteria(&fake_cases(10), &scores);
}

#[test]
#[should_panic(expected = "without stored answers")]
fn the_go_criteria_fail_when_a_case_has_no_answer() {
    let scores: Vec<Score> = (0..9)
        .map(|i| score_of(i, "change", false, false))
        .collect();
    go_criteria(&fake_cases(10), &scores);
}

/// The groups of the date cases.
const DATE_GROUPS: [&str; 13] = [
    "relative-date",
    "midnight",
    "weekday",
    "next-week",
    "dst",
    "no-clock",
    "organised-later",
    "explicit-date",
    "time-no-day",
    "day-part",
    "weekend",
    "small-hours",
    "reminder-day",
];

/// No invented date, every date case right, at least 90 % of the cases right in
/// full; every case has an answer.
fn go_criteria(cases: &[Case], scores: &[Score]) {
    assert_eq!(scores.len(), cases.len(), "cases without stored answers");
    let invented: Vec<&str> = scores
        .iter()
        .filter(|s| s.invented)
        .map(|s| s.id.as_str())
        .collect();
    assert!(invented.is_empty(), "invented dates: {invented:?}");
    let wrong_dates: Vec<&str> = scores
        .iter()
        .filter(|s| !s.ok() && DATE_GROUPS.contains(&s.group.as_str()))
        .map(|s| s.id.as_str())
        .collect();
    assert!(wrong_dates.is_empty(), "date cases wrong: {wrong_dates:?}");
    let right = scores.iter().filter(|s| s.ok()).count();
    assert!(
        right * 10 >= scores.len() * 9,
        "{right} of {} cases right in full",
        scores.len()
    );
}

// --- The scorer itself, on cases and answers written here ---------------------------------------------

const TASK_CASE: &str = r#"{
  "id": "t1", "group": "relative-date", "lang": "en",
  "transcript": "Tomorrow at three I need to send the invoice.",
  "recorded": "2026-10-22 23:50", "zone": "Europe/Berlin",
  "projects": ["Haus"],
  "expect": {"tasks": [{"words": ["invoice"], "due": "2026-10-23", "time": "15:00", "origin": "relative", "project": "Inbox"}]}
}"#;

const CHANGE_CASE: &str = r#"{
  "id": "c1", "group": "change", "lang": "en",
  "transcript": "The dentist call is done.",
  "recorded": "2026-10-22 09:00", "zone": "Europe/Berlin",
  "existing": {"tasks": [
    {"title": "Buy milk", "project": null, "due": null, "time": null},
    {"title": "Call the dentist", "project": null, "due": "2026-10-30", "time": null},
    {"title": "Pay the rent", "project": null, "due": "2026-10-23", "time": null},
    {"title": "Old job", "project": null, "due": "2026-10-01", "time": null, "done": true}]},
  "expect": {"changes": [{"kind": "done", "phrase": "the dentist call", "new_date": null, "new_time": null, "match": 2}]}
}"#;

const IDEA_CASE: &str = r#"{
  "id": "i1", "group": "unsure-date", "lang": "en",
  "transcript": "I should do the taxes sometime soon.",
  "recorded": "2026-10-22 09:00", "zone": "Europe/Berlin",
  "expect": {"tasks": [{"words": ["tax"], "origin": "none"}], "must_not": {"any_date": true}}
}"#;

fn case_from(text: &str) -> Case {
    serde_json::from_str(text).expect("a case")
}

fn envelope(text: &str) -> Vec<u8> {
    serde_json::json!({
        "status": "completed",
        "output": [{"type": "message", "content": [{"type": "output_text", "text": text}]}]
    })
    .to_string()
    .into_bytes()
}

fn round1_with_tasks(tasks: serde_json::Value) -> Vec<u8> {
    envelope(
        &serde_json::json!({
            "language": "en", "title": "Memo", "summary": [], "tags": [], "people": [],
            "projects": [], "events": [], "tasks": tasks, "changes": []
        })
        .to_string(),
    )
}

fn invoice(date: Option<&str>, time: &str, origin: &str) -> serde_json::Value {
    serde_json::json!([{
        "title": "Send the invoice", "tags": [], "priority": 0, "due_date": date, "due_time": time,
        "date_origin": origin, "reminders": []
    }])
}

fn milk_task(date: Option<&str>, origin: &str) -> serde_json::Value {
    serde_json::json!([{
        "title": "Buy milk", "tags": [], "priority": 0, "due_date": date, "due_time": null,
        "date_origin": origin, "reminders": []
    }])
}

fn round1_with_change() -> Vec<u8> {
    envelope(
        &serde_json::json!({
            "language": "en", "title": "Memo", "summary": [], "tags": [], "people": [],
            "projects": [], "events": [], "tasks": [],
            "changes": [{"kind": "done", "phrase": "the dentist call", "date_origin": "none"}]
        })
        .to_string(),
    )
}

fn follow_up_with(clear: bool, matched: Option<i64>, possible: &[i64]) -> Vec<u8> {
    envelope(
        &serde_json::json!({"changes": [{
            "change": 0, "matches": matched.into_iter().collect::<Vec<_>>(), "clear": clear, "possible": possible, "question": null
        }]})
        .to_string(),
    )
}

const IMPLIED_CASE: &str = r#"{
  "id": "t2", "group": "mixed", "lang": "en",
  "transcript": "Tomorrow at nine I have the dentist, afterwards I have to buy milk.",
  "recorded": "2026-10-22 18:00", "zone": "Europe/Berlin",
  "projects": ["Haus"],
  "expect": {"tasks": [{"words": ["milk"], "due": null, "maybe_due": "2026-10-23", "time": null, "origin": "none"}]}
}"#;

#[test]
fn a_date_the_key_allows_as_implied_is_right_and_not_invented_but_another_is() {
    let case = case_from(IMPLIED_CASE);
    let milk = |due: Option<&str>, origin: &str| round1_with_tasks(milk_task(due, origin));
    for answer in [milk(None, "none"), milk(Some("2026-10-23"), "relative")] {
        let score = score_case(&case, &answer, None);
        assert!(score.ok(), "{:?}", score.failures);
        assert!(!score.invented);
    }
    let other = score_case(&case, &milk(Some("2026-10-25"), "relative"), None);
    assert!(!other.ok());
    assert!(
        other.invented,
        "a date other than the implied one is invented"
    );
}

#[test]
fn loose_tasks_find_the_key_by_its_words_and_let_the_answer_hold_more() {
    let case = case_from(
        &IMPLIED_CASE
            .replace("\"maybe_due\": \"2026-10-23\", ", "")
            .replace(
                "\"expect\": {",
                "\"expect\": {\"loose_tasks\": true, \"min_tasks\": 2, ",
            ),
    );
    let two = serde_json::json!([
        {"title": "Book a car wash", "tags": [], "priority": 0, "due_date": null, "due_time": null,
         "date_origin": "none", "reminders": []},
        {"title": "Buy milk", "tags": [], "priority": 0, "due_date": null, "due_time": null,
         "date_origin": "none", "reminders": []}
    ]);
    let score = score_case(&case, &round1_with_tasks(two), None);
    assert!(score.ok(), "{:?}", score.failures);
    let wrong = serde_json::json!([
        {"title": "Book a car wash", "tags": [], "priority": 0, "due_date": "2026-10-23", "due_time": null,
         "date_origin": "relative", "reminders": []},
        {"title": "Buy milk", "tags": [], "priority": 0, "due_date": null, "due_time": null,
         "date_origin": "none", "reminders": []}
    ]);
    let dated = score_case(&case, &round1_with_tasks(wrong), None);
    assert!(dated.ok(), "a long diary's extra task may carry a date");
    assert!(!dated.invented);
    let one = score_case(&case, &round1_with_tasks(milk_task(None, "none")), None);
    assert!(!one.ok(), "min_tasks 2 wants two tasks");
    let missing = score_case(&case, &round1_with_tasks(serde_json::json!([])), None);
    assert!(!missing.ok());
}

#[test]
fn a_right_answer_scores_right_in_full() {
    let case = case_from(TASK_CASE);
    let score = score_case(
        &case,
        &round1_with_tasks(invoice(Some("2026-10-23"), "15:00", "relative")),
        None,
    );
    assert!(score.ok(), "{:?}", score.failures);
    assert!(!score.invented);
}

#[test]
fn a_wrong_date_fails_the_case_but_is_not_an_invented_one() {
    let case = case_from(TASK_CASE);
    let sunday = round1_with_tasks(invoice(Some("2026-10-25"), "15:00", "relative"));
    let score = score_case(&case, &sunday, None);
    assert!(!score.ok());
    assert!(score.failures[0].contains("due"), "{:?}", score.failures);
    assert!(
        !score.invented,
        "a date was expected, so it is wrong, not invented"
    );
}

#[test]
fn a_date_where_the_key_expects_none_is_invented() {
    let case = case_from(IDEA_CASE);
    let dated = round1_with_tasks(serde_json::json!([{
        "title": "Do the taxes", "tags": [], "priority": 0, "due_date": "2026-10-31", "date_origin": "relative", "reminders": []
    }]));
    let score = score_case(&case, &dated, None);
    assert!(!score.ok() && score.invented, "{:?}", score.failures);
    let undated = round1_with_tasks(serde_json::json!([{
        "title": "Do the taxes", "tags": [], "priority": 0, "date_phrase": "sometime soon", "date_origin": "none", "reminders": []
    }]));
    assert!(score_case(&case, &undated, None).ok());
    let none = score_case(&case, &round1_with_tasks(serde_json::json!([])), None);
    assert_eq!(none.failures, ["task count: got 0, want 1"]);
}

#[test]
fn the_origin_and_the_title_words_are_compared_too() {
    let case = case_from(TASK_CASE);
    let explicit = round1_with_tasks(invoice(Some("2026-10-23"), "15:00", "explicit"));
    let score = score_case(&case, &explicit, None);
    assert_eq!(score.failures.len(), 1, "{:?}", score.failures);
    assert!(
        score.failures[0].starts_with("task 0 origin"),
        "{:?}",
        score.failures
    );
    let mut other = invoice(Some("2026-10-23"), "15:00", "relative");
    other[0]["title"] = "Pay the rent".into();
    let score = score_case(&case, &round1_with_tasks(other), None);
    assert_eq!(score.failures.len(), 1, "{:?}", score.failures);
    assert!(score.failures[0].contains("lacks"), "{:?}", score.failures);
}

#[test]
fn a_date_the_key_does_not_expect_is_invented_even_when_nothing_else_is_said() {
    let mut case = case_from(TASK_CASE);
    case.expect.tasks[0].due = None;
    case.expect.tasks[0].time = None;
    case.expect.tasks[0].origin = DateOrigin::Unknown;
    let dated = round1_with_tasks(invoice(Some("2026-10-23"), "15:00", "relative"));
    let score = score_case(&case, &dated, None);
    assert!(score.invented && !score.ok());
    let extra = round1_with_tasks(serde_json::json!([
        invoice(None, "", "none")[0].clone(),
        invoice(Some("2026-10-23"), "15:00", "relative")[0].clone()
    ]));
    let mut one = case_from(TASK_CASE);
    one.expect.tasks[0].due = None;
    one.expect.tasks[0].time = None;
    one.expect.tasks[0].origin = DateOrigin::Unknown;
    assert!(
        score_case(&one, &extra, None).invented,
        "a second, dated task is invented"
    );
}

#[test]
fn an_event_start_or_a_new_date_the_key_does_not_expect_is_invented() {
    let mut event_case = case_from(TASK_CASE);
    event_case.expect.tasks.clear();
    event_case.expect.events = vec![ExpEvent {
        words: vec!["lunch".into()],
        start: None,
        time: None,
        origin: DateOrigin::Unknown,
        end: None,
        remind: None,
    }];
    let dated = envelope(
        &serde_json::json!({
            "language": "en", "title": "Memo", "summary": [], "tags": [], "people": [], "projects": [],
            "events": [{"title": "Lunch", "start_date": "2026-10-23", "people": [],
                        "date_origin": "explicit", "reminders": []}],
            "tasks": [], "changes": []
        })
        .to_string(),
    );
    assert!(score_case(&event_case, &dated, None).invented);

    let mut change_case = case_from(CHANGE_CASE);
    change_case.expect.changes[0].kind = ChangeKind::RescheduleTask;
    let moved = envelope(
        &serde_json::json!({
            "language": "en", "title": "Memo", "summary": [], "tags": [], "people": [], "projects": [],
            "events": [], "tasks": [],
            "changes": [{"kind": "reschedule_task", "phrase": "the dentist call",
                         "new_date": "2026-10-30", "date_origin": "explicit"}]
        })
        .to_string(),
    );
    let score = score_case(
        &change_case,
        &moved,
        Some(&follow_up_with(true, Some(2), &[2])),
    );
    assert!(score.invented, "{:?}", score.failures);
}

#[test]
fn any_date_anywhere_breaks_a_case_that_must_hold_none() {
    let case = case_from(IDEA_CASE);
    let reminded = round1_with_tasks(serde_json::json!([{
        "title": "Do the taxes", "tags": [], "priority": 0, "date_origin": "none",
        "reminders": [{"at_date": "2026-10-30", "at_time": "09:00"}]
    }]));
    let score = score_case(&case, &reminded, None);
    assert!(score.invented, "{:?}", score.failures);
    assert!(score
        .failures
        .iter()
        .any(|f| f.contains("must not hold any date")));
}

#[test]
fn words_that_must_not_appear_in_a_title_fail_the_case() {
    let mut case = case_from(TASK_CASE);
    case.expect.must_not.words = vec!["Invoice".into()];
    let right = round1_with_tasks(invoice(Some("2026-10-23"), "15:00", "relative"));
    let score = score_case(&case, &right, None);
    assert_eq!(score.failures, ["must not appear: \"Invoice\" in a title"]);
}

#[test]
fn the_check_of_the_device_runs_before_the_comparison() {
    let case = case_from(TASK_CASE);
    let impossible = round1_with_tasks(invoice(Some("2026-02-30"), "15:00", "explicit"));
    let score = score_case(&case, &impossible, None);
    assert!(!score.ok());
    assert!(!score.invented, "check dropped the impossible date");
}

#[test]
fn an_answer_that_is_not_one_fails_with_its_class() {
    let case = case_from(TASK_CASE);
    let incomplete = br#"{"status":"incomplete","output":[]}"#;
    let score = score_case(&case, incomplete, None);
    assert_eq!(score.failures, ["round 1 is transient, not an answer"]);
}

#[test]
fn a_clear_match_is_scored_by_its_position_in_the_candidate_list() {
    let case = case_from(CHANGE_CASE);
    let right = score_case(
        &case,
        &round1_with_change(),
        Some(&follow_up_with(true, Some(2), &[2])),
    );
    assert!(right.ok(), "{:?}", right.failures);
    let wrong = score_case(
        &case,
        &round1_with_change(),
        Some(&follow_up_with(true, Some(1), &[1])),
    );
    assert_eq!(
        wrong.failures,
        ["change 0 match: got Match(1), want Match(2)"]
    );
    let beyond = score_case(
        &case,
        &round1_with_change(),
        Some(&follow_up_with(true, Some(4), &[4])),
    );
    assert_eq!(
        beyond.failures,
        ["change 0 match: got NotFound, want Match(2)"],
        "a position past the list is no match"
    );
    let unsure = score_case(
        &case,
        &round1_with_change(),
        Some(&follow_up_with(false, None, &[1, 2])),
    );
    assert_eq!(
        unsure.failures,
        [
            "change 0 match: got Question, want Match(2)",
            "questions: got [\"change\"], want []"
        ]
    );
    let missing = score_case(&case, &round1_with_change(), None);
    assert_eq!(missing.failures, ["the follow-up answer is missing"]);
}

#[test]
fn a_match_that_the_answer_does_not_call_clear_is_no_match() {
    let case = case_from(CHANGE_CASE);
    let hedged = follow_up_with(false, Some(2), &[2]);
    let score = score_case(&case, &round1_with_change(), Some(&hedged));
    assert_eq!(
        score.failures,
        ["change 0 match: got NotFound, want Match(2)"]
    );
}

#[test]
fn an_unclear_change_is_a_question_in_the_key() {
    let mut case = case_from(CHANGE_CASE);
    case.expect.changes[0].matched = None;
    case.expect.changes[0].question = true;
    case.expect.questions = vec!["change".into()];
    let score = score_case(
        &case,
        &round1_with_change(),
        Some(&follow_up_with(false, None, &[1, 2])),
    );
    assert!(score.ok(), "{:?}", score.failures);
    case.expect.questions.clear();
    let score = score_case(
        &case,
        &round1_with_change(),
        Some(&follow_up_with(false, None, &[1, 2])),
    );
    assert!(!score.ok(), "a question nobody expected");
}

#[test]
fn the_report_counts_per_group_and_lists_the_failures() {
    let task = case_from(TASK_CASE);
    let idea = case_from(IDEA_CASE);
    let scores = vec![
        score_case(
            &task,
            &round1_with_tasks(invoice(Some("2026-10-23"), "15:00", "relative")),
            None,
        ),
        score_case(
            &task,
            &round1_with_tasks(invoice(Some("2026-10-25"), "15:00", "relative")),
            None,
        ),
        score_case(&idea, &round1_with_tasks(serde_json::json!([])), None),
    ];
    let text = report(&scores);
    assert!(text.contains("relative-date            1/2"), "{text}");
    assert!(text.contains("unsure-date              0/1"), "{text}");
    assert!(text.contains("right in full: 1/3 (33 %)"), "{text}");
    assert!(text.contains("invented date: none"), "{text}");
    assert!(text.contains("t1 [relative-date]"), "{text}");
    assert_eq!(report(&[]), "evalset: 0 cases with stored answers");
}

#[test]
fn no_stored_answers_is_zero_cases_and_a_stray_answer_file_is_an_error() {
    let cases = load_cases();
    let nowhere = PathBuf::from("/nonexistent/evalset");
    assert!(score_stored(&cases, &nowhere)
        .expect("no directory is no cases")
        .is_empty());
    let dir = std::env::temp_dir().join(format!("evalset-test-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("a scratch directory");
    fs::write(dir.join("zzz.round1.json"), "{}").expect("write");
    let result = score_stored(&cases, &dir);
    fs::remove_dir_all(&dir).expect("clean up");
    assert_eq!(
        result.err().as_deref(),
        Some("zzz.round1.json: no case has this id")
    );
}

// --- The newer cases: the key agrees with the device's own rules --------------------------
//
// Each answer below is what a model says when it follows the rules; it is scored through the real
// `classify`, `check` and (for a duplicate) `commit::build`. A key that these answers do not satisfy is a
// wrong key, found without spending a credit. They are not recorded answers: the paid run records those.

fn round1(
    tasks: serde_json::Value,
    events: serde_json::Value,
    changes: serde_json::Value,
) -> Vec<u8> {
    envelope(
        &serde_json::json!({
            "language": "en", "title": "Memo", "summary": [], "tags": [], "people": [],
            "projects": [], "events": events, "tasks": tasks, "changes": changes
        })
        .to_string(),
    )
}

fn say_task(title: &str, extra: serde_json::Value) -> serde_json::Value {
    let mut task = serde_json::json!({
        "title": title, "description": null, "project": null, "tags": [], "priority": 0,
        "due_date": null, "due_time": null, "day_part": null, "weekend": false,
        "date_phrase": null, "date_origin": "none", "reminders": [], "repeat": null
    });
    merge(&mut task, extra);
    task
}

fn say_event(title: &str, extra: serde_json::Value) -> serde_json::Value {
    let mut event = serde_json::json!({
        "title": title, "start_date": null, "start_time": null, "day_part": null, "weekend": false,
        "end_date": null, "end_time": null, "length_minutes": null, "place": null, "people": [],
        "notes": null, "date_phrase": null, "date_origin": "none", "reminders": []
    });
    merge(&mut event, extra);
    event
}

fn say_reminder(extra: serde_json::Value) -> serde_json::Value {
    let mut reminder = serde_json::json!({
        "at_date": null, "at_time": null, "day_part": null, "weekend": false,
        "before_minutes": null, "phrase": null, "question": null
    });
    merge(&mut reminder, extra);
    reminder
}

fn say_change(kind: &str, phrase: &str, all: bool) -> serde_json::Value {
    serde_json::json!([{
        "kind": kind, "phrase": phrase, "all": all, "new_date": null, "new_time": null,
        "day_part": null, "weekend": false, "date_origin": "none"
    }])
}

fn merge(into: &mut serde_json::Value, from: serde_json::Value) {
    if let (Some(into), serde_json::Value::Object(from)) = (into.as_object_mut(), from) {
        into.extend(from);
    }
}

fn reply(matches: &[i64], clear: bool, possible: &[i64], question: Option<&str>) -> Vec<u8> {
    envelope(
        &serde_json::json!({"changes": [{
            "change": 0, "matches": matches, "clear": clear, "possible": possible, "question": question
        }]})
        .to_string(),
    )
}

/// The answers of a model that follows the rules, per new case.
fn ideal(id: &str) -> (Vec<u8>, Option<Vec<u8>>) {
    use serde_json::json;
    let none = json!([]);
    let tasks = |t: serde_json::Value| round1(json!([t]), none.clone(), none.clone());
    let events = |e: serde_json::Value| round1(none.clone(), json!([e]), none.clone());
    let change =
        |kind, phrase, all| round1(none.clone(), none.clone(), say_change(kind, phrase, all));
    let timed = |title: &str, time: &str, phrase: &str| {
        json!({"due_time": time, "date_phrase": phrase, "date_origin": "relative"})
            .to_string()
            .parse::<serde_json::Value>()
            .map(|extra| say_task(title, extra))
            .expect("json")
    };
    let milk = |when: serde_json::Value| tasks(say_task("Buy milk", when));
    match id {
        "047" => (
            tasks(timed("Wäsche aus der Maschine holen", "17:00", "um 17 Uhr")),
            None,
        ),
        "048" | "049" => (tasks(timed("Müll rausbringen", "17:00", "um 17 Uhr")), None),
        "050" => (
            events(say_event(
                "Call with Tom",
                json!({"start_time": "16:30", "date_phrase": "at half past four", "date_origin": "relative"}),
            )),
            None,
        ),
        "051" => (
            tasks(say_task(
                "Take the pills",
                json!({"reminders": [say_reminder(json!({"at_time": "08:00", "phrase": "at eight"}))]}),
            )),
            None,
        ),
        "052" => (
            tasks(say_task(
                "Call Lena",
                json!({
                    "due_date": "2026-10-23", "date_phrase": "tomorrow", "date_origin": "relative",
                    "reminders": [say_reminder(json!({"at_date": "2026-10-23", "phrase": "tomorrow"}))]
                }),
            )),
            None,
        ),
        "053" => (
            events(say_event(
                "Mittagessen mit Jan",
                json!({"start_date": "2026-10-24", "day_part": "midday", "date_phrase": "am Samstag, gegen Mittag", "date_origin": "relative"}),
            )),
            None,
        ),
        "054" => (
            events(say_event(
                "Meet Nora",
                json!({"weekend": true, "date_phrase": "at the weekend", "date_origin": "relative"}),
            )),
            None,
        ),
        "055" => (
            events(say_event(
                "Cinema with Eva",
                json!({"start_date": "2026-10-23", "day_part": "evening", "date_phrase": "tomorrow evening", "date_origin": "relative"}),
            )),
            None,
        ),
        "056" => (
            tasks(say_task(
                "Pakete zur Post bringen",
                json!({"due_date": "2026-10-23", "day_part": "morning", "date_phrase": "morgen früh", "date_origin": "relative"}),
            )),
            None,
        ),
        "057" | "058" => (
            tasks(say_task(
                "Clear out the garage",
                json!({"weekend": true, "date_phrase": "this weekend", "date_origin": "relative"}),
            )),
            None,
        ),
        "059" => (
            change("delete", "der heutige Klettertermin", false),
            Some(reply(&[1], true, &[1], None)),
        ),
        "060" => (
            change("delete", "the tax return task", false),
            Some(reply(&[2], true, &[2], None)),
        ),
        "061" => (
            change("delete", "the dentist appointment", false),
            Some(reply(
                &[],
                false,
                &[1, 2],
                Some("Which dentist appointment?"),
            )),
        ),
        "062" => (
            change("delete", "the piano lesson", false),
            Some(reply(&[], false, &[], None)),
        ),
        "063" => (
            change("delete", "die Klettertermine heute", true),
            Some(reply(&[1, 2], true, &[1, 2], None)),
        ),
        "064" => (
            change("done", "the milk", false),
            Some(reply(&[], false, &[2, 3], Some("Which one is done?"))),
        ),
        "065" => (
            change("done", "the milk tasks", true),
            Some(reply(&[2, 3], true, &[2, 3], None)),
        ),
        "066" => (
            change("done", "beide Zahnarzt-Aufgaben", true),
            Some(reply(&[1, 2], true, &[1, 2], None)),
        ),
        "067" | "068" | "070" => (milk(json!({})), None),
        "069" => (
            events(say_event(
                "Zahnarzttermin",
                json!({"start_date": "2026-10-23", "start_time": "09:00", "date_phrase": "am Freitag um neun Uhr", "date_origin": "relative"}),
            )),
            None,
        ),
        "071" => (tasks_with_a_reminder(true), None),
        "072" | "073" | "074" | "075" | "076" | "077" | "078" | "079" | "080" | "081" | "082"
        | "083" | "084" | "085" | "086" => (new_case_answer(id), None),
        "087" => (ten_tasks(), None),
        "088" => (new_sub_project(), None),
        "089" | "090" => (answer_from_key(id), None),
        other => panic!("no ideal answer for case {other}"),
    }
}

/// Cases 089 and 090: one plain, undated task for each key, in order, as a model
/// that follows the rules answers a long memo whose limits have grown.
fn answer_from_key(id: &str) -> Vec<u8> {
    use serde_json::json;
    let case = new_case(id);
    let mut tasks: Vec<_> = case
        .expect
        .tasks
        .iter()
        .map(|t| say_task(&format!("Do the {}", t.words.join(" ")), json!({})))
        .collect();
    while tasks.len() < case.expect.min_tasks {
        tasks.push(say_task(
            &format!("Do extra thing {}", tasks.len()),
            json!({}),
        ));
    }
    let bullets: Vec<_> = (0..case.expect.min_summary)
        .map(|n| format!("Point {n} of the week."))
        .collect();
    envelope(
        &json!({
            "language": "en", "title": "Memo", "summary": bullets, "tags": [], "people": [],
            "projects": [], "events": [], "tasks": tasks, "changes": []
        })
        .to_string(),
    )
}

/// The two long cases are long enough for the limits to have grown to their
/// most, and hold more tasks than the short limit allows, so the old limit fails them.
#[test]
fn the_long_cases_need_the_long_limits() {
    use nota_core::params::{P_ITEMS_LONG, P_ITEMS_MAX, P_SUMMARY_LONG};
    for id in ["089", "090"] {
        let case = new_case(id);
        let limits = Limits::of(case.transcript.len());
        assert_eq!(
            limits.items,
            P_ITEMS_LONG,
            "case {id}: {} B",
            case.transcript.len()
        );
        let kept = case.expect.tasks.len().max(case.expect.min_tasks);
        assert!(kept > P_ITEMS_MAX, "case {id}");
        assert!(kept <= limits.items, "case {id}");
        assert!(scored(id, answer_from_key(id), None).ok(), "case {id}");
    }
    assert_eq!(
        Limits::of(new_case("089").transcript.len()).summary,
        P_SUMMARY_LONG
    );
}

/// Case 088: the task of a project that is new under `Work`, written `Work › Gamma`.
fn new_sub_project() -> Vec<u8> {
    use serde_json::json;
    let task = say_task(
        "Draft the kickoff agenda",
        json!({"project": "Work › Gamma"}),
    );
    round1(json!([task]), json!([]), json!([]))
}

/// The sub-project is scored with its parent; the same task in a top-level `Gamma` fails.
#[test]
fn a_new_project_written_without_its_parent_fails_case_088() {
    use serde_json::json;
    let case = new_case("088");
    assert_eq!(case.expect.tasks[0].parent.as_deref(), Some("Work"));
    assert!(scored("088", new_sub_project(), None).ok());
    let task = say_task("Draft the kickoff agenda", json!({"project": "Gamma"}));
    let flat = scored("088", round1(json!([task]), json!([]), json!([])), None);
    assert!(
        flat.failures.iter().any(|f| f.contains("parent project")),
        "{:?}",
        flat.failures
    );
}

/// Case 087: ten tasks, an answer longer than the old 500 output tokens.
fn ten_tasks() -> Vec<u8> {
    use serde_json::json;
    let plain = |title: &str| say_task(title, json!({}));
    let invoice = say_task(
        "Send the invoice to the garden designer",
        json!({"due_date": "2026-11-06", "date_phrase": "by Friday", "date_origin": "relative"}),
    );
    let tasks = vec![
        plain("Call the plumber about the dripping tap"),
        plain("Order a new printer cartridge"),
        plain("Book the car for its inspection"),
        invoice,
        plain("Water the plants on the balcony"),
        plain("Buy a birthday present for my sister"),
        plain("Renew the library card"),
        plain("Clean out the garage shelf"),
        plain("Write the thank-you note to the neighbours"),
        plain("Back up the photos from the phone"),
    ];
    round1(json!(tasks), json!([]), json!([]))
}

/// Case 071: four items, one an explicit "remind me" among tasks; `with_reminder`
/// false is the answer that leaves that item out.
fn tasks_with_a_reminder(with_reminder: bool) -> Vec<u8> {
    use serde_json::json;
    let dated = |title: &str, extra: serde_json::Value| {
        let mut task = say_task(
            title,
            json!({"due_date": "2026-11-04", "date_phrase": "morgen", "date_origin": "relative"}),
        );
        merge(&mut task, extra);
        task
    };
    let reminder = say_reminder(json!({"at_date": "2026-11-04", "phrase": "morgen früh"}));
    let mut tasks = vec![dated("Steuerunterlagen sortieren", json!({}))];
    if with_reminder {
        tasks.push(dated(
            "Duschen mit dem neuen Shampoo",
            json!({"reminders": [reminder]}),
        ));
    }
    tasks.push(say_task(
        "Frau Weber wegen der Unterlagen antworten",
        json!({}),
    ));
    tasks.push(say_task("Werkzeugkiste in den Keller bringen", json!({})));
    round1(json!(tasks), json!([]), json!([]))
}

/// The answers of a model that follows the newer prompt's rules for cases 072 to 086, with the
/// dates the model resolves against `Recorded:` (so a small-hours "tomorrow" is the *next* calendar day;
/// the device moves it back).
fn new_case_answer(id: &str) -> Vec<u8> {
    use serde_json::json;
    let word = |title: &str, date: &str, phrase: &str, origin: &str, extra: serde_json::Value| {
        let mut task = say_task(
            title,
            json!({"due_date": date, "date_phrase": phrase, "date_origin": origin}),
        );
        merge(&mut task, extra);
        task
    };
    let one = |task: serde_json::Value| round1(json!([task]), json!([]), json!([]));
    let at = |date: &str, time: Option<&str>, phrase: &str| {
        say_reminder(json!({"at_date": date, "at_time": time, "phrase": phrase}))
    };
    match id {
        "072" => one(word(
            "Renew my library card",
            "2026-11-05",
            "tomorrow",
            "tomorrow",
            json!({}),
        )),
        "073" => one(word(
            "Rasenmäher zur Reparatur bringen",
            "2026-11-05",
            "morgen",
            "tomorrow",
            json!({}),
        )),
        "074" => one(word(
            "Call the plumber",
            "2026-11-05",
            "tomorrow",
            "tomorrow",
            json!({"reminders": [at("2026-11-05", Some("08:30"), "tomorrow at 8:30")]}),
        )),
        "075" => one(say_task(
            "Heizung entlüften",
            json!({
                "date_phrase": "morgen", "date_origin": "tomorrow",
                "reminders": [at("2026-11-05", Some("08:30"), "morgen um halb neun")]
            }),
        )),
        "076" => one(word(
            "Take the bottles to the recycling point",
            "2026-11-05",
            "tomorrow morning",
            "tomorrow",
            json!({"day_part": "morning"}),
        )),
        "077" => one(word(
            "Schlüssel zur Hausverwaltung bringen",
            "2026-11-05",
            "morgen um halb acht",
            "tomorrow",
            json!({"due_time": "07:30"}),
        )),
        "078" => one(word(
            "Book the car service",
            "2026-11-05",
            "tomorrow",
            "tomorrow",
            json!({}),
        )),
        "079" => one(word(
            "Zeitung abbestellen",
            "2026-11-04",
            "heute Morgen",
            "relative",
            json!({"day_part": "morning"}),
        )),
        "080" => round1(
            json!([
                word(
                    "Paket abholen",
                    "2026-11-04",
                    "heute Morgen",
                    "relative",
                    json!({"day_part": "morning"})
                ),
                word(
                    "Müllsäcke besorgen",
                    "2026-11-05",
                    "morgen",
                    "tomorrow",
                    json!({})
                )
            ]),
            json!([]),
            json!([]),
        ),
        "081" => one(word(
            "Hand in the form at the town hall",
            "2026-11-06",
            "the day after tomorrow",
            "day_after_tomorrow",
            json!({}),
        )),
        "082" => round1(
            json!([]),
            json!([say_event(
                "Meeting with the landlord",
                json!({
                    "start_date": "2026-11-05", "start_time": "10:00",
                    "date_phrase": "tomorrow at ten", "date_origin": "tomorrow"
                }),
            )]),
            json!([]),
        ),
        "083" => one(say_task(
            "Buy batteries",
            json!({"reminders": [at("2026-11-04", None, "tomorrow")]}),
        )),
        "084" => one(say_task(
            "Die Bank anrufen",
            json!({"reminders": [at("2026-11-06", Some("15:00"), "am Freitag um 15 Uhr")]}),
        )),
        "085" => one(word(
            "Send the report",
            "2026-11-06",
            "by Friday",
            "relative",
            json!({"reminders": [at("2026-11-04", Some("09:00"), "on Wednesday at nine")]}),
        )),
        "086" => round1(
            json!([
                word(
                    "Tomaten gießen",
                    "2026-11-05",
                    "morgen",
                    "tomorrow",
                    json!({"reminders": [at("2026-11-05", None, "morgen früh")]})
                ),
                word(
                    "Garage aufräumen",
                    "2026-11-05",
                    "morgen",
                    "tomorrow",
                    json!({})
                ),
                say_task("Herrn Brandt die Rechnung schicken", json!({})),
                say_task("Fahrradreifen flicken", json!({}))
            ]),
            json!([]),
            json!([]),
        ),
        other => panic!("no ideal answer for case {other}"),
    }
}

fn new_case_ids() -> Vec<String> {
    (47..=90).map(|n| format!("{n:03}")).collect()
}

/// The shape of case 071 is a case of the set, and a result that leaves the "remind me" item out fails it.
#[test]
fn a_result_that_drops_the_remind_me_item_fails_case_071() {
    let case = new_case("071");
    assert_eq!(case.lang, "de");
    assert_eq!(case.expect.tasks.len(), 4);
    assert!(scored("071", tasks_with_a_reminder(true), None).ok());
    let dropped = scored("071", tasks_with_a_reminder(false), None);
    assert!(!dropped.ok());
    assert!(
        dropped.failures.iter().any(|f| f.contains("task count")),
        "{:?}",
        dropped.failures
    );
}

/// The small-hours keys pin the word and the moved day. An answer that says
/// `relative` for "tomorrow" is not moved by the device (only the words are), so it fails case 072; the same
/// answer as the word passes; at 06:10 (case 078) the word is not moved.
#[test]
fn the_small_hours_keys_want_the_word_and_the_day_that_has_just_begun() {
    use serde_json::json;
    let said = |origin: &str| {
        round1(
            json!([say_task(
                "Renew my library card",
                json!({"due_date": "2026-11-05", "date_phrase": "tomorrow", "date_origin": origin})
            )]),
            json!([]),
            json!([]),
        )
    };
    assert!(scored("072", said("tomorrow"), None).ok());
    let plain = scored("072", said("relative"), None);
    assert!(!plain.ok());
    assert!(
        plain.failures.iter().any(|f| f.starts_with("task 0 due")),
        "{:?}",
        plain.failures
    );
    assert!(
        plain
            .failures
            .iter()
            .any(|f| f.starts_with("task 0 origin")),
        "{:?}",
        plain.failures
    );
    // 06:10 is outside the window: the word stays on the day the model resolved.
    let (late, _) = ideal("078");
    assert!(scored("078", late, None).ok());
    let moved = scored("072", ideal("078").0, None);
    assert!(!moved.ok(), "a day-time answer is not a small-hours answer");
}

/// A key of `relative` accepts the two words (so the keys of the cases recorded before the newer prompt survive it); a key of the word does not accept `relative`.
#[test]
fn a_relative_key_accepts_the_words_and_a_word_key_wants_the_word() {
    let mut run = Run {
        failures: Vec::new(),
        invented: false,
    };
    for got in [
        DateOrigin::Relative,
        DateOrigin::Tomorrow,
        DateOrigin::DayAfterTomorrow,
    ] {
        origin_is(&mut run, "t", got, DateOrigin::Relative);
    }
    origin_is(&mut run, "t", DateOrigin::Tomorrow, DateOrigin::Tomorrow);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    origin_is(&mut run, "t", DateOrigin::Relative, DateOrigin::Tomorrow);
    origin_is(&mut run, "t", DateOrigin::Unknown, DateOrigin::Relative);
    origin_is(
        &mut run,
        "t",
        DateOrigin::Tomorrow,
        DateOrigin::DayAfterTomorrow,
    );
    assert_eq!(run.failures.len(), 3, "{:?}", run.failures);
}

/// The cases whose answer is not recorded yet; the go criteria skip them. The paid run of 2026-11-13
/// recorded 087 and 088; a new case is listed here until the next paid run.
const AWAITING_RECORDING: [&str; 0] = [];

#[test]
fn only_the_listed_cases_await_their_recording() {
    if std::env::var_os("EVALSET_ANSWERS_DIR").is_some() {
        return;
    }
    let dir = answers_dir();
    let missing = without_answers(&load_cases(), &dir);
    let listed: Vec<String> = AWAITING_RECORDING.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        missing, listed,
        "a case without an answer must be listed here"
    );
}

#[test]
fn the_keys_of_the_new_cases_agree_with_the_rules_of_the_device() {
    let cases = load_cases();
    for id in new_case_ids() {
        let case = cases.iter().find(|c| c.id == id).expect("a new case");
        let (round1, follow_up) = ideal(&id);
        let score = score_case(case, &round1, follow_up.as_deref());
        assert!(score.ok(), "case {id}: {:?}", score.failures);
        assert!(!score.invented, "case {id}");
    }
}

fn new_case(id: &str) -> Case {
    load_cases()
        .into_iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("case {id}"))
}

fn scored(id: &str, round1: Vec<u8>, follow_up: Option<Vec<u8>>) -> Score {
    score_case(&new_case(id), &round1, follow_up.as_deref())
}

#[test]
fn several_clear_matches_apply_only_for_a_change_marked_all_and_one_item_twice() {
    let (round1_all, _) = ideal("065");
    let (round1_one, _) = ideal("064");
    // 065: "all", and the two milk tasks are one item twice.
    assert!(scored(
        "065",
        round1_all.clone(),
        Some(reply(&[2, 3], true, &[2, 3], None))
    )
    .ok());
    // Two numbers for a memo that did not say all (064): the device asks, which is what its key wants.
    let asked = scored("064", round1_one, Some(reply(&[2, 3], true, &[2, 3], None)));
    assert!(asked.ok(), "{:?}", asked.failures);
    // Two numbers that are not one item twice, for a memo that did say all: the device asks.
    let one_of_three = scored(
        "065",
        round1_all.clone(),
        Some(reply(&[1, 2], true, &[1, 2], None)),
    );
    assert_eq!(
        one_of_three.failures,
        [
            "change 0 match: got Question, want Several([2, 3])",
            "questions: got [\"change\"], want []"
        ],
        "a dated task and a milk are not one item twice"
    );
    // One number where the key wants both.
    let single = scored("065", round1_all, Some(reply(&[2], true, &[2], None)));
    assert_eq!(
        single.failures,
        ["change 0 match: got Match(2), want Several([2, 3])"]
    );
    // A position past the list is no match at all.
    let beyond = scored(
        "065",
        ideal("065").0,
        Some(reply(&[2, 9], true, &[2], None)),
    );
    assert_eq!(
        beyond.failures,
        ["change 0 match: got NotFound, want Several([2, 3])"]
    );
}

#[test]
fn a_memo_that_says_both_over_two_different_items_is_still_a_question() {
    let (round1, follow_up) = ideal("066");
    let right = scored("066", round1.clone(), follow_up);
    assert!(right.ok(), "{:?}", right.failures);
    let mut key = new_case("066");
    key.expect.changes[0].question = false;
    key.expect.changes[0].matches = vec![1, 2];
    key.expect.questions.clear();
    let wrong = score_case(&key, &round1, Some(&reply(&[1, 2], true, &[1, 2], None)));
    assert_eq!(
        wrong.failures,
        [
            "change 0 match: got Question, want Several([1, 2])",
            "questions: got [\"change\"], want []"
        ]
    );
}

#[test]
fn the_all_flag_of_the_answer_is_compared_and_reaches_the_follow_up() {
    let silent = scored(
        "065",
        ideal("064").0,
        Some(reply(&[2, 3], true, &[2, 3], None)),
    );
    assert!(
        silent
            .failures
            .iter()
            .any(|f| f == "change 0 all: got false, want true"),
        "{:?}",
        silent.failures
    );
    let bodies = requests(&new_case("065")).expect("requests");
    let value: serde_json::Value = serde_json::from_slice(&bodies[1].1).expect("JSON");
    let user = value["input"][1]["content"].as_str().unwrap_or_default();
    assert!(user.contains("· all"), "{user}");
    let bodies = requests(&new_case("064")).expect("requests");
    let value: serde_json::Value = serde_json::from_slice(&bodies[1].1).expect("JSON");
    let user = value["input"][1]["content"].as_str().unwrap_or_default();
    assert!(!user.contains("· all"), "{user}");
}

#[test]
fn a_delete_looks_in_open_tasks_and_events_together_nearest_first() {
    let bodies = requests(&new_case("060")).expect("requests");
    let value: serde_json::Value = serde_json::from_slice(&bodies[1].1).expect("JSON");
    let user = value["input"][1]["content"].as_str().unwrap_or_default();
    let team = user.find("Team lunch").expect("the event");
    let tax = user.find("Do the tax return").expect("the dated task");
    let milk = user.find("Buy milk").expect("the undated task");
    assert!(team < tax && tax < milk, "{user}");
    assert!(user.contains("Open tasks and events"), "{user}");
    assert!(scored("060", ideal("060").0, Some(reply(&[2], true, &[2], None))).ok());
    let wrong = scored("060", ideal("060").0, Some(reply(&[1], true, &[1], None)));
    assert_eq!(
        wrong.failures,
        ["change 0 match: got Match(1), want Match(2)"]
    );
    let kind = scored("060", ideal("064").0, Some(reply(&[2], true, &[2], None)));
    assert!(
        kind.failures.iter().any(|f| f.starts_with("change 0 kind")),
        "{:?}",
        kind.failures
    );
    let nothing = scored("062", ideal("062").0, Some(reply(&[], false, &[], None)));
    assert!(nothing.ok(), "{:?}", nothing.failures);
}

#[test]
fn a_day_part_a_weekend_and_a_time_without_a_day_are_worked_out_by_the_device() {
    // A model that leaves the part of the day out has no time: the key's 12:00 is missed.
    let bare = round1(
        serde_json::json!([]),
        serde_json::json!([say_event(
            "Mittagessen mit Jan",
            serde_json::json!({"start_date": "2026-10-24", "date_origin": "relative"})
        )]),
        serde_json::json!([]),
    );
    let score = scored("053", bare, None);
    assert!(
        score.failures.iter().any(|f| f.starts_with("event 0 time")),
        "{:?}",
        score.failures
    );
    // The weekend said on a Saturday morning is that day, after it the next Saturday (cases 057, 058).
    let weekend = ideal("057").0;
    assert!(scored("057", weekend.clone(), None).ok());
    let late = scored("057", ideal("058").0, None);
    assert!(
        late.ok(),
        "the same answer is right on the same day and wrong a week later: {:?}",
        late.failures
    );
    let mut key = new_case("058");
    key.expect.tasks[0].due = Some("2026-10-24".into());
    assert!(!score_case(&key, &weekend, None).ok());
    // A time with no day after the time has passed is tomorrow (048, 049): one answer, two days.
    let (answer, _) = ideal("048");
    assert!(scored("048", answer.clone(), None).ok());
    assert!(scored("049", answer, None).ok());
}

#[test]
fn the_reminders_of_a_case_are_compared_as_the_device_works_them_out() {
    let (round1, _) = ideal("052");
    assert!(scored("052", round1, None).ok());
    let mut key = new_case("052");
    if let Some(remind) = key.expect.tasks[0].remind.as_mut() {
        remind[0] = ExpReminder::At {
            date: "2026-10-23".into(),
            time: "08:00".into(),
        };
    }
    let (round1, _) = ideal("052");
    let wrong = score_case(&key, &round1, None);
    assert_eq!(wrong.failures.len(), 1, "{:?}", wrong.failures);
    assert!(
        wrong.failures[0].starts_with("task 0 remind"),
        "{:?}",
        wrong.failures
    );
}

#[test]
fn a_duplicate_is_scored_by_the_devices_own_commit() {
    let (round1, _) = ideal("067");
    assert!(scored("067", round1.clone(), None).ok());
    // The key says nothing is listed: the commit disagrees (it holds the open task).
    let mut key = new_case("067");
    key.expect.already_listed = Some(vec![]);
    let wrong = score_case(&key, &round1, None);
    assert_eq!(
        wrong.failures,
        [
            "already listed: got [\"Buy milk\"], want []",
            "items made: got 0, want 1"
        ]
    );
    // A dated open task, or a done one, does not hold an undated new task.
    assert!(scored("068", round1.clone(), None).ok());
    assert!(scored("070", round1.clone(), None).ok());
    let mut dated = new_case("068");
    dated.expect.already_listed = Some(vec!["Buy milk".into()]);
    assert!(!score_case(&dated, &round1, None).ok());
    let (event, _) = ideal("069");
    assert!(scored("069", event, None).ok());
}
