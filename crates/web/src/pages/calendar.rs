// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The calendar section: the week as day columns with the device's real events: an all-day band, timed events as boxes placed by
//! the hour (overlapping ones side by side), today's header inverted and a now-line in today's column; the undated events are a
//! separate list below the week and belong to no day. The month is a grid of weeks as rows with each date's titles or count, today
//! marked and the neighbours' days dimmed. Every title is generated or typed text and goes through [`Html::text`] only.
//!
//! `month_page` (`.mon` in `style.css`), `ics_link`; for the drag: `drag_attributes` on every draggable event link, the DUE band `due_band` with `a.tk` chips (`.cal.has-due`).

use nota_core::agenda::model::EventId;
use nota_core::agenda::screens::hours_of;
use nota_core::date::CivilDate;
use nota_core::format::fmt_entry_number;
use nota_core::params::{K_DRAG_START, K_DRAG_STEP};
use nota_core::view::DayEvent;

use super::strings::CalView;
use super::{layout, strings, Notice, Readouts, Section};
use crate::backend::{DragEnd, EventDrag, IsoWeek, Linked, MonthView, WeekView, YearMonth};
use crate::html::Html;

/// Pixels per hour of the grid (the style sheet's row height).
pub const HOUR_PX: u32 = 44;
/// Days in a week.
const DAYS: usize = 7;
/// A box shorter than this many minutes takes this much room beside the events it overlaps.
const MIN_SPAN: u16 = 30;
/// The grid's first row that holds an hour when there is no DUE band (row 1 is the header, row 2
/// the all-day band); with the band (row 3) every hour is one row lower.
const FIRST_HOUR_ROW: u32 = 3;

/// Today as the device's clock gives it: the date and the minute of the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Today {
    pub date: CivilDate,
    pub minute: u16,
}

/// The week `week` (`None`: the clock is not set and no week was asked for) with its events.
pub fn page(
    week: Option<IsoWeek>,
    view: &WeekView,
    today: Option<Today>,
    notice: Option<Notice>,
    readouts: &Readouts,
) -> Html {
    let mut main = Html::new();
    let shown = week.map_or(CalView::Default, CalView::Week);
    title(&mut main, week, view);
    actions(&mut main, week, today.is_some(), view.event_count());
    match week {
        Some(week) => grid(&mut main, week, view, today),
        None => {
            main.raw("<p class=\"note\">")
                .text(strings::CAL_NO_CLOCK)
                .raw("</p>");
        }
    }
    undated(&mut main, &view.undated, view.undated_total, shown);
    layout(
        Some(Section::Calendar),
        strings::NAV_CALENDAR,
        notice,
        readouts,
        &main,
    )
}

/// The month `month` with its events: the weeks as rows, each date with its
/// events' titles (a count when they are more than [`MONTH_TITLES`]), today marked and the
/// neighbouring months' days dimmed.
pub fn month_page(
    month: YearMonth,
    view: &MonthView,
    today: Option<Today>,
    notice: Option<Notice>,
    readouts: &Readouts,
) -> Html {
    let mut main = Html::new();
    let shown = CalView::Month(month);
    main.raw("<div class=\"ttl\"><h1>")
        .text(strings::NAV_CALENDAR)
        .raw("<small>")
        .text(&strings::cal_count(view.events))
        .raw("</small></h1><span class=\"lbl\"><span class=\"dim\">")
        .text(&strings::cal_month(month.first()))
        .raw("</span></span></div>");
    month_actions(&mut main, month, today, view.events);
    month_grid(&mut main, month, view, today);
    if view.events == 0 {
        main.raw("<p class=\"dim\">")
            .text(strings::CAL_EMPTY_MONTH)
            .raw("</p>");
    }
    undated(&mut main, &view.undated, view.undated_total, shown);
    layout(
        Some(Section::Calendar),
        strings::NAV_CALENDAR,
        notice,
        readouts,
        &main,
    )
}

/// The calendar without its card: nothing to show, but the section stays.
pub fn no_card(notice: Option<Notice>, readouts: &Readouts) -> Html {
    let mut main = Html::new();
    main.raw("<div class=\"ttl\"><h1>")
        .text(strings::NAV_CALENDAR)
        .raw("</h1></div><p class=\"note\">")
        .text(strings::CAL_NO_CARD)
        .raw("</p>");
    layout(
        Some(Section::Calendar),
        strings::NAV_CALENDAR,
        notice,
        readouts,
        &main,
    )
}

