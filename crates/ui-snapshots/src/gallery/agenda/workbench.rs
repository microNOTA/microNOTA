// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The workbench, drawn by `nota_ui::screens::workbench` from the sheet's sample memo: the memo
//! detail's top kept as the memo detail draws it, then the pills, one panel and the `DELETE` row. `ag_workbench_spec_words` is the
//! evidence for the approved `EDITS`: the same screen with the spec's old word `CHANGES`, which
//! does not fit three pills in the column. The goldens below the sheet's own show the panels
//! that outgrow the screen (the window around the cursor), a held change and an undoable one,
//! and a title of the longest length.

use nota_core::agenda::model::{ChangeId, ChangeKind, EventId, QuestionId, TaskId};
use nota_core::nav::{Action, Label};
use nota_core::transcribe::preview::Excerpt;
use nota_core::transcribe::session::{Glyph, GlyphState};
use nota_core::transcribe::state::MemoState;
use nota_core::tz::UTC;
use nota_core::view::{
    Bench, ChangeWhat, Chrome, DueLabel, Panel, PanelChange, PanelEvent, PanelTask, Pill,
    PlayState, Preview, Stop, Subject, WorkbenchView,
};
use nota_core::web::WebIcon;
use nota_core::Theme;
use nota_ui::screens::workbench::workbench;
use nota_ui::{Strings, EN};

use super::{chrome, Fallible};
use crate::{at, id, need, Fixture};

fn subject() -> Fallible<Subject> {
    Ok(Subject {
        id: id(48)?,
        recorded_at: Some(at(22, 9, 10)?),
        tz: UTC,
    })
}

fn task(n: u32, title: &str, done: bool, due: DueLabel) -> Fallible<PanelTask> {
    Ok(PanelTask {
        id: need(TaskId::new(n), "task id")?,
        title: title.to_string(),
        done,
        due,
    })
}

fn event(n: u32, title: &str, day: u8, minute: Option<u16>) -> Fallible<PanelEvent> {
    Ok(PanelEvent {
        id: need(EventId::new(n), "event id")?,
        title: title.to_string(),
        day: Some(super::date(10, day)?),
        minute,
    })
}

fn tasks() -> Fallible<Vec<PanelTask>> {
    Ok(vec![
        task(1, "Demo build on the board", false, DueLabel::Time(12 * 60))?,
        task(
            2,
            "Write up the battery questions",
            false,
            DueLabel::Weekday(nota_core::time::Weekday::Fri),
        )?,
        task(3, "Order oat milk", true, DueLabel::None)?,
    ])
}

fn events() -> Fallible<Vec<PanelEvent>> {
    Ok(vec![
        event(1, "Sprint review", 22, Some(10 * 60))?,
        event(2, "Dentist", 29, Some(15 * 60))?,
    ])
}

fn changes() -> Fallible<Vec<PanelChange>> {
    let applied = |n: u32, undone: bool| -> Fallible<ChangeWhat> {
        Ok(ChangeWhat::Applied {
            id: need(ChangeId::new(n), "change id")?,
            undone,
        })
    };
    Ok(vec![
        PanelChange {
            what: applied(1, false)?,
            kind: ChangeKind::Done,
            title: "Send the invoice to Berger".to_string(),
            more: 0,
        },
        PanelChange {
            what: ChangeWhat::Asked(need(QuestionId::new(2), "question id")?),
            kind: ChangeKind::RescheduleEvent,
            title: "Dentist".to_string(),
            more: 0,
        },
        PanelChange {
            what: applied(3, true)?,
            kind: ChangeKind::Reopen,
            title: "Book the train to Hamburg".to_string(),
            more: 0,
        },
    ])
}

/// A memo that deleted: one event, two events as one change (`+1`) and a
/// delete that was undone.
fn deletes() -> Fallible<Vec<PanelChange>> {
    let applied = |n: u32, undone: bool| -> Fallible<ChangeWhat> {
        Ok(ChangeWhat::Applied {
            id: need(ChangeId::new(n), "change id")?,
            undone,
        })
    };
    Ok(vec![
        PanelChange {
            what: applied(1, false)?,
            kind: ChangeKind::Delete,
            title: "Climbing".to_string(),
            more: 0,
        },
        PanelChange {
            what: applied(2, false)?,
            kind: ChangeKind::Delete,
            title: "Dentist".to_string(),
            more: 1,
        },
        PanelChange {
            what: applied(3, true)?,
            kind: ChangeKind::Delete,
            title: "Order oat milk".to_string(),
            more: 0,
        },
    ])
}

const SUMMARY: [&str; 3] = [
    "Demo build on the board by noon",
    "Ana takes the slides",
    "Dentist moved to next Thursday",
];

/// What B long does at `at` of the sample memo, as `agenda::screens::bench_action` says for a
/// real agenda: a pill is opened, a change not undone can be undone, a held one is opened, an
/// undone one is settled.
fn action_of(at: Bench, panel: &Panel) -> Action {
    match (at, panel) {
        (Bench::Main(Stop::Play | Stop::Delete), _) => Action::Usual,
        (Bench::List(_, at), Panel::Tasks(tasks)) => match tasks.get(at) {
            Some(task) if task.done => Action::Is(Label::Open),
            Some(_) => Action::Is(Label::Done),
            None => Action::Nothing,
        },
        (Bench::List(..), Panel::Events(_)) => Action::Is(Label::Open),
        (Bench::List(_, at), Panel::Changes(changes)) => {
            match changes.get(at).map(|change| change.what) {
                Some(ChangeWhat::Applied { undone: false, .. }) => Action::Is(Label::Undo),
                Some(ChangeWhat::Asked(_)) => Action::Is(Label::Open),
                Some(ChangeWhat::Applied { undone: true, .. }) | None => Action::Nothing,
            }
        }
        (Bench::Main(Stop::Pill(_)), _) => Action::Is(Label::Open),
        (Bench::List(..), _) => Action::Nothing,
    }
}

