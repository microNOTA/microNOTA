// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tasks pages: the list grouped as the device's Tasks screen (`TODAY`, `UPCOMING`, `NO DATE`,
//! `OVERDUE`, `DONE`) with its filters and `K_WEB_ROWS` rows to a page, the form of one task (new,
//! edited, or shown again after `Changed since`), and the confirmation before a delete. Every word
//! of a task is the user's or the model's: it goes through [`Html::text`] and nowhere else. The
//! keyboard rows are the list's forms: Enter toggles the task as the device's B long does.

use nota_core::agenda::journal::{ReminderRow, ReminderSpecRow};
use nota_core::agenda::series::Rule;
use nota_core::time::Weekday;

use super::{layout, strings, Notice, Readouts, Section};
use crate::backend::{
    Choice, DoneFilter, SeriesInfo, TaskChoices, TaskDetail, TaskFilter, TaskLine, TaskPage,
    TaskSource, REMINDERS_MAX,
};
use crate::html::Html;

/// Where the list stands: the 1-based page and the number of pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paging {
    pub page: usize,
    pub pages: usize,
}

/// What the list shows.
#[derive(Debug, Clone, Copy)]
pub struct ListView<'a> {
    pub page: &'a TaskPage,
    pub filter: &'a TaskFilter,
    pub paging: Paging,
    pub notice: Option<Notice>,
}

/// The list page (`/tasks`).
pub fn list(view: &ListView<'_>, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<div class=\"ttl\"><h1>")
        .text(strings::NAV_TASKS)
        .raw("<small>")
        .text(&strings::open_count(view.page.open))
        .raw("</small></h1><span class=\"lbl dim\">")
        .text(strings::TASKS_NEWEST)
        .raw("</span></div><p class=\"actions\"><a class=\"button\" href=\"/tasks/new\">")
        .text(strings::NEW_TASK)
        .raw("</a></p>");
    filter_line(&mut main, view.filter);
    if view.page.rows.is_empty() {
        main.raw("<p class=\"empty\">")
            .text(if view.filter.is_empty() {
                strings::NO_TASKS
            } else {
                strings::NO_TASKS_MATCH
            })
            .raw("</p>");
    } else {
        rows(&mut main, view);
    }
    pager(&mut main, view.paging, view.filter);
    layout(
        Some(Section::Tasks),
        strings::NAV_TASKS,
        view.notice,
        readouts,
        &main,
    )
}

/// The project and the tag the list is narrowed to, and the switch of the done state.
fn filter_line(main: &mut Html, filter: &TaskFilter) {
    main.raw("<p class=\"meta filter\"><span class=\"lbl\">")
        .text(strings::SHOW_LABEL)
        .raw("</span> ");
    for (done, word) in [
        (DoneFilter::Listed, strings::SHOW_LISTED),
        (DoneFilter::Open, strings::SHOW_OPEN),
        (DoneFilter::Done, strings::SHOW_DONE),
    ] {
        if filter.done == done {
            main.raw("<strong>").text(word).raw("</strong> ");
        } else {
            main.raw("<a href=\"")
                .text(&strings::show_link(filter, done))
                .raw("\">")
                .text(word)
                .raw("</a> ");
        }
    }
    if let Some(project) = &filter.project {
        main.raw("<span class=\"lbl\">")
            .text(strings::FILTER_PROJECT)
            .raw("</span> ")
            .text(project)
            .raw(" ");
    }
    if let Some(tag) = &filter.tag {
        main.raw("<span class=\"lbl\">")
            .text(strings::FILTER_TAG)
            .raw("</span> ")
            .text(tag)
            .raw(" ");
    }
    if filter.project.is_some() || filter.tag.is_some() {
        main.raw("<a href=\"")
            .text(&strings::show_link(
                &TaskFilter {
                    project: None,
                    tag: None,
                    done: filter.done,
                },
                filter.done,
            ))
            .raw("\">")
            .text(strings::TASK_FILTER_CLEAR)
            .raw("</a>");
    }
    main.raw("</p>");
}

/// The rows under a heading each: a new group is a new heading and a new list.
fn rows(main: &mut Html, view: &ListView<'_>) {
    let back = strings::tasks_link(view.paging.page, view.filter);
    let mut group = None;
    for line in &view.page.rows {
        if group != Some(line.group) {
            if group.is_some() {
                main.raw("</ol>");
            }
            main.raw("<p class=\"lbl\">")
                .text(strings::group_word(line.group))
                .raw("</p><ol class=\"rows\">");
            group = Some(line.group);
        }
        row(main, line, &back);
    }
    main.raw("</ol>");
}

