// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The screens that gain real content, all drawn by the real `nota_ui::screens`: Home with the
//! real strip and today's timeline in the idle band (no question count and no no-clock note),
//! Standby's next line (a bell before a reminder's time, a plain time before an event)
//! and its timeline, the Menu
//! with its real counts and `05 Clarify`, the three dialogs with their question on two TITLE
//! lines, and the toasts of the user's own actions over the screen each follows.

use nota_core::nav::{DialogKind, LabelState, Rail};
use nota_core::time::LocalTime;
use nota_core::tz::UTC;
use nota_core::view::{
    AnswerState, Bench, DialogView, HomeStats, HomeView, MemoCount, MemoDetailView, MenuCounts,
    MenuView, NextEvent, Pill, PlayState, Span, StandbyView, Subject, TasksFilter, TasksScope,
    ToastKind, ToastView, ViewModel,
};
use nota_core::{BatteryReading, Theme};
use nota_ui::screens::dialog::dialog;
use nota_ui::screens::home::home;
use nota_ui::screens::menu::menu;
use nota_ui::screens::standby::standby;
use nota_ui::EN;

use super::{chrome, lists, question, workbench, Fallible};
use crate::{at, id, need, Fixture};

fn now() -> Fallible<LocalTime> {
    need(LocalTime::new(2026, 10, 22, 14, 32, 0), "now")
}

fn battery() -> BatteryReading {
    chrome().battery
}

// --- Home --------------------------------------------------------------------------------------

/// Today's timed events of the sheets: a lunch, a call and a short one.
fn timeline() -> Vec<Span> {
    [
        (10 * 60, 11 * 60),
        (12 * 60 + 30, 13 * 60),
        (15 * 60, 15 * 60 + 5),
    ]
    .map(|(start, end)| Span { start, end })
    .to_vec()
}

/// Home as the application builds it: the stats, the timeline and the clock set.
fn home_view() -> Fallible<HomeView> {
    Ok(HomeView {
        now: Some(now()?),
        memos: MemoCount::Count(47),
        stats: Some(HomeStats {
            tasks: 3,
            events: 2,
        }),
        battery: battery(),
        web: None,
        rail: Rail::Expanded,
        shortcuts: LabelState::default().shortcuts,
        glyph: Default::default(),
        timeline: timeline(),
        zone_missing: false,
        plain_card: false,
        saver: false,
        update: false,
    })
}

/// Home with no clock: no numbers, no date, an empty band.
fn home_paused(rail: Rail) -> HomeView {
    HomeView {
        now: None,
        memos: MemoCount::Count(47),
        stats: None,
        battery: battery(),
        web: None,
        rail,
        shortcuts: LabelState::default().shortcuts,
        glyph: Default::default(),
        timeline: Vec::new(),
        zone_missing: false,
        plain_card: false,
        saver: false,
        update: false,
    }
}

// --- Standby -----------------------------------------------------------------------------------

fn standby_view(next_event: NextEvent) -> Fallible<StandbyView> {
    Ok(StandbyView {
        battery_pct: Some(80),
        now: Some(now()?),
        next_event: Some(next_event),
        to_transcribe: 0,
        saver: false,
        timeline: timeline(),
    })
}

// --- Menu --------------------------------------------------------------------------------------

/// The Menu with the six rows and their real counts, the cursor on `cursor`.
fn menu_view(cursor: usize) -> MenuView {
    let mut view = MenuView::new(MemoCount::Count(47), cursor, battery(), Rail::Expanded);
    view.counts = Some(MenuCounts {
        tasks: 5,
        events: 4,
        projects: 3,
        questions: 3,
    });
    view
}

// --- the dialogs -------------------------------------------------------------------------------

fn subject() -> Fallible<Subject> {
    Ok(Subject {
        id: id(48)?,
        recorded_at: Some(at(22, 9, 10)?),
        tz: UTC,
    })
}

/// A dialog over `under`, about the sample memo.
fn dialog_over(kind: DialogKind, item: Option<&str>, under: ViewModel) -> Fallible<DialogView> {
    Ok(DialogView {
        kind,
        subject: subject()?,
        length_secs: 185,
        item: item.map(str::to_owned),
        under: Box::new(under),
    })
}

/// The paused memo detail the delete dialogs open over.
fn paused_detail() -> Fallible<ViewModel> {
    let subject = subject()?;
    Ok(ViewModel::MemoDetail(MemoDetailView {
        title: subject.title(),
        subject,
        length_secs: 185,
        play: PlayState::Paused,
        elapsed_secs: 75,
        cursor: 3,
        preview: Default::default(),
        battery: battery(),
        web: None,
        rail: Rail::Expanded,
        glyph: Default::default(),
        chord: None,
    }))
}

// --- the toasts --------------------------------------------------------------------------------

