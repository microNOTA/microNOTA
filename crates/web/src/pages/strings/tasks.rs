// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the tasks page: the grouped list,
//! its filters, the form with its series, `Changed since`, the delete confirmation and the
//! messages after a redirect. Part of [`super`] (re-exported there): the literal test of
//! `pages/mod.rs` reads the files of `pages/` and leaves this directory to the string table.

use nota_core::agenda::series::Rule;
use nota_core::date::CivilDate;
use nota_core::format::{fmt_counted, fmt_day, fmt_minutes, weekday_name};
use nota_core::params::{P_REPEAT_HORIZON_YEARS, P_REPEAT_MAX};
use nota_core::time::{LocalTime, Weekday};

use super::SEP;
use crate::backend::{DoneFilter, DueLabel, SeriesInfo, TaskFilter, TaskGroup};
use crate::http::percent_encode;

/// The list.
pub const NEW_TASK: &str = "New task";
pub const NO_TASKS: &str = "No tasks";
pub const NO_TASKS_MATCH: &str = "No task matches.";
pub const TASKS_NEWEST: &str = "by due date";
pub const TASK_FILTER_CLEAR: &str = "Show all tasks";
pub const SHOW_LISTED: &str = "Listed";
pub const SHOW_OPEN: &str = "Open";
pub const SHOW_DONE: &str = "All done";
pub const SHOW_LABEL: &str = "Show";
pub const GROUP_OVERDUE: &str = "OVERDUE";
pub const GROUP_TODAY: &str = "TODAY";
pub const GROUP_UPCOMING: &str = "UPCOMING";
pub const GROUP_NO_DATE: &str = "NO DATE";
pub const GROUP_DONE: &str = "DONE";
pub const MARK_HIGH: &str = "HIGH";
pub const MARK_URGENT: &str = "URGENT";
pub const MARK_NOW: &str = "DO NOW";
pub const MARK_REMINDER: &str = "REMINDER";
pub const MARK_MISSED: &str = "MISSED";
pub const MARK_REPEATS: &str = "repeats";

/// The names of the form's fields: the page writes them, the route reads them.
pub const F_TITLE: &str = "title";
pub const F_DESCRIPTION: &str = "description";
pub const F_DUE_DATE: &str = "due_date";
pub const F_DUE_TIME: &str = "due_time";
pub const F_PRIORITY: &str = "priority";
pub const F_PROJECT: &str = "project";
pub const F_TAG: &str = "tag";
pub const F_DONE: &str = "done";
pub const F_REMINDER_DATE: &str = "rem_date";
pub const F_REMINDER_TIME: &str = "rem_time";
pub const F_REMINDER_BEFORE: &str = "rem_before";
pub const F_REPEAT: &str = "repeat";
pub const F_EVERY: &str = "every";
pub const F_WEEKDAY: &str = "weekday";
pub const F_MONTH_DAY: &str = "month_day";
pub const F_UNTIL: &str = "until";
pub const F_CHANGED: &str = "changed";
pub const F_SCOPE: &str = "scope";
pub const F_BACK: &str = "back";
/// The values of `repeat` and of `scope`.
pub const CODE_NONE: &str = "none";
pub const CODE_DAYS: &str = "days";
pub const CODE_WEEKS: &str = "weeks";
pub const CODE_MONTH: &str = "month";
pub const CODE_TASK: &str = "task";
pub const CODE_SERIES: &str = "series";
/// The query of the list.
pub const Q_SHOW: &str = "show";
pub const Q_OPEN: &str = "open";
pub const Q_DONE: &str = "done";