/// One row: a form whose button toggles the task (Enter on the keyboard row), the title linking
/// to the form, the project and tags under it, the marks and the due label at the right.
fn row(main: &mut Html, line: &TaskLine, back: &str) {
    main.raw(if line.done {
        "<li><form class=\"row done\" method=\"post\" action=\"/t/"
    } else {
        "<li><form class=\"row\" method=\"post\" action=\"/t/"
    })
    .display(line.id.get())
    .raw("/done\"><input type=\"hidden\" name=\"")
    .text(strings::F_CHANGED)
    .raw("\" value=\"")
    .display(line.changed.get())
    .raw("\"><input type=\"hidden\" name=\"")
    .text(strings::F_DONE)
    .raw(if line.done {
        "\" value=\"0\"><input type=\"hidden\" name=\""
    } else {
        "\" value=\"1\"><input type=\"hidden\" name=\""
    })
    .text(strings::F_BACK)
    .raw("\" value=\"")
    .text(back)
    .raw(if line.done {
        "\"><button type=\"submit\" class=\"box on\" aria-label=\""
    } else {
        "\"><button type=\"submit\" class=\"box\" aria-label=\""
    })
    .text(if line.done {
        strings::REOPEN
    } else {
        strings::MARK_DONE
    })
    .text(&line.title)
    .raw("\"></button><span class=\"t\"><a href=\"")
    .text(&strings::task_edit_link(back, line.id))
    .raw("\">")
    .text(&line.title)
    .raw("</a><span class=\"s dim\">")
    .text(&sub_line(line))
    .raw("</span></span><span class=\"r\">");
    marks(main, line);
    main.text(&strings::due_word(line.due))
        .raw("</span></form></li>");
}

/// `Household · home, errands · repeats`.
fn sub_line(line: &TaskLine) -> String {
    let mut parts: Vec<&str> = vec![line.project.as_str()];
    let tags = line.tags.join(", ");
    if !tags.is_empty() {
        parts.push(&tags);
    }
    if line.series {
        parts.push(strings::MARK_REPEATS);
    }
    parts.retain(|part| !part.is_empty());
    parts.join(strings::SEP)
}

fn marks(main: &mut Html, line: &TaskLine) {
    let words = [
        strings::priority_mark(line.priority),
        line.bell.then_some(strings::MARK_REMINDER),
        line.missed.then_some(strings::MARK_MISSED),
    ];
    for word in words.into_iter().flatten() {
        main.raw("<span class=\"pill\">").text(word).raw("</span>");
    }
}

fn pager(main: &mut Html, paging: Paging, filter: &TaskFilter) {
    if paging.pages <= 1 {
        return;
    }
    main.raw("<nav class=\"pager\" aria-label=\"")
        .text(strings::PAGER_LABEL)
        .raw("\">");
    if paging.page > 1 {
        main.raw("<a rel=\"prev\" href=\"")
            .text(&strings::tasks_link(paging.page - 1, filter))
            .raw("\">")
            .text(strings::NEWER)
            .raw("</a>");
    }
    main.raw(" <span>")
        .text(&strings::page_of(paging.page, paging.pages))
        .raw("</span> ");
    if paging.page < paging.pages {
        main.raw("<a rel=\"next\" href=\"")
            .text(&strings::tasks_link(paging.page + 1, filter))
            .raw("\">")
            .text(strings::OLDER)
            .raw("</a>");
    }
    main.raw("</nav>");
}

// --- the form ---------------------------------------------------------------------------------

/// How a new task repeats, as the form names it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RepeatKind {
    #[default]
    None,
    Days,
    Weeks,
    Month,
}

impl RepeatKind {
    pub const ALL: [RepeatKind; 4] = [
        RepeatKind::None,
        RepeatKind::Days,
        RepeatKind::Weeks,
        RepeatKind::Month,
    ];

