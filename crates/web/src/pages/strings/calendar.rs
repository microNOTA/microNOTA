// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the calendar and the event form on the page: the week, the undated list, the form,
//! the delete confirmation and the notices. Part of [`super`] (re-exported there): the literal test
//! of `pages/mod.rs` reads the files of `pages/` and leaves this directory to the string table.

use nota_core::date::CivilDate;
use nota_core::format::{fmt_counted, fmt_minutes, month_name, weekday_name};

use super::WORD_EVENTS;

/// The week's page.
pub const CAL_TODAY: &str = "today";
pub const CAL_NOW: &str = "▶ = NOW";
pub const CAL_ALL_DAY: &str = "ALL DAY";
/// The band of the open tasks due that day, under ALL DAY.
pub const CAL_DUE: &str = "DUE";
/// Before the title of a DUE chip a pending reminder puts on that day.
pub const CAL_DUE_BELL: &str = "🔔 ";
/// Before the title of the part of a night event that continues from the day before.
pub const CAL_CONTINUED: &str = "↳ ";
pub const CAL_NEW_EVENT: &str = "New event";
pub const CAL_PREVIOUS: &str = "‹ Previous week";
pub const CAL_NEXT: &str = "Next week ›";
pub const CAL_THIS_WEEK: &str = "This week";
pub const CAL_EMPTY_WEEK: &str = "No events this week.";
pub const CAL_NO_CARD: &str = "The calendar is on the card. Put the card in to see it.";
pub const CAL_NO_CLOCK: &str =
    "The clock is not set, so this page cannot tell which week is this one. Set the clock on the memos page, or open a week by its code, for example /calendar?week=2026-W43.";
pub const CAL_MONTH_VIEW: &str = "Month view";
pub const CAL_WEEK_VIEW: &str = "Week view";
pub const CAL_PREVIOUS_MONTH: &str = "‹ Previous month";
pub const CAL_NEXT_MONTH: &str = "Next month ›";
pub const CAL_THIS_MONTH: &str = "This month";
pub const CAL_EMPTY_MONTH: &str = "No events this month.";
pub const CAL_UNDATED: &str = "UNDATED";
pub const CAL_UNDATED_NOTE: &str =
    "These events have no date, so they show on no day. Open one to give it a date.";

/// `7 EVENTS`, `1 EVENT`.
pub fn cal_count(events: u32) -> String {
    fmt_counted(events, WORD_EVENTS)
}

/// `Week 43`.
pub fn cal_week(number: u8) -> String {
    format!("Week {number}")
}

/// `MON 19 – SUN 25 OCT` (a week across two months names both: `MON 26 OCT – SUN 01 NOV`).
pub fn cal_range(first: CivilDate, last: CivilDate) -> String {
    let day = |date: CivilDate| {
        format!(
            "{} {:02}",
            weekday_name(date.weekday()).to_uppercase(),
            date.day()
        )
    };
    let month = |date: CivilDate| month_name(date.month()).to_uppercase();
    if first.month() == last.month() {
        format!("{} – {} {}", day(first), day(last), month(last))
    } else {
        format!(
            "{} {} – {} {}",
            day(first),
            month(first),
            day(last),
            month(last)
        )
    }
}

/// `OCTOBER 2026`: the month's title.
pub fn cal_month(first: CivilDate) -> String {
    format!(
        "{} {}",
        month_name(first.month()).to_uppercase(),
        first.year()
    )
}

/// `MON`: a column header of the month grid.
pub fn cal_weekday(date: CivilDate) -> String {
    weekday_name(date.weekday()).to_uppercase()
}

/// `MON 19`: a column header.
pub fn cal_head(date: CivilDate) -> String {
    format!(
        "{} {:02}",
        weekday_name(date.weekday()).to_uppercase(),
        date.day()
    )
}

/// The hover text of an event box: `09:00–10:00 Title`; a point in the day has its time only.
pub fn cal_box_title(start_min: u16, end_min: Option<u16>, title: &str) -> String {
    match end_min {
        Some(end) => format!("{}–{} {title}", fmt_minutes(start_min), fmt_minutes(end)),
        None => format!("{} {title}", fmt_minutes(start_min)),
    }
}

/// `and 12 more`: the undated list shows the first ones only.
pub fn cal_undated_more(more: u32) -> String {
    format!("and {more} more")
}

/// The form.
pub const EVENT_NEW: &str = "New event";
pub const EVENT_EDIT: &str = "Event";
pub const EVENT_SAVE: &str = "Save";
pub const EVENT_DELETE: &str = "Delete event";
pub const EVENT_NOT_FOUND: &str = "This event is not there any more.";
/// The event's `.ics`.
pub const EVENT_DOWNLOAD_ICS: &str = "Download .ics";
pub const EVENT_NO_ICS: &str = "This event has no date, so it has no calendar file.";

/// The file name of the download: `NOTA event 7.ics`.
pub fn event_ics_name(id: u32) -> String {
    format!("NOTA event {id}.ics")
}
/// The week's and the month's `.ics`.
pub const CAL_DOWNLOAD_WEEK_ICS: &str = "Week as .ics";
pub const CAL_DOWNLOAD_MONTH_ICS: &str = "Month as .ics";
pub const CAL_NO_ICS: &str = "There are no events in that span, so there is no calendar file.";

/// The path of the week's file.
pub fn cal_week_ics_path(week: &str) -> String {
    format!("/calendar.ics?week={week}")
}