/// `under` with the toast of the user's own action, fresh.
fn toasted(under: ViewModel, kind: ToastKind) -> ViewModel {
    let countdown = kind
        .timed()
        .then_some(nota_ui::components::COUNTDOWN_SEGMENTS);
    ViewModel::Toast {
        under: Box::new(under),
        toast: ToastView { kind, countdown },
    }
}

pub(super) fn fixtures() -> Fallible<Vec<Fixture>> {
    let standby_reminder = NextEvent::Reminder {
        days_ahead: 0,
        minute: 14 * 60,
        title: "Call the dentist".to_string(),
    };
    let standby_event = NextEvent::Event {
        days_ahead: 1,
        minute: Some(9 * 60),
        title: "Sprint planning".to_string(),
    };
    let two_lines = |kind, item: Option<&str>, under| dialog_over(kind, item, under);
    let drop_under = ViewModel::Question(question::which_dentist(AnswerState::None, 1)?);
    let undo_under = ViewModel::Workbench(workbench::organised(
        Bench::List(Pill::Changes, 0),
        PlayState::Stopped,
    )?);
    let sheets = vec![
        ("ag_home", home(&home_view()?, &EN), Theme::NORMAL),
        (
            "ag_home_inverted",
            home(&home_view()?, &EN),
            Theme::INVERTED,
        ),
        (
            "ag_home_no_clock",
            home(&home_paused(Rail::Expanded), &EN),
            Theme::NORMAL,
        ),
        (
            "ag_home_no_clock_slim",
            home(&home_paused(Rail::Slim), &EN),
            Theme::NORMAL,
        ),
        (
            "ag_standby_reminder",
            standby(&standby_view(standby_reminder)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_standby_event",
            standby(&standby_view(standby_event)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_standby_all_day_event",
            standby(
                &standby_view(NextEvent::Event {
                    days_ahead: 0,
                    minute: None,
                    title: "Berlin trip".to_string(),
                })?,
                &EN,
            ),
            Theme::NORMAL,
        ),
        ("ag_menu", menu(&menu_view(4), &EN), Theme::NORMAL),
        ("ag_menu_settings", menu(&menu_view(5), &EN), Theme::NORMAL),
        (
            "ag_dialog_delete_items_two_lines",
            dialog(
                &two_lines(
                    DialogKind::DeleteItems {
                        tasks: 2,
                        events: 1,
                    },
                    None,
                    paused_detail()?,
                )?,
                &EN,
            ),
            Theme::NORMAL,
        ),
        (
            "ag_dialog_drop",
            dialog(&two_lines(DialogKind::DropQuestion, None, drop_under)?, &EN),
            Theme::NORMAL,
        ),
        (
            "ag_dialog_changed_since",
            dialog(
                &two_lines(
                    DialogKind::UndoAnyway,
                    Some("Send the invoice to Berger"),
                    undo_under.clone(),
                )?,
                &EN,
            ),
            Theme::NORMAL,
        ),
        (
            "ag_dialog_changed_since_inverted",
            dialog(
                &two_lines(
                    DialogKind::UndoAnyway,
                    Some("Send the invoice to Berger"),
                    undo_under,
                )?,
                &EN,
            ),
            Theme::INVERTED,
        ),
    ];
    let tasks = || -> Fallible<ViewModel> {
        Ok(ViewModel::TaskList(lists::tasks_view(
            0,
            1,
            TasksScope::View(TasksFilter::All),
        )?))
    };
    let workbench_under = || -> Fallible<ViewModel> {
        Ok(ViewModel::Workbench(workbench::organised(
            Bench::List(Pill::Changes, 0),
            PlayState::Stopped,
        )?))
    };
    let questions =
        || -> Fallible<ViewModel> { Ok(ViewModel::QuestionList(lists::questions_view(0)?)) };
    let toasts = vec![
        (
            "ag_toast_done",
            toasted(tasks()?, ToastKind::Done),
            Theme::NORMAL,
        ),
        (
            "ag_toast_reopened",
            toasted(tasks()?, ToastKind::Reopened),
            Theme::NORMAL,
        ),
        (
            "ag_toast_undone",
            toasted(workbench_under()?, ToastKind::Undone),
            Theme::NORMAL,
        ),
        (
            "ag_toast_dropped",
            toasted(questions()?, ToastKind::Dropped),
            Theme::NORMAL,
        ),
        (
            "ag_toast_done_inverted",
            toasted(tasks()?, ToastKind::Done),
            Theme::INVERTED,
        ),
    ];
    let mut fixtures: Vec<Fixture> = sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(name, scene, theme))
        .collect();
    fixtures.extend(
        toasts
            .into_iter()
            .map(|(name, model, theme)| Fixture::themed(name, nota_ui::view(&model), theme)),
    );
    Ok(fixtures)
}