    /// The value of the select.
    pub fn code(self) -> &'static str {
        match self {
            RepeatKind::None => strings::CODE_NONE,
            RepeatKind::Days => strings::CODE_DAYS,
            RepeatKind::Weeks => strings::CODE_WEEKS,
            RepeatKind::Month => strings::CODE_MONTH,
        }
    }

    pub fn parse(code: &str) -> Option<RepeatKind> {
        RepeatKind::ALL.into_iter().find(|kind| kind.code() == code)
    }

    fn word(self) -> &'static str {
        match self {
            RepeatKind::None => strings::REPEAT_NONE,
            RepeatKind::Days => strings::REPEAT_DAYS,
            RepeatKind::Weeks => strings::REPEAT_WEEKS,
            RepeatKind::Month => strings::REPEAT_MONTH,
        }
    }
}

/// One reminder slot as typed: a date and a time, or minutes before the due time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReminderValue {
    pub date: String,
    pub time: String,
    pub before: String,
}

impl ReminderValue {
    pub fn is_empty(&self) -> bool {
        self.date.is_empty() && self.time.is_empty() && self.before.is_empty()
    }
}

/// The series fields as typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepeatValue {
    pub kind: RepeatKind,
    pub every: String,
    /// `0` Monday … `6` Sunday.
    pub weekdays: Vec<u8>,
    pub month_day: String,
    pub until: String,
}

/// Every field of the form as typed (or as the task has it): a refused form shows exactly this
/// again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Values {
    pub title: String,
    pub description: String,
    pub due_date: String,
    pub due_time: String,
    pub priority: String,
    pub project: String,
    pub tags: Vec<u32>,
    pub done: bool,
    pub reminders: Vec<ReminderValue>,
    pub repeat: RepeatValue,
}

impl RepeatValue {
    /// No repeat, every 1.
    pub fn blank() -> RepeatValue {
        RepeatValue {
            kind: RepeatKind::None,
            every: "1".to_string(),
            weekdays: Vec::new(),
            month_day: String::new(),
            until: String::new(),
        }
    }

    /// A series' rule and end as the form shows them.
    fn of_series(info: &SeriesInfo) -> RepeatValue {
        let until = info.last.to_string();
        match info.rule {
            Rule::Days(n) => RepeatValue {
                kind: RepeatKind::Days,
                every: n.max(1).to_string(),
                until,
                ..RepeatValue::blank()
            },
            Rule::Weeks { n, weekdays } => RepeatValue {
                kind: RepeatKind::Weeks,
                every: n.max(1).to_string(),
                weekdays: Weekday::ALL
                    .into_iter()
                    .filter(|&day| weekdays.contains(day))
                    .filter_map(|day| u8::try_from(day.index()).ok())
                    .collect(),
                until,
                ..RepeatValue::blank()
            },
            Rule::MonthDay(day) => RepeatValue {
                kind: RepeatKind::Month,
                month_day: day.to_string(),
                until,
                ..RepeatValue::blank()
            },
        }
    }
}

fn reminder_value(row: &ReminderRow) -> ReminderValue {
    match &row.spec {
        ReminderSpecRow::At(when) => ReminderValue {
            date: when.date.clone(),
            time: when.time.clone().unwrap_or_default(),
            before: String::new(),
        },
        ReminderSpecRow::Before(minutes) => ReminderValue {
            date: String::new(),
            time: String::new(),
            before: minutes.to_string(),
        },
    }
}

impl Values {
    /// The task as it is now.
    pub fn of_task(task: &TaskDetail) -> Values {
        let form = &task.form;
        Values {
            title: form.title.clone(),
            description: form.description.clone(),
            due_date: form.due_date.clone().unwrap_or_default(),
            due_time: form.due_time.clone().unwrap_or_default(),
            priority: form.priority.to_string(),
            project: form.project.to_string(),
            tags: form.tags.clone(),
            done: form.done,
            reminders: form.reminders.iter().map(reminder_value).collect(),
            repeat: task
                .series
                .as_ref()
                .map_or_else(RepeatValue::blank, RepeatValue::of_series),
        }
    }

    /// A new task: `Inbox`, no priority, nothing else.
    pub fn blank() -> Values {
        Values {
            title: String::new(),
            description: String::new(),
            due_date: String::new(),
            due_time: String::new(),
            priority: "0".to_string(),
            project: "1".to_string(),
            tags: Vec::new(),
            done: false,
            reminders: Vec::new(),
            repeat: RepeatValue::blank(),
        }
    }
}

/// What stands above the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Banner<'a> {
    None,
    /// The task changed after the form was opened: nothing was saved.
    ChangedSince,
    /// The form was refused or not taken, with the reason.
    Error(&'a str),
}