/// The form.
pub const TASK_NEW_TITLE: &str = "New task";
pub const FIELD_TITLE: &str = "Title";
pub const FIELD_DESCRIPTION: &str = "Description";
pub const FIELD_DUE_DATE: &str = "Due date";
pub const FIELD_DUE_TIME: &str = "Due time";
pub const FIELD_PRIORITY: &str = "Priority";
pub const FIELD_PROJECT: &str = "Project";
pub const FIELD_TAGS: &str = "Tags";
pub const FIELD_STATE: &str = "State";
pub const STATE_OPEN: &str = "Open";
pub const STATE_DONE: &str = "Done";
pub const FIELD_REMINDERS: &str = "Reminders";
pub const REMINDER_HINT: &str =
    "A reminder is a date and a time, or a number of minutes before the due time. Leave a row empty to have none.";
pub const REMINDER_DATE: &str = "date";
pub const REMINDER_TIME: &str = "time";
pub const REMINDER_BEFORE: &str = "minutes before";
pub const FIELD_REPEAT: &str = "Repeat";
pub const FIELD_RULE: &str = "Rule";
pub const REPEAT_NONE: &str = "Does not repeat";
pub const REPEAT_DAYS: &str = "Every n days";
pub const REPEAT_WEEKS: &str = "Every n weeks";
pub const REPEAT_MONTH: &str = "Every month";
pub const REPEAT_EVERY: &str = "Every (days or weeks)";
pub const REPEAT_WEEKDAYS: &str = "On these weekdays (weeks)";
pub const REPEAT_MONTH_DAY: &str = "On the day of the month";
pub const REPEAT_UNTIL: &str = "Until (the last day)";
pub const REPEAT_HINT: &str = "A series needs a due date and an end date. Every instance is a task of its own; the first instance is the due date.";
pub const PRIORITY_NONE: &str = "0 none";
pub const PRIORITY_LOW: &str = "1 low";
pub const PRIORITY_MEDIUM: &str = "2 medium";
pub const PRIORITY_HIGH: &str = "3 high";
pub const PRIORITY_URGENT: &str = "4 urgent";
pub const PRIORITY_NOW: &str = "5 do now";
pub const CREATE_TASK: &str = "Create task";
pub const SAVE_TASK: &str = "Save";
pub const SAVE_THIS_TASK: &str = "Save this task";
pub const SAVE_SERIES: &str = "Save the series";
pub const SERIES_HINT: &str = "Saving the series changes every instance that is not done, to the fields above and the rule below; a task's own due date moves with the rule. Done instances stay.";
pub const SOURCE_PAGE: &str = "made on the page";
pub const SOURCE_DELETED: &str = "its memo was deleted";
pub const TASK_NOT_FOUND: &str = "This task is not in the list.";

/// `Changed since`: the task changed after the form was opened.
pub const CHANGED_SINCE_TITLE: &str = "Changed since";
pub const CHANGED_SINCE_TEXT: &str = "This task changed after you opened it, by a voice change, the device or another tab. Nothing was saved. The current values are below; check them and save again.";

/// Why the device took nothing (a bare failure: no card, a busy device, a failed write).
pub const NOT_TAKEN: &str =
    "Nothing was saved. The device could not take the change; try again in a moment.";

/// Why the device took nothing when the agenda is full: a new task,
/// event or project is refused, nothing old is dropped.
pub const AGENDA_FULL: &str =
    "Agenda full. Nothing was saved. Delete something you no longer need to make room, then try again.";

/// The delete confirmation.
pub const TASK_DELETE_TITLE: &str = "Delete task";
pub const TASK_DELETE_QUESTION: &str = "Delete this task? This cannot be undone.";
pub const TASK_DELETE_SERIES: &str = "The other tasks of its series stay.";

/// The messages after a redirect.
pub const MSG_TASK_SAVED: &str = "task-saved";
pub const MSG_TASK_DONE: &str = "task-done";
pub const MSG_TASK_REOPENED: &str = "task-reopened";
pub const MSG_TASK_DELETED: &str = "task-deleted";
pub const MSG_TASK_GONE: &str = "task-gone";
pub const NOTICE_TASK_SAVED: &str = "The task was saved.";
pub const NOTICE_TASK_DONE: &str = "The task is done.";
pub const NOTICE_TASK_REOPENED: &str = "The task is open again.";
pub const NOTICE_TASK_DELETED: &str = "The task was deleted.";
pub const NOTICE_TASK_GONE: &str = "That task is gone.";