fn title(main: &mut Html, week: Option<IsoWeek>, view: &WeekView) {
    main.raw("<div class=\"ttl\"><h1>")
        .text(strings::NAV_CALENDAR)
        .raw("<small>")
        .text(&strings::cal_count(view.event_count()))
        .raw("</small></h1><span class=\"lbl\"><span class=\"dim\">");
    if let Some(week) = week {
        if let (Some(first), Some(last)) = (week.day(0), week.day(DAYS - 1)) {
            main.text(&strings::cal_range(first, last));
        }
    }
    main.raw("</span></span></div>");
}

/// The week's neighbours and the button of a new event.
fn actions(main: &mut Html, week: Option<IsoWeek>, clock: bool, events: u32) {
    main.raw("<nav class=\"pager\">");
    if let Some(week) = week {
        match week.previous() {
            Some(previous) => {
                main.raw("<a href=\"/calendar?week=")
                    .text(&previous.code())
                    .raw("\" rel=\"prev\">")
                    .text(strings::CAL_PREVIOUS)
                    .raw("</a>");
            }
            None => {
                main.raw("<span></span>");
            }
        }
        main.raw("<span>")
            .text(&strings::cal_week(week.number().1))
            .raw("</span>");
        if clock {
            main.raw("<a href=\"/calendar\">")
                .text(strings::CAL_THIS_WEEK)
                .raw("</a>");
        }
        if let Some(month) = week.day(3).and_then(YearMonth::containing) {
            month_link(main, month, strings::CAL_MONTH_VIEW);
        }
        match week.next() {
            Some(next) => {
                main.raw("<a href=\"/calendar?week=")
                    .text(&next.code())
                    .raw("\" rel=\"next\">")
                    .text(strings::CAL_NEXT)
                    .raw("</a>");
            }
            None => {
                main.raw("<span></span>");
            }
        }
        if events > 0 {
            ics_link(
                main,
                &strings::cal_week_ics_path(&week.code()),
                strings::CAL_DOWNLOAD_WEEK_ICS,
            );
        }
    }
    main.raw("<a class=\"button\" href=\"/events/new\">")
        .text(strings::CAL_NEW_EVENT)
        .raw("</a></nav>");
}

/// The link of a span's calendar file, shown only for a span that has events.
fn ics_link(main: &mut Html, path: &str, text: &str) {
    main.raw("<a href=\"")
        .text(path)
        .raw("\">")
        .text(text)
        .raw("</a>");
}

/// A link to `month`; `text` is what it says.
fn month_link(main: &mut Html, month: YearMonth, text: &str) {
    main.raw("<a href=\"/calendar?month=")
        .text(&month.code())
        .raw("\">")
        .text(text)
        .raw("</a>");
}

/// The link of a date (or a count) to its week.
fn week_href(main: &mut Html, date: CivilDate, open: &'static str) {
    main.raw(open);
    if let Some(week) = IsoWeek::containing(date) {
        main.text(&week.code());
    }
    main.raw("\">");
}

/// The month's neighbours, the way to the week view and the button of a new event.
fn month_actions(main: &mut Html, month: YearMonth, today: Option<Today>, events: u32) {
    main.raw("<nav class=\"pager\">");
    match month.previous() {
        Some(previous) => month_link(main, previous, strings::CAL_PREVIOUS_MONTH),
        None => {
            main.raw("<span></span>");
        }
    }
    if let Some(today) = today {
        if let Some(this) = YearMonth::containing(today.date) {
            month_link(main, this, strings::CAL_THIS_MONTH);
        }
    }
    let in_week = today.map(|t| t.date).filter(|&date| month.contains(date));
    if let Some(week) = IsoWeek::containing(in_week.unwrap_or(month.first())) {
        main.raw("<a href=\"/calendar?week=")
            .text(&week.code())
            .raw("\">")
            .text(strings::CAL_WEEK_VIEW)
            .raw("</a>");
    }
    match month.next() {
        Some(next) => month_link(main, next, strings::CAL_NEXT_MONTH),
        None => {
            main.raw("<span></span>");
        }
    }
    if events > 0 {
        ics_link(
            main,
            &strings::cal_month_ics_path(&month.code()),
            strings::CAL_DOWNLOAD_MONTH_ICS,
        );
    }
    main.raw("<a class=\"button\" href=\"/events/new\">")
        .text(strings::CAL_NEW_EVENT)
        .raw("</a></nav>");
}