/// The form page: a new task (`task` is `None`) or one that exists, with the stamp it carries.
#[derive(Debug, Clone, Copy)]
pub struct FormView<'a> {
    pub task: Option<&'a TaskDetail>,
    pub values: &'a Values,
    pub choices: &'a TaskChoices,
    pub banner: Banner<'a>,
    pub notice: Option<Notice>,
}

/// The form of one task.
pub fn form(view: &FormView<'_>, readouts: &Readouts) -> Html {
    let title = view
        .task
        .map_or(strings::TASK_NEW_TITLE, |task| task.form.title.as_str());
    layout(
        Some(Section::Tasks),
        title,
        view.notice,
        readouts,
        &form_body(view),
    )
}

/// What the form page shows inside the shell, and what the edit card holds.
pub fn form_body(view: &FormView<'_>) -> Html {
    let mut main = Html::new();
    match view.task {
        Some(task) => existing_head(&mut main, task, view.values),
        None => {
            main.raw("<h1>").text(strings::TASK_NEW_TITLE).raw("</h1>");
        }
    }
    banner(&mut main, view.banner);
    match view.task {
        Some(task) => {
            main.raw("<form method=\"post\" action=\"/t/")
                .display(task.id.get())
                .raw("\"><input type=\"hidden\" name=\"")
                .text(strings::F_CHANGED)
                .raw("\" value=\"")
                .display(task.changed.get())
                .raw("\">");
        }
        None => {
            main.raw("<form method=\"post\" action=\"/tasks/new\">");
        }
    }
    main.raw("<div class=\"fields\">");
    fields(&mut main, view);
    repeat_fields(&mut main, view);
    buttons(&mut main, view.task);
    main.raw("</div></form>");
    main
}

fn existing_head(main: &mut Html, task: &TaskDetail, values: &Values) {
    main.raw("<div class=\"eyebrow lbl\"><span>")
        .text(strings::NAV_TASKS)
        .raw("</span><span>");
    match task.source {
        TaskSource::Page => {
            main.text(strings::SOURCE_PAGE);
        }
        TaskSource::Memo(memo) => {
            main.raw("<a href=\"/r/")
                .display(memo.number())
                .raw("\">")
                .text(&strings::from_memo(memo.number()))
                .raw("</a>");
        }
        TaskSource::Deleted => {
            main.text(strings::SOURCE_DELETED);
        }
    }
    main.raw("</span></div><h2 class=\"big\">")
        .text(&values.title)
        .raw("</h2>");
    if let Some(series) = &task.series {
        main.raw("<p class=\"meta\">")
            .text(&strings::series_line(series))
            .raw("</p>");
    }
    if !task.reference.is_empty() {
        main.raw("<p class=\"meta\">")
            .text(&strings::reference_line(&task.reference))
            .raw("</p>");
    }
}

fn banner(main: &mut Html, banner: Banner<'_>) {
    match banner {
        Banner::None => {}
        Banner::ChangedSince => {
            main.raw("<section class=\"card\"><h2>")
                .text(strings::CHANGED_SINCE_TITLE)
                .raw("</h2><p class=\"error\" role=\"alert\">")
                .text(strings::CHANGED_SINCE_TEXT)
                .raw("</p></section>");
        }
        Banner::Error(text) => super::form_error(main, text),
    }
}

const TEXT: &str = "<input type=\"text\" name=\"";
const DATE: &str = "<input type=\"date\" name=\"";
const TIME: &str = "<input type=\"time\" name=\"";
const NUMBER: &str = "<input type=\"number\" min=\"1\" max=\"999\" name=\"";
const DAY_NUMBER: &str = "<input type=\"number\" min=\"1\" max=\"31\" name=\"";
const MINUTES: &str = "<input type=\"number\" min=\"1\" name=\"";
/// What follows an input's name (the constants follow the heads: the literal test reads them in
/// order and needs the tag still open).
const VALUE: &str = "\" value=\"";
const CLOSE: &str = "\"></label>";

/// A label around an input: `head` opens the input up to its name.
fn field(main: &mut Html, label: &str, head: &'static str, name: &str, value: &str) {
    main.raw("<label>")
        .text(label)
        .raw(head)
        .text(name)
        .raw(VALUE)
        .text(value)
        .raw(CLOSE);
}