/// Why a series was not made: the page says so before it asks the device.
pub const SERIES_KEEP_RULE: &str = "Pick a rule for the series, or save only this task.";
pub const SERIES_NEEDS_DATE: &str = "A series needs a due date: it is the first instance.";
pub const SERIES_NEEDS_END: &str = "A series needs an end date; without one nothing repeats.";
pub const SERIES_END_INVALID: &str = "The end date does not exist.";
pub const SERIES_END_BEFORE: &str = "The end date is before the first instance.";
pub const SERIES_NUMBER: &str = "The interval is a whole number from 1 to 999.";
pub const SERIES_MONTH_DAY: &str = "The day of the month is a number from 1 to 31.";
pub const SERIES_WEEKDAY: &str = "A weekday is Monday to Sunday.";

/// The group heading of the list.
pub const fn group_word(group: TaskGroup) -> &'static str {
    match group {
        TaskGroup::Overdue => GROUP_OVERDUE,
        TaskGroup::Today => GROUP_TODAY,
        TaskGroup::Upcoming => GROUP_UPCOMING,
        TaskGroup::NoDate => GROUP_NO_DATE,
        TaskGroup::Done => GROUP_DONE,
    }
}

/// The mark of a priority of 3 and above.
pub const fn priority_mark(priority: u8) -> Option<&'static str> {
    match priority {
        3 => Some(MARK_HIGH),
        4 => Some(MARK_URGENT),
        5 => Some(MARK_NOW),
        _ => None,
    }
}

/// The options of the priority select.
pub const PRIORITIES: [&str; 6] = [
    PRIORITY_NONE,
    PRIORITY_LOW,
    PRIORITY_MEDIUM,
    PRIORITY_HIGH,
    PRIORITY_URGENT,
    PRIORITY_NOW,
];

fn local_of(date: CivilDate) -> Option<LocalTime> {
    LocalTime::new(date.year(), date.month(), date.day(), 0, 0, 0)
}

/// `30 OCT`, or the ISO date for a day the formats cannot draw.
fn day_word(date: CivilDate) -> String {
    local_of(date).map_or_else(|| date.to_string(), |local| fmt_day(&local).to_uppercase())
}

/// `TODAY`, `14:30`, `FRI`, `30 OCT`: the due label of the device's list.
pub fn due_word(due: DueLabel) -> String {
    match due {
        DueLabel::None => String::new(),
        DueLabel::Today => GROUP_TODAY.to_string(),
        DueLabel::Time(minute) => fmt_minutes(minute),
        DueLabel::Weekday(day) => weekday_name(day).to_uppercase(),
        DueLabel::Date(date) => day_word(date),
    }
}

/// `Thu 12 Nov`: a series' end.
fn end_word(date: CivilDate) -> String {
    local_of(date).map_or_else(
        || date.to_string(),
        |local| nota_core::format::fmt_weekday_day(&local),
    )
}

/// `/tasks?page=2&project=Household&tag=home&show=open`, the filter kept.
pub fn tasks_link(page: usize, filter: &TaskFilter) -> String {
    let mut link = format!("/tasks?page={page}");
    if let Some(project) = &filter.project {
        link.push_str("&project=");
        link.push_str(&percent_encode(project));
    }
    if let Some(tag) = &filter.tag {
        link.push_str("&tag=");
        link.push_str(&percent_encode(tag));
    }
    match filter.done {
        DoneFilter::Listed => {}
        DoneFilter::Open => link.push_str(&format!("&{Q_SHOW}={Q_OPEN}")),
        DoneFilter::Done => link.push_str(&format!("&{Q_SHOW}={Q_DONE}")),
    }
    link
}