/// The grid: the weekday names, then a cell per date, row by row.
fn month_grid(main: &mut Html, month: YearMonth, view: &MonthView, today: Option<Today>) {
    let shown = CalView::Month(month);
    main.raw("<div class=\"mon\">");
    for date in view.days.iter().take(DAYS) {
        main.raw("<div class=\"h\">")
            .text(&strings::cal_weekday(date.date))
            .raw("</div>");
    }
    for day in &view.days {
        let is_today = today.is_some_and(|t| t.date == day.date);
        main.raw("<div class=\"d");
        if !month.contains(day.date) {
            main.raw(" out");
        }
        if is_today {
            main.raw(" today");
        }
        main.raw("\">");
        week_href(main, day.date, "<a class=\"dn\" href=\"/calendar?week=");
        main.display(day.date.day()).raw("</a>");
        if day.count > 0 && day.events.is_empty() {
            week_href(main, day.date, "<a class=\"more\" href=\"/calendar?week=");
            main.text(&strings::cal_count(day.count)).raw("</a>");
        }
        for event in &day.events {
            event_link(main, event, None, None, shown);
        }
        main.raw("</div>");
    }
    main.raw("</div>");
}

/// Minutes to pixels from the top of the grid.
fn px(minutes: u16) -> u32 {
    u32::from(minutes) * HOUR_PX / 60
}

fn grid(main: &mut Html, week: IsoWeek, view: &WeekView, today: Option<Today>) {
    let shown = CalView::Week(week);
    let everything: Vec<DayEvent> = view.days.iter().flatten().cloned().collect();
    let (first_hour, last_hour) = hours_of(&everything);
    let top_min = u16::from(first_hour) * 60;
    let has_due = view.due.iter().any(|day| !day.is_empty());
    let first_row = FIRST_HOUR_ROW + u32::from(has_due);
    main.raw("<div class=\"cal")
        .raw(if has_due { " has-due" } else { "" })
        .raw("\" style=\"--rows:")
        .display(last_hour - first_hour)
        .raw("\"")
        .attr(strings::A_MONDAY, week.monday())
        .attr(strings::A_STEP, K_DRAG_STEP.get() / 60_000)
        .attr(strings::A_HOUR_PX, HOUR_PX)
        .attr(strings::A_START_PX, K_DRAG_START.px)
        .attr(strings::A_HOLD_MS, K_DRAG_START.hold.get())
        .raw("><div class=\"h\"></div>");
    let dates: Vec<Option<CivilDate>> = (0..DAYS).map(|index| week.day(index)).collect();
    for date in &dates {
        let is_today = date.is_some() && today.map(|t| t.date) == *date;
        main.raw(if is_today {
            "<div class=\"h today\" title=\""
        } else {
            "<div class=\"h\" title=\""
        })
        .text(if is_today { strings::CAL_TODAY } else { "" })
        .raw("\">")
        .text(&date.map_or_else(String::new, strings::cal_head))
        .raw("</div>");
    }
    main.raw("<div class=\"ad k\">")
        .text(strings::CAL_ALL_DAY)
        .raw("</div>");
    for (index, events) in view.days.iter().enumerate() {
        main.raw("<div class=\"ad\" style=\"grid-column:")
            .display(index + 2)
            .raw("\">");
        for event in events.iter().filter(|event| event.all_day) {
            event_link(main, event, None, drag_of(view, event), shown);
        }
        main.raw("</div>");
    }
    if has_due {
        due_band(main, view);
    }
    for hour in first_hour..last_hour {
        main.raw("<div class=\"hr\" style=\"grid-row:")
            .display(first_row + u32::from(hour - first_hour))
            .raw("\">")
            .text(&fmt_entry_number(u32::from(hour)))
            .raw("</div>");
    }
    for (index, events) in view.days.iter().enumerate() {
        main.raw("<div class=\"day\" style=\"grid-column:")
            .display(index + 2)
            .raw("\">");
        let timed: Vec<&DayEvent> = events.iter().filter(|event| !event.all_day).collect();
        for (event, (lane, lanes)) in timed.iter().zip(lanes(&timed)) {
            timed_box(
                main,
                event,
                (top_min, lane, lanes),
                drag_of(view, event),
                shown,
            );
        }
        let now = today
            .filter(|t| dates[index] == Some(t.date))
            .map(|t| t.minute)
            .filter(|&minute| (top_min..=u16::from(last_hour) * 60).contains(&minute));
        if let Some(now) = now {
            main.raw("<div class=\"now\" style=\"top:")
                .display(px(now - top_min))
                .raw("px\" title=\"")
                .text(&nota_core::format::fmt_minutes(now))
                .raw("\"></div>");
        }
        main.raw("</div>");
    }
    main.raw("</div>");
    if today.is_some_and(|t| dates.contains(&Some(t.date))) {
        main.raw("<div class=\"chips lbl dim\"><span>")
            .text(strings::CAL_NOW)
            .raw("</span></div>");
    }
    if view.event_count() == 0 {
        main.raw("<p class=\"dim\">")
            .text(strings::CAL_EMPTY_WEEK)
            .raw("</p>");
    }
}