/// The organised memo with the cursor at `at`, the tasks it made, and the panel of that place.
fn memo_with(at: Bench, play: PlayState, tasks: Vec<PanelTask>) -> Fallible<WorkbenchView> {
    memo_changing(at, play, tasks, changes()?)
}

fn memo_changing(
    at: Bench,
    play: PlayState,
    tasks: Vec<PanelTask>,
    changes: Vec<PanelChange>,
) -> Fallible<WorkbenchView> {
    let events = events()?;
    let pills = vec![
        (Pill::Tasks, tasks.len() as u32),
        (Pill::Events, events.len() as u32),
        (Pill::Changes, changes.len() as u32),
    ];
    let panel = match at.pill() {
        None => Panel::Summary(SUMMARY.iter().map(|b| b.to_string()).collect()),
        Some(Pill::Tasks) => Panel::Tasks(tasks),
        Some(Pill::Events) => Panel::Events(events),
        Some(Pill::Changes) => Panel::Changes(changes),
    };
    Ok(WorkbenchView {
        subject: subject()?,
        title: "Sprint review prep, dentist".to_string(),
        length_secs: 185,
        play,
        elapsed_secs: if play == PlayState::Stopped { 0 } else { 75 },
        pills,
        action: action_of(at, &panel),
        panel,
        scroll: 0,
        bench: at,
        chord: Some(Label::Text),
        chrome: chrome(),
    })
}

pub(super) fn organised(at: impl Into<Bench>, play: PlayState) -> Fallible<WorkbenchView> {
    memo_with(at.into(), play, tasks()?)
}

/// A memo that made more tasks than the panel has room for (a panel takes 10 at most).
fn many_tasks() -> Fallible<Vec<PanelTask>> {
    let mut all = tasks()?;
    for (n, title) in [
        "Call the landlord",
        "Pay the parking fine",
        "Back up the card",
        "Water the plants",
        "Renew the passport",
    ]
    .into_iter()
    .enumerate()
    {
        all.push(task(4 + n as u32, title, false, DueLabel::None)?);
    }
    Ok(all)
}

const LONGEST_TITLE: &str = "Sprint review, slides, dentist and train";
const TRANSCRIPT: &str = "Okay so for the sprint review on Thursday we need the demo build on \
    the board by noon, Ana takes the slides and I will write up the open questions.";

/// The `CHANGES` of the spec's wording, to show that three pills do not fit with it.
const SPEC_WORDS: Strings = Strings {
    pill_edits: "CHANGES",
    ..EN
};

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let not_organised = |preview: Preview| -> Fallible<WorkbenchView> {
        Ok(WorkbenchView {
            pills: Vec::new(),
            panel: Panel::Preview(preview),
            ..organised(Stop::Play, PlayState::Stopped)?
        })
    };
    let titled = |title: &str| -> Fallible<WorkbenchView> {
        Ok(WorkbenchView {
            title: title.to_string(),
            ..organised(Stop::Play, PlayState::Stopped)?
        })
    };
    let play = organised(Stop::Play, PlayState::Stopped)?;
    // the header while a memo waits to be organised and web mode runs
    let header = WorkbenchView {
        chrome: Chrome {
            glyph: Glyph {
                state: GlyphState::Working,
                count: 3,
            },
            web: Some(WebIcon::Web),
            ..chrome()
        },
        ..play.clone()
    };
    let on = |at: Bench| organised(at, PlayState::Stopped);
    let deleted = |at: Bench| memo_changing(at, PlayState::Stopped, tasks()?, deletes()?);
    let sheets = vec![
        ("ag_workbench", workbench(&play, &EN), Theme::NORMAL),
        (
            "ag_workbench_short_title",
            workbench(&titled("Dentist moved")?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_longest_title",
            workbench(&titled(LONGEST_TITLE)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_header",
            workbench(&header, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_spec_words",
            workbench(&play, &SPEC_WORDS),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_playing",
            workbench(&organised(Stop::Play, PlayState::Playing)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_tasks",
            workbench(&on(Stop::Pill(Pill::Tasks).into())?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_task_item",
            workbench(&on(Bench::List(Pill::Tasks, 1))?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_task_done_item",
            workbench(&on(Bench::List(Pill::Tasks, 2))?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_tasks_scrolled",
            workbench(
                &memo_with(
                    Bench::List(Pill::Tasks, 7),
                    PlayState::Stopped,
                    many_tasks()?,
                )?,
                &EN,
            ),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_events",
            workbench(&on(Bench::List(Pill::Events, 0))?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_changes",
            workbench(&on(Stop::Pill(Pill::Changes).into())?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_change_undo",
            workbench(&on(Bench::List(Pill::Changes, 0))?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_change_asked",
            workbench(&on(Bench::List(Pill::Changes, 1))?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_change_undone",
            workbench(&on(Bench::List(Pill::Changes, 2))?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_change_delete",
            workbench(&deleted(Bench::List(Pill::Changes, 0))?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_change_delete_more",
            workbench(&deleted(Bench::List(Pill::Changes, 1))?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_delete",
            workbench(&organised(Stop::Delete, PlayState::Paused)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_not_organised",
            workbench(
                &not_organised(Preview::Text(Excerpt::new(TRANSCRIPT)))?,
                &EN,
            ),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_waiting",
            workbench(&not_organised(Preview::State(MemoState::Queued))?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_workbench_task_item_inverted",
            workbench(&on(Bench::List(Pill::Tasks, 1))?, &EN),
            Theme::INVERTED,
        ),
    ];
    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(name, scene, theme))
        .collect())
}