fn option(main: &mut Html, value: &str, text: &str, selected: bool) {
    main.raw("<option value=\"")
        .text(value)
        .raw(if selected { "\" selected>" } else { "\">" })
        .text(text)
        .raw("</option>");
}

fn fields(main: &mut Html, view: &FormView<'_>) {
    let values = view.values;
    field(
        main,
        strings::FIELD_TITLE,
        TEXT,
        strings::F_TITLE,
        &values.title,
    );
    main.raw("<label>")
        .text(strings::FIELD_DESCRIPTION)
        .raw("<textarea rows=\"5\" name=\"")
        .text(strings::F_DESCRIPTION)
        .raw("\">")
        .text(&values.description)
        .raw("</textarea></label>");
    field(
        main,
        strings::FIELD_DUE_DATE,
        DATE,
        strings::F_DUE_DATE,
        &values.due_date,
    );
    field(
        main,
        strings::FIELD_DUE_TIME,
        TIME,
        strings::F_DUE_TIME,
        &values.due_time,
    );
    priority(main, &values.priority);
    project(main, &view.choices.projects, &values.project);
    tags(main, &view.choices.tags, &values.tags);
    state(main, values.done);
    reminders(main, &values.reminders);
}

fn priority(main: &mut Html, chosen: &str) {
    main.raw("<label>")
        .text(strings::FIELD_PRIORITY)
        .raw("<select name=\"")
        .text(strings::F_PRIORITY)
        .raw("\">");
    for (level, word) in strings::PRIORITIES.iter().enumerate() {
        option(main, &level.to_string(), word, chosen == level.to_string());
    }
    main.raw("</select></label>");
}

/// The projects that are not archived, and the one the task is in whatever it is.
fn project(main: &mut Html, projects: &[Choice], chosen: &str) {
    main.raw("<label>")
        .text(strings::FIELD_PROJECT)
        .raw("<select name=\"")
        .text(strings::F_PROJECT)
        .raw("\">");
    for choice in projects {
        let id = choice.id.to_string();
        let selected = id == chosen;
        if !choice.archived || selected {
            option(main, &id, &choice.title, selected);
        }
    }
    main.raw("</select></label>");
}

fn tags(main: &mut Html, tags: &[Choice], chosen: &[u32]) {
    if tags.is_empty() {
        return;
    }
    main.raw("<label>")
        .text(strings::FIELD_TAGS)
        .raw("<select multiple name=\"")
        .text(strings::F_TAG)
        .raw("\">");
    for choice in tags {
        option(
            main,
            &choice.id.to_string(),
            &choice.title,
            chosen.contains(&choice.id),
        );
    }
    main.raw("</select></label>");
}

fn state(main: &mut Html, done: bool) {
    main.raw("<label>")
        .text(strings::FIELD_STATE)
        .raw("<select name=\"")
        .text(strings::F_DONE)
        .raw("\">");
    option(main, "0", strings::STATE_OPEN, !done);
    option(main, "1", strings::STATE_DONE, done);
    main.raw("</select></label>");
}

/// The reminders the task has, and one empty slot more while there is room.
fn reminders(main: &mut Html, values: &[ReminderValue]) {
    main.raw("<p class=\"lbl\">")
        .text(strings::FIELD_REMINDERS)
        .raw("</p><p class=\"hint\">")
        .text(strings::REMINDER_HINT)
        .raw("</p>");
    let blank = ReminderValue::default();
    let slots = (values.len() + 1).min(REMINDERS_MAX);
    for at in 0..slots {
        let value = values.get(at).unwrap_or(&blank);
        field(
            main,
            &strings::reminder_label(at + 1, strings::REMINDER_DATE),
            DATE,
            strings::F_REMINDER_DATE,
            &value.date,
        );
        field(
            main,
            &strings::reminder_label(at + 1, strings::REMINDER_TIME),
            TIME,
            strings::F_REMINDER_TIME,
            &value.time,
        );
        field(
            main,
            &strings::reminder_label(at + 1, strings::REMINDER_BEFORE),
            MINUTES,
            strings::F_REMINDER_BEFORE,
            &value.before,
        );
    }
}