/// The DUE band: a chip per open task on that day (its due day or a reminder's, the bell on the latter). A tap opens the task's card; a
/// drag to another day's cell moves its due date.
fn due_band(main: &mut Html, view: &WeekView) {
    main.raw("<div class=\"due k\">")
        .text(strings::CAL_DUE)
        .raw("</div>");
    for (index, tasks) in view.due.iter().enumerate() {
        main.raw("<div class=\"due\" style=\"grid-column:")
            .display(index + 2)
            .raw("\">");
        for task in tasks {
            main.raw("<a class=\"tk\" href=\"")
                .text(&strings::task_card_link(task.id))
                .raw("\" title=\"")
                .text(&task.title)
                .raw("\"")
                .attr(strings::A_MOVE, strings::move_task_path(task.id.get()))
                .attr(strings::A_SEEN, task.changed.get())
                .raw(">");
            if task.bell {
                main.text(strings::CAL_DUE_BELL);
            }
            main.text(&task.title).raw("</a>");
        }
        main.raw("</div>");
    }
}

/// The drag data of `event`, if the view has any.
fn drag_of<'a>(view: &'a WeekView, event: &DayEvent) -> Option<&'a EventDrag> {
    view.drags.iter().find(|drag| drag.id == event.id)
}

/// Where a timed box stands in its day column: pixels from the top, its height, and its lane.
struct Place {
    top: u32,
    height: u32,
    left: usize,
    width: usize,
}

/// A link to the event: a box in its day column, or a chip of the all-day band (`place` = `None`).
/// With `drag` the link carries what the script needs to move it: the endpoint, the
/// stamp, the event's own start and end, and `data-resize` when its bottom edge is this part's.
fn event_link(
    main: &mut Html,
    event: &DayEvent,
    place: Option<Place>,
    drag: Option<&EventDrag>,
    shown: CalView,
) {
    let hover = if event.all_day {
        event.title.clone()
    } else {
        strings::cal_box_title(
            event.start_min,
            (!event.point).then_some(event.end_min),
            &event.title,
        )
    };
    // The part of a night event that continues from the day before: the same link,
    // the same event and so the same move as the first part.
    let continued = place.is_some() && event.began_before;
    main.raw("<a class=\"ev")
        .raw(if event.point { " pt" } else { "" })
        .raw(if continued { " cont" } else { "" })
        .raw("\" href=\"")
        .text(&shown.edit_link(event.id))
        .raw("\" title=\"")
        .text(&hover)
        .raw("\"");
    if let Some(drag) = drag {
        drag_attributes(main, drag, place.is_some() && !event.ends_after);
    }
    if let Some(place) = place {
        main.raw(" style=\"top:")
            .display(place.top)
            .raw("px;height:")
            .display(place.height)
            .raw("px;left:calc(")
            .display(place.left)
            .raw("% + 2px);width:calc(")
            .display(place.width)
            .raw("% - 4px);right:auto\"");
    }
    main.raw(">");
    if continued {
        main.text(strings::CAL_CONTINUED);
    }
    main.text(&event.title).raw("</a>");
}

/// The attributes of a draggable event link; `holds_end` is whether this part of the event is the
/// one that ends it, so its bottom edge may be dragged.
fn drag_attributes(main: &mut Html, drag: &EventDrag, holds_end: bool) {
    main.attr(strings::A_MOVE, strings::move_event_path(drag.id.get()))
        .attr(strings::A_SEEN, drag.changed.get())
        .attr(strings::A_START, &drag.start);
    match &drag.end {
        DragEnd::Point => {}
        DragEnd::Length(minutes) => {
            main.attr(strings::A_LENGTH, minutes);
        }
        DragEnd::Until(end) => {
            main.attr(strings::A_END, end);
        }
    }
    if drag.resizable && holds_end {
        main.attr(strings::A_RESIZE, "");
    }
}