/// The path of the month's file.
pub fn cal_month_ics_path(month: &str) -> String {
    format!("/calendar.ics?month={month}")
}

/// The file names of the downloads: `NOTA week 2026-W44.ics`, `NOTA month 2026-10.ics`.
pub fn cal_ics_name(span: &str, code: &str) -> String {
    format!("NOTA {span} {code}.ics")
}
pub const EVENT_FROM_MEMO: &str = "Made from ";
pub const FIELD_START_DATE: &str = "Starts on";
pub const FIELD_START_TIME: &str = "Starts at";
pub const FIELD_END_DATE: &str = "Ends on";
pub const FIELD_END_TIME: &str = "Ends at";
pub const FIELD_LENGTH: &str = "Or lasts (minutes)";
pub const FIELD_PLACE: &str = "Place";
pub const FIELD_PEOPLE: &str = "People (one per line)";
pub const FIELD_NOTES: &str = "Notes";
pub const HINT_START: &str =
    "Without a start date the event is undated; without a start time it lasts the whole day. An end needs a start; give an end or a length, not both.";
pub const HINT_REMINDERS: &str =
    "Minutes before the start (15), or a date and a time (2026-10-21 09:00). Empty removes a reminder; the last row is for a new one.";

/// What the form says when it was not saved.
pub const EVENT_CHANGED_SINCE: &str =
    "Changed since you opened this form: the event was edited meanwhile (by voice, on the device or in another tab). Nothing was overwritten; these are its current values.";
pub const EVENT_FAILED: &str = "The device could not save the event. Try again.";

/// The delete confirmation.
pub const EVENT_DELETE_TITLE: &str = "Delete event";
pub const EVENT_DELETE_QUESTION: &str = "Delete this event? This cannot be undone.";
pub const EVENT_DELETE_BUTTON: &str = "Delete";

/// `2026-10-21 09:00`, `2026-10-21` for an all-day event, `No date` for an undated one.
pub fn event_when(date: Option<&str>, time: Option<&str>) -> String {
    match (date, time) {
        (Some(date), Some(time)) => format!("{date} {time}"),
        (Some(date), None) => date.to_string(),
        (None, _) => "No date".to_string(),
    }
}

/// The messages after a redirect.
pub const MSG_EVENT_SAVED: &str = "event-saved";
pub const MSG_EVENT_DELETED: &str = "event-deleted";
pub const MSG_EVENT_GONE: &str = "event-gone";
pub const NOTICE_EVENT_SAVED: &str = "The event was saved.";
pub const NOTICE_EVENT_DELETED: &str = "The event was deleted.";
pub const NOTICE_EVENT_GONE: &str = "That event is already gone.";

/// The move endpoints: their form fields, the notices after a drop and
/// the undo bar. The undo's query keys are the contract between the redirect and the page.
pub const F_START: &str = "start";
pub const F_END: &str = "end";
pub const F_LENGTH: &str = "length";
pub const F_SEEN: &str = "seen";
pub const F_DATE: &str = "date";
pub const Q_UNDO: &str = "undo";
pub const Q_UNDO_ID: &str = "uid";
pub const Q_UNDO_START: &str = "ustart";
pub const Q_UNDO_END: &str = "uend";
pub const Q_UNDO_LENGTH: &str = "ulen";
pub const Q_UNDO_DATE: &str = "udate";
pub const Q_UNDO_SEEN: &str = "useen";
pub const UNDO_EVENT: &str = "e";
pub const UNDO_TASK: &str = "t";
pub const UNDO_MOVE: &str = "Undo move";
pub const MSG_EVENT_MOVED: &str = "event-moved";
pub const MSG_TASK_MOVED: &str = "task-moved";
pub const MSG_MOVE_UNDONE: &str = "move-undone";
pub const MSG_MOVE_INVALID: &str = "move-invalid";
pub const MSG_MOVE_CHANGED: &str = "move-changed";
pub const MSG_MOVE_FAILED: &str = "move-failed";
pub const NOTICE_EVENT_MOVED: &str = "The event was moved.";
pub const NOTICE_TASK_MOVED: &str = "The task was moved.";
pub const NOTICE_MOVE_UNDONE: &str = "The move was undone.";
pub const NOTICE_MOVE_INVALID: &str = "That is not a possible time. Nothing was moved.";
pub const NOTICE_MOVE_CHANGED: &str =
    "It changed since you looked (by voice, on the device or in another tab). Nothing was moved.";
pub const NOTICE_MOVE_FAILED: &str = "The device could not take the move. Try again.";

/// The attributes the week's script reads: on the grid its week's Monday
/// and the numbers of `K_DRAG_START` and `K_DRAG_STEP`; on a draggable link the move endpoint, the
/// stamp and the event's own start and end.
pub const A_MONDAY: &str = "data-monday";
pub const A_STEP: &str = "data-step";
pub const A_HOUR_PX: &str = "data-hour-px";
pub const A_START_PX: &str = "data-start-px";
pub const A_HOLD_MS: &str = "data-hold-ms";
pub const A_MOVE: &str = "data-move";
pub const A_SEEN: &str = "data-seen";
pub const A_START: &str = "data-start";
pub const A_END: &str = "data-end";
pub const A_LENGTH: &str = "data-length";
pub const A_RESIZE: &str = "data-resize";

/// The path an undo posts to.
pub fn move_event_path(id: u32) -> String {
    format!("/calendar/e/{id}/move")
}

pub fn move_task_path(id: u32) -> String {
    format!("/tasks/{id}/move")
}