/// The link of the done filter's switch, the project and the tag kept, from page 1.
pub fn show_link(filter: &TaskFilter, done: DoneFilter) -> String {
    tasks_link(
        1,
        &TaskFilter {
            done,
            ..filter.clone()
        },
    )
}

/// `Reminder 2 date`.
pub fn reminder_label(slot: usize, part: &str) -> String {
    format!("Reminder {slot} {part}")
}

/// `4 OPEN`.
pub fn open_count(open: u32) -> String {
    fmt_counted(open, super::WORD_OPEN)
}

/// `from memo 48`.
pub fn from_memo(number: u32) -> String {
    format!(
        "{}{}",
        super::FROM_MEMO,
        nota_core::format::fmt_number(number)
    )
}

/// `Mon, Wed`.
fn weekdays_word(days: &[Weekday]) -> String {
    days.iter()
        .map(|&day| weekday_name(day))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `every 2 weeks on Mon, Wed`.
pub fn rule_word(rule: Rule) -> String {
    match rule {
        Rule::Days(1) | Rule::Days(0) => "every day".to_string(),
        Rule::Days(n) => format!("every {n} days"),
        Rule::Weeks { n, weekdays } => {
            let days: Vec<Weekday> = Weekday::ALL
                .into_iter()
                .filter(|&day| weekdays.contains(day))
                .collect();
            let every = if n <= 1 {
                "every week".to_string()
            } else {
                format!("every {n} weeks")
            };
            if days.is_empty() {
                every
            } else {
                format!("{every} on {}", weekdays_word(&days))
            }
        }
        Rule::MonthDay(day) => format!("every month on day {day}"),
    }
}

/// `Ref vk:42`: the external reference of a task or an event, read-only on its edit card.
pub fn reference_line(reference: &str) -> String {
    format!("Ref {reference}")
}

/// `Repeats every 2 weeks on Mon, Wed · until Thu 12 Nov · 3 open, 1 done`.
pub fn series_line(info: &SeriesInfo) -> String {
    format!(
        "Repeats {}{SEP}until {}{SEP}{} open, {} done",
        rule_word(info.rule),
        end_word(info.last),
        info.open,
        info.done
    )
}

/// The refusal of a series beyond the caps, with the numbers.
pub fn series_cap(count: usize, too_many: bool, too_far: bool) -> String {
    let mut text = String::new();
    if too_many {
        text.push_str(&format!(
            "This series would have more than {P_REPEAT_MAX} tasks (the most is {P_REPEAT_MAX}). "
        ));
    }
    if too_far {
        text.push_str(&format!(
            "Its end is more than {P_REPEAT_HORIZON_YEARS} years after its first task (the latest is {P_REPEAT_HORIZON_YEARS} years). "
        ));
    }
    if !too_many {
        text.push_str(&format!("It would have {count} tasks. "));
    }
    text.push_str("Nothing was made; shorten the series.");
    text
}

#[cfg(test)]
mod tests {
    use nota_core::agenda::series::WeekdaySet;

    use super::*;

    #[test]
    fn the_rule_in_words() {
        assert_eq!(rule_word(Rule::Days(1)), "every day");
        assert_eq!(rule_word(Rule::Days(3)), "every 3 days");
        assert_eq!(
            rule_word(Rule::Weeks {
                n: 2,
                weekdays: WeekdaySet::of(&[Weekday::Mon, Weekday::Wed]),
            }),
            "every 2 weeks on Mon, Wed"
        );
        assert_eq!(rule_word(Rule::MonthDay(31)), "every month on day 31");
    }

    #[test]
    fn the_cap_names_its_numbers() {
        let many = series_cap(101, true, false);
        assert!(many.contains("100") && !many.contains("It would have"));
        let far = series_cap(40, false, true);
        assert!(far.contains("2 years") && far.contains("40"));
    }
}