fn timed_box(
    main: &mut Html,
    event: &DayEvent,
    (top_min, lane, lanes): (u16, usize, usize),
    drag: Option<&EventDrag>,
    shown: CalView,
) {
    let width = 100 / lanes.max(1);
    let place = Place {
        top: px(event.start_min - top_min),
        height: px(event.end_min - event.start_min),
        left: lane * width,
        width,
    };
    event_link(main, event, Some(place), drag, shown);
}

/// Side-by-side places for the timed events of a day, in their order of start: the lane of each
/// and the number of lanes of the group of events that overlap one another. A point in the day
/// takes `MIN_SPAN` minutes of room.
fn lanes(events: &[&DayEvent]) -> Vec<(usize, usize)> {
    let mut placed = vec![(0, 0); events.len()];
    let mut group_from = 0;
    let mut group_end = 0;
    let mut lane_ends: Vec<u16> = Vec::new();
    for (at, event) in events.iter().enumerate() {
        let end = event.end_min.max(event.start_min + MIN_SPAN);
        if at > 0 && event.start_min >= group_end {
            for entry in &mut placed[group_from..at] {
                entry.1 = lane_ends.len();
            }
            group_from = at;
            group_end = 0;
            lane_ends.clear();
        }
        let lane = lane_ends
            .iter()
            .position(|&lane_end| lane_end <= event.start_min)
            .unwrap_or(lane_ends.len());
        match lane_ends.get_mut(lane) {
            Some(lane_end) => *lane_end = end,
            None => lane_ends.push(end),
        }
        group_end = group_end.max(end);
        placed[at].0 = lane;
    }
    for entry in &mut placed[group_from..] {
        entry.1 = lane_ends.len();
    }
    placed
}

/// The events without a start date, apart from the weeks.
fn undated(main: &mut Html, list: &[Linked<EventId>], total: u32, shown: CalView) {
    if list.is_empty() {
        return;
    }
    main.raw("<section class=\"sec\"><div class=\"lbl\"><span>")
        .text(strings::CAL_UNDATED)
        .raw("</span><span>")
        .text(&strings::cal_count(total))
        .raw("</span></div><p class=\"dim\">")
        .text(strings::CAL_UNDATED_NOTE)
        .raw("</p><ul class=\"bul\">");
    for event in list {
        main.raw("<li><a href=\"")
            .text(&shown.edit_link(event.id))
            .raw("\">")
            .text(&event.title)
            .raw("</a></li>");
    }
    main.raw("</ul>");
    let shown = u32::try_from(list.len()).unwrap_or(u32::MAX);
    if total > shown {
        main.raw("<p class=\"dim\">")
            .text(&strings::cal_undated_more(total - shown))
            .raw("</p>");
    }
    main.raw("</section>");
}

#[cfg(test)]
mod tests {
    use nota_core::agenda::model::EventId;

    use super::*;

    fn event(start_min: u16, end_min: u16) -> DayEvent {
        DayEvent {
            id: EventId::new(1).expect("id"),
            title: String::new(),
            all_day: false,
            start_min,
            end_min,
            point: false,
            began_before: false,
            ends_after: false,
        }
    }

    fn lanes_of(spans: &[(u16, u16)]) -> Vec<(usize, usize)> {
        let events: Vec<DayEvent> = spans.iter().map(|&(a, b)| event(a, b)).collect();
        let refs: Vec<&DayEvent> = events.iter().collect();
        lanes(&refs)
    }

    #[test]
    fn events_that_do_not_overlap_take_the_whole_column() {
        assert_eq!(
            lanes_of(&[(540, 600), (600, 660), (720, 780)]),
            [(0, 1), (0, 1), (0, 1)]
        );
        assert!(lanes_of(&[]).is_empty());
    }

    #[test]
    fn overlapping_events_stand_side_by_side_and_a_gap_ends_the_group() {
        assert_eq!(
            lanes_of(&[(540, 660), (600, 720), (630, 650), (800, 860)]),
            [(0, 3), (1, 3), (2, 3), (0, 1)]
        );
        // The first lane is free again for the third event; two lanes are enough.
        assert_eq!(
            lanes_of(&[(540, 600), (570, 660), (600, 700)]),
            [(0, 2), (1, 2), (0, 2)]
        );
    }

    #[test]
    fn a_point_in_the_day_makes_room_for_a_label() {
        // The point (10:00-10:01) overlaps the block that starts 20 minutes later.
        assert_eq!(lanes_of(&[(600, 601), (620, 700)]), [(0, 2), (1, 2)]);
    }
}