/// The series fields: on a new task the choice to repeat, on an instance the series' rule and end.
fn repeat_fields(main: &mut Html, view: &FormView<'_>) {
    if view.task.is_some_and(|task| task.series.is_none()) {
        return;
    }
    let repeat = &view.values.repeat;
    main.raw("<p class=\"lbl\">")
        .text(strings::FIELD_REPEAT)
        .raw("</p>");
    if let Some(task) = view.task {
        if task.series.is_some() {
            main.raw("<p class=\"hint\">")
                .text(strings::SERIES_HINT)
                .raw("</p>");
        }
    } else {
        main.raw("<p class=\"hint\">")
            .text(strings::REPEAT_HINT)
            .raw("</p>");
    }
    main.raw("<label>")
        .text(strings::FIELD_RULE)
        .raw("<select name=\"")
        .text(strings::F_REPEAT)
        .raw("\">");
    for kind in RepeatKind::ALL {
        option(main, kind.code(), kind.word(), repeat.kind == kind);
    }
    main.raw("</select></label>");
    field(
        main,
        strings::REPEAT_EVERY,
        NUMBER,
        strings::F_EVERY,
        &repeat.every,
    );
    main.raw("<label>")
        .text(strings::REPEAT_WEEKDAYS)
        .raw("<select multiple size=\"7\" name=\"")
        .text(strings::F_WEEKDAY)
        .raw("\">");
    for day in Weekday::ALL {
        let index = day.index();
        let value = index.to_string();
        let selected = u8::try_from(index).is_ok_and(|index| repeat.weekdays.contains(&index));
        option(main, &value, nota_core::format::weekday_name(day), selected);
    }
    main.raw("</select></label>");
    field(
        main,
        strings::REPEAT_MONTH_DAY,
        DAY_NUMBER,
        strings::F_MONTH_DAY,
        &repeat.month_day,
    );
    field(
        main,
        strings::REPEAT_UNTIL,
        DATE,
        strings::F_UNTIL,
        &repeat.until,
    );
}

fn buttons(main: &mut Html, task: Option<&TaskDetail>) {
    let Some(task) = task else {
        main.raw("<p class=\"actions\"><button type=\"submit\">")
            .text(strings::CREATE_TASK)
            .raw("</button><a class=\"button\" href=\"/tasks\">")
            .text(strings::CANCEL)
            .raw("</a></p>");
        return;
    };
    main.raw("<p class=\"actions\">");
    if task.series.is_some() {
        scoped_button(main, strings::CODE_TASK, strings::SAVE_THIS_TASK);
        scoped_button(main, strings::CODE_SERIES, strings::SAVE_SERIES);
    } else {
        main.raw("<button type=\"submit\">")
            .text(strings::SAVE_TASK)
            .raw("</button>");
    }
    main.raw("<a class=\"button danger\" href=\"/t/")
        .display(task.id.get())
        .raw("/delete\">")
        .text(strings::DELETE)
        .raw("</a><a class=\"button\" href=\"/tasks\">")
        .text(strings::CANCEL)
        .raw("</a></p>");
}

fn scoped_button(main: &mut Html, scope: &str, label: &str) {
    main.raw("<button type=\"submit\" name=\"")
        .text(strings::F_SCOPE)
        .raw("\" value=\"")
        .text(scope)
        .raw("\">")
        .text(label)
        .raw("</button>");
}

/// The confirmation before a delete; the stamp is the one the task has now.
pub fn confirm_delete(task: &TaskDetail, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<h1>")
        .text(strings::TASK_DELETE_TITLE)
        .raw("</h1><section class=\"card\"><p class=\"when\">")
        .text(&task.form.title)
        .raw("</p><p>")
        .text(strings::TASK_DELETE_QUESTION)
        .raw("</p>");
    if task.series.is_some() {
        main.raw("<p>")
            .text(strings::TASK_DELETE_SERIES)
            .raw("</p>");
    }
    main.raw("<form method=\"post\" action=\"/t/")
        .display(task.id.get())
        .raw("/delete\"><input type=\"hidden\" name=\"")
        .text(strings::F_CHANGED)
        .raw("\" value=\"")
        .display(task.changed.get())
        .raw("\"><button type=\"submit\" class=\"danger\">")
        .text(strings::DELETE)
        .raw("</button> <a class=\"button\" href=\"/t/")
        .display(task.id.get())
        .raw("\">")
        .text(strings::CANCEL)
        .raw("</a></form></section>");
    layout(
        Some(Section::Tasks),
        strings::TASK_DELETE_TITLE,
        None,
        readouts,
        &main,
    )
}
