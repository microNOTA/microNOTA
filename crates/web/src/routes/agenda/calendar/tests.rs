// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use nota_core::agenda::edit::EventForm;
use nota_core::agenda::journal::{EndRow, ReminderSpecRow};
use nota_core::agenda::model::{EventId, TaskId};

use super::*;
use crate::backend::WebBackend;
use crate::fake::{blank_task, FakeBackend};
use crate::http::percent_encode;
use crate::pages::strings;
use crate::routes::test_http::{get, post, request, Answer};

const SAME: &str = "Sec-Fetch-Site: same-origin\r\n";
const CROSS: &str = "Sec-Fetch-Site: cross-site\r\n";
/// Hostile generated text: every place the page shows some must escape it.
const HOSTILE: &str = "<script>alert(1)</script>";

fn event_id(n: u32) -> EventId {
    EventId::new(n).expect("event id")
}

fn assert_redirect(answer: &Answer, location: &str) {
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(answer.header("location"), Some(location));
}

/// A form with a title, a start date and a start time.
fn form(title: &str, date: Option<&str>, time: Option<&str>) -> EventForm {
    EventForm {
        title: title.to_string(),
        start_date: date.map(str::to_string),
        start_time: time.map(str::to_string),
        end: EndRow::Point,
        place: String::new(),
        people: Vec::new(),
        notes: String::new(),
        reminders: Vec::new(),
    }
}

fn with_length(mut form: EventForm, minutes: u32) -> EventForm {
    form.end = EndRow::Length(minutes);
    form
}

fn add(fake: &FakeBackend, form: EventForm) -> u32 {
    fake.add_event(form).expect("event added").get()
}

/// The urlencoded body of the pairs.
fn body(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(name, value)| format!("{name}={}", percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn stamp_of_event(fake: &FakeBackend, n: u32) -> i64 {
    fake.event_detail(event_id(n)).expect("event").changed.get()
}

/// The markup of one day column of the week.
fn day_column(html: &str, column: usize) -> String {
    let marker = format!("<div class=\"day\" style=\"grid-column:{column}\">");
    let start = html.find(&marker).expect("day column");
    let rest = &html[start + marker.len()..];
    let end = rest.find("<div class=\"day\"").unwrap_or(rest.len());
    rest[..end].to_string()
}

/// Posts an event form as the page does.
fn post_form(fake: &FakeBackend, target: &str, pairs: &[(&str, &str)]) -> Answer {
    post(fake, target, SAME, &body(pairs))
}

fn new_event_pairs(title: &str) -> Vec<(&str, &str)> {
    vec![
        ("title", title),
        ("start_date", "2026-10-21"),
        ("start_time", "09:30"),
    ]
}

// ---- the week -------------------------------------------------------------------------------

#[test]
fn the_week_shows_the_real_events_the_band_the_now_line_and_today() {
    let fake = FakeBackend::new(3);
    let dentist = add(
        &fake,
        with_length(form("Dentist", Some("2026-10-21"), Some("10:00")), 60),
    );
    let conference = add(&fake, form("Conference", Some("2026-10-22"), None));
    let call = add(&fake, form("Call Anna", Some("2026-10-21"), Some("14:00")));
    let answer = get(&fake, "/calendar");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("<h1>calendar<small>3 EVENTS</small></h1>"));
    assert!(html.contains("MON 19 – SUN 25 OCT"));
    assert!(html.contains("<div class=\"h today\" title=\"today\">WED 21</div>"));
    assert!(html.contains("<div class=\"h\" title=\"\">MON 19</div>"));
    assert!(html.contains("<div class=\"h\" title=\"\">SUN 25</div>"));
    assert!(html.contains("<div class=\"ad k\">ALL DAY</div>"));
    // Thursday is column 5: the all-day band holds the conference.
    assert!(html.contains(&format!(
        "<div class=\"ad\" style=\"grid-column:5\"><a class=\"ev\" href=\"/calendar?week=2026-W43&amp;edit={conference}\" title=\"Conference\" data-move=\"/calendar/e/{conference}/move\" data-seen=\"{}\" data-start=\"2026-10-22\">Conference</a></div>",
        stamp_of_event(&fake, conference)
    )));
    // Wednesday is column 4: 10:00 is 88 px below 08:00, an hour is 44 px.
    let wednesday = day_column(&html, 4);
    assert!(wednesday.contains(&format!(
        "<a class=\"ev\" href=\"/calendar?week=2026-W43&amp;edit={dentist}\" title=\"10:00–11:00 Dentist\" data-move=\"/calendar/e/{dentist}/move\" data-seen=\"{}\" data-start=\"2026-10-21T10:00\" data-length=\"60\" data-resize=\"\" style=\"top:88px;height:44px;left:calc(0% + 2px);width:calc(100% - 4px);right:auto\">Dentist</a>",
        stamp_of_event(&fake, dentist)
    )));
    // A point in the day is a mark with its time only.
    assert!(wednesday.contains(&format!(
        "<a class=\"ev pt\" href=\"/calendar?week=2026-W43&amp;edit={call}\" title=\"14:00 Call Anna\""
    )));
    // The now-line: 14:13 in the fake's zone, in today's column only.
    assert!(wednesday.contains("<div class=\"now\" style=\"top:273px\" title=\"14:13\"></div>"));
    assert_eq!(html.matches("class=\"now\"").count(), 1);
    assert!(html.contains("▶ = NOW"));
    assert!(html.contains("href=\"/calendar?week=2026-W42\" rel=\"prev\""));
    assert!(html.contains("href=\"/calendar?week=2026-W44\" rel=\"next\""));
    assert!(html.contains("Week 43"));
    assert!(html.contains("<a class=\"button\" href=\"/events/new\">New event</a>"));
}

#[test]
fn the_now_line_stays_inside_the_hours_shown() {
    let fake = FakeBackend::new(1);
    // 22:00 in the fake's zone is after the default grid (08 to 18).
    fake.set_clock_state(Some(nota_core::time::UnixSecs::new(1_792_612_800)));
    assert!(!get(&fake, "/calendar").text().contains("class=\"now\""));
    // An event in the evening widens the grid, and the line is there.
    add(
        &fake,
        with_length(form("Late", Some("2026-10-21"), Some("21:00")), 90),
    );
    assert!(get(&fake, "/calendar")
        .text()
        .contains("<div class=\"now\" style=\"top:"));
}

#[test]
fn overlapping_events_stand_side_by_side() {
    let fake = FakeBackend::new(1);
    add(
        &fake,
        with_length(form("One", Some("2026-10-20"), Some("10:00")), 120),
    );
    add(
        &fake,
        with_length(form("Two", Some("2026-10-20"), Some("11:00")), 60),
    );
    let html = get(&fake, "/calendar").text();
    let tuesday = day_column(&html, 3);
    assert!(tuesday.contains("left:calc(0% + 2px);width:calc(50% - 4px)"));
    assert!(tuesday.contains("left:calc(50% + 2px);width:calc(50% - 4px)"));
}

#[test]
fn the_grid_widens_to_the_hours_of_the_events() {
    let fake = FakeBackend::new(1);
    add(
        &fake,
        with_length(form("Early", Some("2026-10-20"), Some("06:30")), 30),
    );
    add(
        &fake,
        with_length(form("Late", Some("2026-10-20"), Some("19:30")), 90),
    );
    let html = get(&fake, "/calendar").text();
    // 06 to 21: fifteen hour rows; the labels run 06 … 20.
    assert!(html.contains("style=\"--rows:15\""));
    assert!(html.contains("<div class=\"hr\" style=\"grid-row:3\">06</div>"));
    assert!(html.contains("<div class=\"hr\" style=\"grid-row:17\">20</div>"));
    assert!(!html.contains(">21</div>"));
}

/// The opening tag of the first event box in `column` that has `class_part`.
fn box_tag(column: &str, class_part: &str) -> String {
    let at = column
        .find(&format!("<a class=\"ev{class_part}"))
        .expect("box");
    column[at..].split('>').next().expect("tag").to_string()
}

/// What a drag needs of a box: its link and every `data-` attribute but `data-resize`, which only
/// the part that ends the event has.
fn drag_part(tag: &str) -> Vec<&str> {
    tag.split('"')
        .zip(tag.split('"').skip(1))
        .filter(|(before, _)| before.ends_with("href=") || before.contains("data-"))
        .filter(|(before, _)| !before.contains("data-resize"))
        .map(|(_, value)| value)
        .collect()
}

#[test]
fn an_event_past_midnight_is_two_blocks_and_the_week_shows_the_night() {
    let fake = FakeBackend::new(1);
    // Tuesday 22:30 to Wednesday 01:00.
    let id = add(
        &fake,
        with_length(form("Night shift", Some("2026-10-20"), Some("22:30")), 150),
    );
    let html = get(&fake, "/calendar").text();
    // The grid runs from 00 to 24 for the two parts.
    assert!(html.contains("style=\"--rows:24\""));
    assert!(html.contains("<div class=\"hr\" style=\"grid-row:3\">00</div>"));
    assert!(html.contains("<div class=\"hr\" style=\"grid-row:26\">23</div>"));
    // Tuesday (column 3): 22:30 to midnight, 990 px down, an hour and a half high, not continued.
    let tuesday = day_column(&html, 3);
    let first = box_tag(&tuesday, "");
    assert!(
        first.contains("title=\"22:30–00:00 Night shift\""),
        "{first}"
    );
    assert!(first.contains("style=\"top:990px;height:66px;"), "{first}");
    assert!(!first.contains("cont"), "{first}");
    assert!(tuesday.contains(">Night shift</a>"));
    // Wednesday (column 4): midnight to 01:00 at the top, marked continued, with the title.
    let wednesday = day_column(&html, 4);
    let second = box_tag(&wednesday, " cont");
    assert!(second.contains("style=\"top:0px;height:44px;"), "{second}");
    assert!(wednesday.contains(">↳ Night shift</a>"));
    assert_eq!(html.matches("class=\"ev cont\"").count(), 1);
    // Either part leads to the one event and carries what a drag reads of it.
    let link = format!("href=\"/calendar?week=2026-W43&amp;edit={id}\"");
    assert!(first.contains(&link) && second.contains(&link));
    assert_eq!(drag_part(&first), drag_part(&second));
    assert!(!drag_part(&first).is_empty());
    // Only the part that holds the end has a bottom edge to drag.
    assert!(!first.contains("data-resize") && second.contains("data-resize"));
}

#[test]
fn a_night_event_of_the_week_before_continues_at_the_top_of_monday() {
    let fake = FakeBackend::new(1);
    // Sunday 18 October 23:00 to Monday 01:00.
    let id = add(
        &fake,
        with_length(form("Vigil", Some("2026-10-18"), Some("23:00")), 120),
    );
    let html = get(&fake, "/calendar?week=2026-W43").text();
    // Only the hour 00 is added to the default 08 to 18 in this week.
    assert!(html.contains("style=\"--rows:18\""));
    assert!(html.contains("<div class=\"hr\" style=\"grid-row:3\">00</div>"));
    let monday = day_column(&html, 2);
    assert!(box_tag(&monday, " cont").contains(&format!("edit={id}")));
    assert!(monday.contains(">↳ Vigil</a>"));
    // The week it began in shows the first part only, and still down to midnight.
    let before = get(&fake, "/calendar?week=2026-W42").text();
    assert!(before.contains("style=\"--rows:16\""), "08 to 24");
    assert!(!before.contains("class=\"ev cont\""));
    assert!(day_column(&before, 8).contains("title=\"23:00–00:00 Vigil\""));
}

#[test]
fn the_default_range_stays_for_a_week_without_a_night() {
    let fake = FakeBackend::new(1);
    // Ends at midnight exactly: no second block, the grid reaches 24 and no further down in the morning.
    add(
        &fake,
        with_length(form("Late film", Some("2026-10-20"), Some("22:00")), 120),
    );
    let html = get(&fake, "/calendar").text();
    assert!(html.contains("style=\"--rows:16\""), "08 to 24");
    assert!(!html.contains("class=\"ev cont\""));
    assert!(!html.contains("↳"));
    // An ordinary week keeps 08 to 18.
    let ordinary = FakeBackend::new(1);
    add(
        &ordinary,
        with_length(form("Dentist", Some("2026-10-21"), Some("10:00")), 60),
    );
    let html = get(&ordinary, "/calendar").text();
    assert!(html.contains("style=\"--rows:10\""));
    assert!(!html.contains("↳"));
}

#[test]
fn a_hostile_title_is_escaped_in_the_continued_block_too() {
    let fake = FakeBackend::new(1);
    add(
        &fake,
        with_length(form(HOSTILE, Some("2026-10-20"), Some("23:00")), 120),
    );
    let html = get(&fake, "/calendar").text();
    assert!(!html.contains("<script>alert"));
    assert!(day_column(&html, 4).contains(">↳ &lt;script&gt;alert(1)&lt;/script&gt;</a>"));
}

#[test]
fn another_week_is_asked_for_by_its_iso_name() {
    let fake = FakeBackend::new(1);
    add(&fake, form("Alpha", Some("2026-10-21"), Some("10:00")));
    let other = add(&fake, form("Beta", Some("2026-10-27"), Some("10:00")));
    let html = get(&fake, "/calendar?week=2026-W44").text();
    assert!(html.contains("MON 26 OCT – SUN 01 NOV"));
    assert!(html.contains(&format!(
        "href=\"/calendar?week=2026-W44&amp;edit={other}\""
    )));
    assert!(!html.contains("Alpha"));
    assert!(!html.contains("class=\"now\""), "now is in week 43");
    assert!(!html.contains("h today"));
    assert!(html.contains("<a href=\"/calendar\">This week</a>"));
    assert!(html.contains("href=\"/calendar?week=2026-W43\" rel=\"prev\""));
    // The year turns inside a week: 2026-W53 runs from 28 December to 3 January.
    let html = get(&fake, "/calendar?week=2026-W53").text();
    assert!(html.contains("MON 28 DEC – SUN 03 JAN"));
    assert!(html.contains("href=\"/calendar?week=2027-W01\" rel=\"next\""));
}

#[test]
fn a_week_that_does_not_exist_is_a_bad_request() {
    let fake = FakeBackend::new(1);
    for bad in [
        "2026-W54",
        "2026-W00",
        "2025-W53",
        "2026-43",
        "abc",
        "2026-W4",
        "",
        "2026-W43x",
    ] {
        let answer = get(&fake, &format!("/calendar?week={bad}"));
        assert_eq!(answer.code, 400, "{bad:?}");
    }
}

#[test]
fn a_trip_shows_on_each_day_it_covers_and_counts_once() {
    let fake = FakeBackend::new(1);
    let mut trip = form("Trip", Some("2026-10-19"), None);
    trip.end = EndRow::Until {
        date: "2026-10-21".to_string(),
        time: None,
    };
    let id = add(&fake, trip);
    let html = get(&fake, "/calendar").text();
    assert!(html.contains("<small>1 EVENTS</small>"), "{html}");
    for column in [2, 3, 4] {
        let band = format!(
            "<div class=\"ad\" style=\"grid-column:{column}\"><a class=\"ev\" href=\"/calendar?week=2026-W43&amp;edit={id}\""
        );
        assert!(html.contains(&band), "column {column}");
    }
    assert!(!html.contains("<div class=\"ad\" style=\"grid-column:5\"><a"));
}

#[test]
fn the_weekend_is_part_of_the_week() {
    let fake = FakeBackend::new(1);
    let id = add(&fake, form("Brunch", Some("2026-10-24"), Some("11:00")));
    let html = get(&fake, "/calendar").text();
    assert!(
        day_column(&html, 7).contains(&format!("href=\"/calendar?week=2026-W43&amp;edit={id}\""))
    );
    assert!(html.contains("SAT 24"));
}

#[test]
fn an_empty_week_says_so() {
    let fake = FakeBackend::new(1);
    let html = get(&fake, "/calendar").text();
    assert!(html.contains("<small>0 EVENTS</small>"));
    assert!(html.contains("No events this week."));
    assert!(!html.contains("UNDATED"));
}

#[test]
fn undated_events_are_listed_apart_and_on_no_day() {
    let fake = FakeBackend::new(1);
    let dated = add(&fake, form("Dated", Some("2026-10-21"), Some("10:00")));
    let first = add(&fake, form("Undated one", None, None));
    let second = add(&fake, form("Undated two", None, None));
    let html = get(&fake, "/calendar").text();
    assert!(
        html.contains("<small>1 EVENTS</small>"),
        "the week counts dated events"
    );
    let (grid, list) = html.split_once("UNDATED").expect("the undated section");
    assert!(grid.contains(&format!(
        "href=\"/calendar?week=2026-W43&amp;edit={dated}\""
    )));
    assert!(!grid.contains("Undated"), "{grid}");
    // Newest first.
    let two = list
        .find(&format!(
            "href=\"/calendar?week=2026-W43&amp;edit={second}\""
        ))
        .expect("second");
    let one = list
        .find(&format!(
            "href=\"/calendar?week=2026-W43&amp;edit={first}\""
        ))
        .expect("first");
    assert!(two < one);
    assert!(list.contains("<span>2 EVENTS</span>"));
    assert!(list.contains("they show on no day") || list.contains("show on no day"));
    // The list is on every week.
    let other = get(&fake, "/calendar?week=2027-W10").text();
    assert!(other.contains("Undated one"));
}

#[test]
fn a_long_undated_list_is_cut_and_says_how_many_are_left() {
    let fake = FakeBackend::new(1);
    for n in 0..55 {
        add(&fake, form(&format!("Loose {n}"), None, None));
    }
    let html = get(&fake, "/calendar").text();
    assert!(html.contains("<span>55 EVENTS</span>"));
    assert_eq!(
        html.matches("<li><a href=\"/calendar?week=2026-W43&amp;edit=")
            .count(),
        50
    );
    assert!(html.contains("and 5 more"));
}

#[test]
fn without_a_clock_the_page_cannot_name_this_week() {
    let fake = FakeBackend::new(1);
    add(&fake, form("Loose", None, None));
    add(&fake, form("Dated", Some("2026-10-21"), Some("10:00")));
    fake.set_clock_state(None);
    let html = get(&fake, "/calendar").text();
    assert!(html.contains("The clock is not set"));
    assert!(!html.contains("class=\"cal\""));
    assert!(html.contains("Loose"), "the undated list still works");
    assert!(html.contains("href=\"/events/new\""));
    // A week by name still shows, without today or a now-line.
    let html = get(&fake, "/calendar?week=2026-W43").text();
    assert!(html.contains("class=\"cal\""));
    assert!(!html.contains("h today"));
    assert!(!html.contains("class=\"now\""));
    assert!(!html.contains(">This week<"));
}

#[test]
fn without_the_card_the_calendar_says_so() {
    let fake = FakeBackend::new(1);
    fake.set_card(false);
    let answer = get(&fake, "/calendar");
    assert_eq!(answer.code, 200);
    assert!(answer.text().contains("Put the card in"));
    assert_eq!(get(&fake, "/e/1").code, 503);
}

// ---- the month -----------------------------------------------------------------

/// The markup of the month's cell for `date` (`2026-10-21`), up to the next cell.
fn month_cell(html: &str, number: u32, out: bool) -> String {
    let at = html.find("class=\"mon\"").expect("the month grid");
    let grid = &html[at..];
    let mut cells = grid.split("<div class=\"d");
    cells.next();
    cells
        .map(|cell| format!("<div class=\"d{cell}"))
        .find(|cell| {
            let dimmed = cell.starts_with("<div class=\"d out");
            dimmed == out && cell.contains(&format!(">{number}</a>"))
        })
        .expect("cell")
}

fn cells_of(html: &str) -> usize {
    html.matches("<div class=\"d\"").count()
        + html.matches("<div class=\"d out").count()
        + html.matches("<div class=\"d today").count()
}

#[test]
fn the_month_shows_titles_today_the_neighbours_dimmed_and_links_to_weeks() {
    let fake = FakeBackend::new(3);
    let dentist = add(
        &fake,
        with_length(form("Dentist", Some("2026-10-21"), Some("10:00")), 60),
    );
    let conference = add(&fake, form("Conference", Some("2026-10-22"), None));
    let november = add(
        &fake,
        form("November one", Some("2026-11-01"), Some("09:00")),
    );
    add(
        &fake,
        form("November two", Some("2026-11-02"), Some("09:00")),
    );
    let answer = get(&fake, "/calendar?month=2026-10");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    // The 1st of November is in the grid but not in the month: two events.
    assert!(
        html.contains("<h1>calendar<small>2 EVENTS</small></h1>"),
        "{html}"
    );
    assert!(html.contains("OCT 2026"));
    for name in ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"] {
        assert!(
            html.contains(&format!("<div class=\"h\">{name}</div>")),
            "{name}"
        );
    }
    // October 2026 starts on a Thursday and ends on a Saturday: five rows.
    assert_eq!(cells_of(&html), 35);
    let today = month_cell(&html, 21, false);
    assert!(today.starts_with(
        "<div class=\"d today\"><a class=\"dn\" href=\"/calendar?week=2026-W43\">21</a>"
    ));
    assert!(today.contains(&format!(
        "<a class=\"ev\" href=\"/calendar?month=2026-10&amp;edit={dentist}\" title=\"10:00–11:00 Dentist\">Dentist</a>"
    )));
    assert_eq!(html.matches("<div class=\"d today\"").count(), 1);
    // An all-day event shows its title.
    assert!(month_cell(&html, 22, false).contains(&format!(
        "<a class=\"ev\" href=\"/calendar?month=2026-10&amp;edit={conference}\" title=\"Conference\">Conference</a>"
    )));
    // The neighbours' days are dimmed and link to their own weeks; their events show too.
    let before = month_cell(&html, 28, true);
    assert!(before.starts_with(
        "<div class=\"d out\"><a class=\"dn\" href=\"/calendar?week=2026-W40\">28</a>"
    ));
    assert!(month_cell(&html, 1, true).contains(&format!(
        "href=\"/calendar?month=2026-10&amp;edit={november}\""
    )));
    assert!(
        !html.contains("November two"),
        "the 2nd of November is out of the grid"
    );
    // The month's own days are not dimmed, and the date of the 1st of October is one of them.
    assert!(month_cell(&html, 1, false).contains("href=\"/calendar?week=2026-W40\""));
    // Paging, the week view and the way back to this month.
    assert!(html.contains("<a href=\"/calendar?month=2026-09\">‹ Previous month</a>"));
    assert!(html.contains("<a href=\"/calendar?month=2026-11\">Next month ›</a>"));
    assert!(html.contains("<a href=\"/calendar?month=2026-10\">This month</a>"));
    assert!(html.contains("<a href=\"/calendar?week=2026-W43\">Week view</a>"));
    assert!(html.contains("href=\"/events/new\""));
    // No script of its own: the one `app.js` of every page, no inline code.
    assert_eq!(html.matches("<script").count(), 1);
    assert!(!html.contains("<script>"));
}

#[test]
fn a_busy_date_shows_its_count_and_links_to_its_week() {
    let fake = FakeBackend::new(1);
    for n in 0..3 {
        add(
            &fake,
            form(&format!("Three {n}"), Some("2026-10-14"), Some("10:00")),
        );
    }
    for n in 0..4 {
        add(
            &fake,
            form(&format!("Four {n}"), Some("2026-10-15"), Some("10:00")),
        );
    }
    let html = get(&fake, "/calendar?month=2026-10").text();
    // Three fit by title; four do not and say how many there are.
    let fits = month_cell(&html, 14, false);
    assert_eq!(fits.matches("<a class=\"ev").count(), 3);
    assert!(!fits.contains("class=\"more\""));
    let busy = month_cell(&html, 15, false);
    assert!(!busy.contains("Four"), "{busy}");
    assert!(busy.contains("<a class=\"more\" href=\"/calendar?week=2026-W42\">4 EVENTS</a>"));
    assert!(html.contains("<small>7 EVENTS</small>"));
}

#[test]
fn a_trip_shows_on_each_date_and_counts_once_in_the_month() {
    let fake = FakeBackend::new(1);
    let mut trip = form("Trip", Some("2026-10-29"), None);
    trip.end = EndRow::Until {
        date: "2026-11-02".to_string(),
        time: None,
    };
    let id = add(&fake, trip);
    let html = get(&fake, "/calendar?month=2026-10").text();
    assert!(html.contains("<small>1 EVENTS</small>"), "{html}");
    for number in [29, 30, 31] {
        assert!(month_cell(&html, number, false)
            .contains(&format!("href=\"/calendar?month=2026-10&amp;edit={id}\"")));
    }
    assert!(month_cell(&html, 1, true)
        .contains(&format!("href=\"/calendar?month=2026-10&amp;edit={id}\"")));
    assert!(!month_cell(&html, 28, false).contains("class=\"ev\""));
}

#[test]
fn a_month_has_five_or_six_weeks_and_a_february_four() {
    let fake = FakeBackend::new(1);
    let rows = |month: &str| {
        let answer = get(&fake, &format!("/calendar?month={month}"));
        assert_eq!(answer.code, 200, "{month}");
        cells_of(&answer.text()) / 7
    };
    assert_eq!(rows("2026-10"), 5);
    // August 2026 starts on a Saturday and has 31 days: six rows.
    assert_eq!(rows("2026-08"), 6);
    // February 2027 starts on a Monday and has 28 days: exactly four rows, nothing dimmed.
    assert_eq!(rows("2027-02"), 4);
    let html = get(&fake, "/calendar?month=2027-02").text();
    assert!(!html.contains("<div class=\"d out"));
    let august = get(&fake, "/calendar?month=2026-08").text();
    assert_eq!(august.matches("<div class=\"d out").count(), 11);
    assert!(
        august.contains("href=\"/calendar?week=2026-W36\">06</a>") || august.contains(">6</a>")
    );
}

#[test]
fn a_leap_february_has_a_29th_that_is_not_dimmed() {
    let fake = FakeBackend::new(1);
    let id = add(&fake, form("Leap day", Some("2028-02-29"), Some("12:00")));
    let html = get(&fake, "/calendar?month=2028-02").text();
    assert!(month_cell(&html, 29, false)
        .contains(&format!("href=\"/calendar?month=2028-02&amp;edit={id}\"")));
    // 29 February 2028 is a Tuesday: the grid runs 31 January to 5 March, five rows.
    assert_eq!(cells_of(&html), 35);
    assert_eq!(html.matches("<div class=\"d out").count(), 6);
    assert!(html.contains("FEB 2028"));
    assert!(html.contains("<a href=\"/calendar?month=2028-03\">Next month ›</a>"));
    // The common year has none.
    let html = get(&fake, "/calendar?month=2027-02").text();
    assert!(!html.contains(">29</a>"));
    assert!(html.contains("<a href=\"/calendar?month=2027-03\">Next month ›</a>"));
}

#[test]
fn the_year_turns_between_december_and_january() {
    let fake = FakeBackend::new(1);
    let id = add(&fake, form("New Year", Some("2026-12-31"), Some("23:00")));
    let december = get(&fake, "/calendar?month=2026-12").text();
    assert!(december.contains("<a href=\"/calendar?month=2026-11\">‹ Previous month</a>"));
    assert!(december.contains("<a href=\"/calendar?month=2027-01\">Next month ›</a>"));
    assert!(month_cell(&december, 31, false)
        .contains(&format!("href=\"/calendar?month=2026-12&amp;edit={id}\"")));
    let january = get(&fake, "/calendar?month=2027-01").text();
    assert!(january.contains("<a href=\"/calendar?month=2026-12\">‹ Previous month</a>"));
    assert!(january.contains("<a href=\"/calendar?month=2027-02\">Next month ›</a>"));
    // 1 January 2027 is a Friday: the grid starts on Monday 28 December, in week 53 of 2026.
    assert!(month_cell(&january, 31, true)
        .contains(&format!("href=\"/calendar?month=2027-01&amp;edit={id}\"")));
    assert!(january.contains("href=\"/calendar?week=2026-W53\">28</a>"));
    assert!(january.contains("JAN 2027"));
    // The event is counted by the month it is in, not by the neighbour's grid.
    assert!(january.contains("<small>0 EVENTS</small>"));
    assert!(december.contains("<small>1 EVENTS</small>"));
}

#[test]
fn without_a_clock_the_month_has_no_today_and_still_pages() {
    let fake = FakeBackend::new(1);
    add(&fake, form("Dentist", Some("2026-10-21"), Some("10:00")));
    add(&fake, form("Loose", None, None));
    fake.set_clock_state(None);
    let answer = get(&fake, "/calendar?month=2026-10");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("class=\"mon\""));
    assert!(!html.contains("<div class=\"d today"));
    assert!(!html.contains(">This month<"));
    assert!(html.contains("Dentist"));
    assert!(html.contains("<a href=\"/calendar?month=2026-11\">Next month ›</a>"));
    // The week view link goes to the week of the month's first day.
    assert!(html.contains("<a href=\"/calendar?week=2026-W40\">Week view</a>"));
    assert!(html.contains("Loose"), "the undated list stays");
    // Without a month the bare address still cannot name this week.
    assert!(get(&fake, "/calendar")
        .text()
        .contains("The clock is not set"));
}

#[test]
fn another_month_has_no_today_and_the_week_stays_the_default() {
    let fake = FakeBackend::new(1);
    let html = get(&fake, "/calendar?month=2026-11").text();
    assert!(!html.contains("<div class=\"d today"));
    assert!(html.contains("<a href=\"/calendar?month=2026-10\">This month</a>"));
    // Week view of the first of the month, as today is not in the month.
    assert!(html.contains("<a href=\"/calendar?week=2026-W44\">Week view</a>"));
    assert!(html.contains("No events this month."));
    let week = get(&fake, "/calendar").text();
    assert!(week.contains("class=\"cal\""));
    assert!(!week.contains("class=\"mon\""));
    assert!(week.contains("<a href=\"/calendar?month=2026-10\">Month view</a>"));
    // A week across a month's end links to the month of its Thursday.
    let week = get(&fake, "/calendar?week=2026-W53").text();
    assert!(week.contains("<a href=\"/calendar?month=2026-12\">Month view</a>"));
    let week = get(&fake, "/calendar?week=2026-W01").text();
    assert!(week.contains("<a href=\"/calendar?month=2026-01\">Month view</a>"));
    // A week beside a month is ignored.
    assert!(get(&fake, "/calendar?month=2026-10&week=2026-W01")
        .text()
        .contains("class=\"mon\""));
}

#[test]
fn undated_events_stay_in_their_list_under_the_month() {
    let fake = FakeBackend::new(1);
    let loose = add(&fake, form("Loose one", None, None));
    let html = get(&fake, "/calendar?month=2026-10").text();
    assert!(html.contains("UNDATED"));
    assert!(html.contains(&format!(
        "<li><a href=\"/calendar?month=2026-10&amp;edit={loose}\">Loose one</a></li>"
    )));
    assert!(html.contains("<small>0 EVENTS</small>"));
    let (grid, list) = html.split_once("UNDATED").expect("list");
    assert!(!grid.contains("Loose"));
    assert!(list.contains("Loose one"));
}

#[test]
fn a_month_that_does_not_exist_is_a_bad_request() {
    let fake = FakeBackend::new(1);
    for bad in [
        "", "2026", "2026-13", "2026-00", "2026-1", "2026-100", "26-10", "2026/10", "abc",
        "2026-1x", "+026-10", "2026-10 ", "1969-12",
        // The grid of January 1970 starts in December 1969, the one of December 9999 ends in 10000.
        "1970-01", "9999-12",
    ] {
        let answer = get(&fake, &format!("/calendar?month={}", percent_encode(bad)));
        assert_eq!(answer.code, 400, "{bad:?}");
    }
    assert_eq!(get(&fake, "/calendar?month=1970-02").code, 200);
    assert_eq!(get(&fake, "/calendar?month=9999-11").code, 200);
    // At the edge there is no month to page to: a blank, not a broken link.
    let html = get(&fake, "/calendar?month=1970-02").text();
    assert!(!html.contains("Previous month"));
    let html = get(&fake, "/calendar?month=9999-11").text();
    assert!(!html.contains("Next month"));
}

#[test]
fn without_the_card_the_month_says_so() {
    let fake = FakeBackend::new(1);
    fake.set_card(false);
    let answer = get(&fake, "/calendar?month=2026-10");
    assert_eq!(answer.code, 200);
    assert!(answer.text().contains("Put the card in"));
}

#[test]
fn the_month_escapes_generated_text() {
    let fake = FakeBackend::new(1);
    add(&fake, form(HOSTILE, Some("2026-10-21"), Some("10:00")));
    add(&fake, form(HOSTILE, Some("2026-10-22"), None));
    add(&fake, form(HOSTILE, None, None));
    let html = get(&fake, "/calendar?month=2026-10").text();
    assert!(!html.contains("<script>alert"), "{html}");
    // The box, its hover text, the all-day chip and the undated list.
    assert!(
        html.matches("&lt;script&gt;alert(1)&lt;/script&gt;")
            .count()
            >= 5
    );
}

// ---- the form: a new event ------------------------------------------------------------------

#[test]
fn the_new_form_is_empty_and_has_no_stamp() {
    let fake = FakeBackend::new(1);
    let answer = get(&fake, "/events/new");
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("<form method=\"post\" class=\"fields\" action=\"/events/new\">"));
    for name in [
        "title",
        "start_date",
        "start_time",
        "end_date",
        "end_time",
        "length",
        "place",
        "people",
        "notes",
        "rem0",
    ] {
        assert!(html.contains(&format!("name=\"{name}\"")), "{name}");
    }
    assert!(!html.contains("name=\"changed\""));
    assert!(!html.contains("/delete"));
}

#[test]
fn a_new_event_is_saved_on_the_device_and_the_week_shows_it() {
    let fake = FakeBackend::new(1);
    let answer = post_form(
        &fake,
        "/events/new",
        &[
            ("title", "  Dentist  "),
            ("start_date", "2026-10-21"),
            ("start_time", "09:30"),
            ("end_date", ""),
            ("end_time", ""),
            ("length", "45"),
            ("place", "Main Street 4"),
            ("people", "Anna\r\n\r\nBen\r\n"),
            ("notes", "Bring the card\r\nand the x-rays"),
            ("rem0", "15"),
            ("rem1", ""),
            ("rem2", "2026-10-21 08:00"),
        ],
    );
    assert_redirect(&answer, "/calendar?week=2026-W43&msg=event-saved");
    assert_eq!(fake.event_count(), 1);
    let saved = fake.event_detail(event_id(1)).expect("event").form;
    assert_eq!(saved.title, "Dentist");
    assert_eq!(saved.start_date.as_deref(), Some("2026-10-21"));
    assert_eq!(saved.start_time.as_deref(), Some("09:30"));
    assert!(saved.end == EndRow::Length(45));
    assert_eq!(saved.place, "Main Street 4");
    assert_eq!(saved.people, ["Anna", "Ben"]);
    assert_eq!(saved.notes, "Bring the card\nand the x-rays");
    assert_eq!(saved.reminders.len(), 2);
    assert!(saved.reminders[0].spec == ReminderSpecRow::Before(15));
    let week = get(&fake, "/calendar?msg=event-saved").text();
    assert!(week.contains("The event was saved."));
    assert!(week.contains("title=\"09:30–10:15 Dentist\""));
}

#[test]
fn a_new_undated_event_goes_back_to_the_calendar_without_a_week() {
    let fake = FakeBackend::new(1);
    let answer = post_form(&fake, "/events/new", &[("title", "Someday")]);
    assert_redirect(&answer, "/calendar?msg=event-saved");
    assert!(get(&fake, "/calendar").text().contains("Someday"));
}

#[test]
fn a_refused_form_comes_back_with_what_was_typed_and_the_reason() {
    let fake = FakeBackend::new(1);
    let cases: [(&[(&str, &str)], &str); 8] = [
        (
            &[("title", "  "), ("place", "Kept place")],
            "Not saved: the title is empty.",
        ),
        (
            &[
                ("title", "A"),
                ("start_date", "2026-02-30"),
                ("place", "Kept place"),
            ],
            "Not saved: that date does not exist.",
        ),
        (
            &[
                ("title", "A"),
                ("start_date", "2026-10-21"),
                ("start_time", "25:61"),
            ],
            "Not saved: that time of day does not exist.",
        ),
        (
            &[("title", "A"), ("start_time", "09:00")],
            "Not saved: a time of day needs a date.",
        ),
        (
            &[
                ("title", "A"),
                ("start_date", "2026-10-21"),
                ("start_time", "09:00"),
                ("end_date", "2026-10-21"),
                ("end_time", "08:00"),
            ],
            "Not saved: the end must be after the start.",
        ),
        (
            &[("title", "A"), ("end_date", "2026-10-21")],
            "Not saved: the end must be after the start.",
        ),
        (
            &[
                ("title", "A"),
                ("start_date", "2026-10-21"),
                ("end_date", "2026-10-22"),
                ("length", "30"),
            ],
            "Not saved: the end must be after the start.",
        ),
        (
            &[
                ("title", "A"),
                ("start_date", "2026-10-21"),
                ("rem0", "soon"),
            ],
            "Not saved: that time of day does not exist.",
        ),
    ];
    for (pairs, reason) in cases {
        let answer = post_form(&fake, "/events/new", pairs);
        assert_eq!(answer.code, 400, "{reason}");
        let html = answer.text();
        assert!(html.contains(reason), "{reason}: {html}");
        for (name, value) in pairs.iter().filter(|(name, _)| *name == "place") {
            assert!(
                html.contains(&format!("name=\"{name}\" type=\"text\" value=\"{value}\"")),
                "typed {value:?}"
            );
        }
    }
    assert_eq!(fake.event_count(), 0, "nothing was saved");
}

#[test]
fn a_text_that_is_too_long_is_refused_with_the_numbers() {
    let fake = FakeBackend::new(1);
    let long = "x".repeat(2_001);
    let answer = post_form(&fake, "/events/new", &[("title", "A"), ("notes", &long)]);
    assert_eq!(answer.code, 400);
    assert!(answer
        .text()
        .contains("Not saved: the text has 2001 characters; at most 2000 are allowed."));
}

#[test]
fn notes_of_2000_characters_are_saved_not_refused_with_413() {
    let fake = FakeBackend::new(1);
    let text = "Bring the card and the x-rays, then ask about the bill. "
        .chars()
        .cycle()
        .take(2_000)
        .collect::<String>();
    let pairs = [("title", "Dentist"), ("notes", text.as_str())];
    // Percent-encoded it is more than the old 2 KiB limit and within 8 KiB.
    let size = body(&pairs).len();
    assert!(size > 2 * 1024 && size <= 8 * 1024, "{size}");
    let answer = post_form(&fake, "/events/new", &pairs);
    assert_eq!(answer.code, 303, "{}", answer.head);
    assert_eq!(
        fake.event_detail(event_id(1)).expect("event").form.notes,
        text
    );
}

#[test]
fn a_device_that_cannot_save_says_so_and_keeps_the_form() {
    let fake = FakeBackend::new(1);
    fake.set_edit_reply(Some(EditOutcome::Failed));
    let answer = post_form(
        &fake,
        "/events/new",
        &[("title", "Kept title"), ("start_date", "2026-10-21")],
    );
    assert_eq!(answer.code, 503);
    let html = answer.text();
    assert!(html.contains("The device could not save the event."));
    assert!(html.contains("value=\"Kept title\""));
    assert_eq!(fake.event_count(), 0);
}

#[test]
fn a_form_shown_again_has_one_empty_reminder_row_not_one_more_each_time() {
    let fake = FakeBackend::new(1);
    fake.set_edit_reply(Some(EditOutcome::Failed));
    let mut pairs = vec![
        ("title", "Kept title"),
        ("start_date", "2026-10-21"),
        ("rem0", ""),
    ];
    for _ in 0..3 {
        let html = post_form(&fake, "/events/new", &pairs).text();
        assert_eq!(html.matches("name=\"rem").count(), 1, "{html}");
    }
    pairs.extend([("rem1", "15"), ("rem2", ""), ("rem3", "")]);
    let html = post_form(&fake, "/events/new", &pairs).text();
    assert_eq!(html.matches("name=\"rem").count(), 3, "two rows, one empty");
    assert!(html.contains("name=\"rem1\" type=\"text\" value=\"15\""));
}

#[test]
fn a_full_agenda_says_so_and_keeps_the_event_form() {
    let fake = FakeBackend::new(1);
    fake.set_edit_reply(Some(EditOutcome::Full));
    let answer = post_form(
        &fake,
        "/events/new",
        &[("title", "Kept title"), ("start_date", "2026-10-21")],
    );
    assert_eq!(answer.code, 503);
    let html = answer.text();
    assert!(html.contains(strings::AGENDA_FULL));
    assert!(!html.contains("The device could not save the event."));
    assert!(html.contains("value=\"Kept title\""));
    assert_eq!(fake.event_count(), 0);
}

// ---- the form: one event --------------------------------------------------------------------

fn full_event(fake: &FakeBackend) -> u32 {
    let mut full = form("Dentist", Some("2026-10-21"), Some("09:30"));
    full.end = EndRow::Until {
        date: "2026-10-21".to_string(),
        time: Some("10:15".to_string()),
    };
    full.place = "Main Street 4".to_string();
    full.people = vec!["Anna".to_string(), "Ben".to_string()];
    full.notes = "Bring the card".to_string();
    full.reminders = vec![nota_core::agenda::journal::ReminderRow {
        spec: ReminderSpecRow::Before(10),
        state: nota_core::agenda::journal::ReminderStateRow::Pending,
        o: false,
    }];
    add(fake, full)
}

#[test]
fn the_form_of_an_event_shows_its_values_and_its_stamp() {
    let fake = FakeBackend::new(1);
    let id = full_event(&fake);
    let answer = get(&fake, &format!("/e/{id}"));
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains(&format!("action=\"/e/{id}\"")));
    assert!(html.contains(&format!(
        "<input type=\"hidden\" name=\"changed\" value=\"{}\">",
        stamp_of_event(&fake, id)
    )));
    assert!(html.contains("name=\"title\" type=\"text\" required value=\"Dentist\""));
    assert!(html.contains("name=\"start_date\" type=\"date\" value=\"2026-10-21\""));
    assert!(html.contains("name=\"start_time\" type=\"time\" value=\"09:30\""));
    assert!(html.contains("name=\"end_date\" type=\"date\" value=\"2026-10-21\""));
    assert!(html.contains("name=\"end_time\" type=\"time\" value=\"10:15\""));
    assert!(html.contains("name=\"place\" type=\"text\" value=\"Main Street 4\""));
    assert!(html.contains("rows=\"3\">Anna\nBen</textarea>"));
    assert!(html.contains("rows=\"4\">Bring the card</textarea>"));
    assert!(html.contains("name=\"rem0\" type=\"text\" value=\"10\""));
    assert!(
        html.contains("name=\"rem1\" type=\"text\" value=\"\""),
        "a row for a new one"
    );
    assert!(html.contains(&format!("href=\"/e/{id}/delete\"")));
    assert!(html.contains("href=\"/calendar?week=2026-W43\">Cancel</a>"));
}

#[test]
fn an_event_is_saved_with_its_stamp_and_the_stamp_rises() {
    let fake = FakeBackend::new(1);
    let id = full_event(&fake);
    let stamp = stamp_of_event(&fake, id);
    let answer = post_form(
        &fake,
        &format!("/e/{id}"),
        &[
            ("changed", &stamp.to_string()),
            ("title", "Dentist (moved)"),
            ("start_date", "2026-10-28"),
            ("start_time", "11:00"),
            ("end_date", ""),
            ("end_time", ""),
            ("length", ""),
            ("place", ""),
            ("people", "Anna"),
            ("notes", ""),
            ("rem0", "10"),
        ],
    );
    assert_redirect(&answer, "/calendar?week=2026-W44&msg=event-saved");
    let saved = fake.event_detail(event_id(id)).expect("event");
    assert_eq!(saved.form.title, "Dentist (moved)");
    assert_eq!(saved.form.start_date.as_deref(), Some("2026-10-28"));
    assert!(saved.form.end == EndRow::Point);
    assert_eq!(saved.form.people, ["Anna"]);
    assert!(saved.changed.get() > stamp);
}

#[test]
fn a_save_after_a_change_is_refused_and_shows_the_current_values() {
    let fake = FakeBackend::new(1);
    let id = full_event(&fake);
    let stale = stamp_of_event(&fake, id);
    fake.touch_event(event_id(id));
    let current = stamp_of_event(&fake, id);
    assert!(current > stale);
    let answer = post_form(
        &fake,
        &format!("/e/{id}"),
        &[
            ("changed", &stale.to_string()),
            ("title", "Typed over it"),
            ("start_date", "2026-10-21"),
        ],
    );
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("Changed since you opened this form"));
    assert!(html.contains("value=\"Dentist\""), "the current title");
    assert!(!html.contains("Typed over it"));
    assert!(html.contains(&format!("name=\"changed\" value=\"{current}\"")));
    assert_eq!(
        fake.event_detail(event_id(id)).expect("event").form.title,
        "Dentist"
    );
    // Saving the form that came back works.
    let again = post_form(
        &fake,
        &format!("/e/{id}"),
        &[
            ("changed", &current.to_string()),
            ("title", "Typed again"),
            ("start_date", "2026-10-21"),
        ],
    );
    assert_eq!(again.code, 303);
    assert_eq!(
        fake.event_detail(event_id(id)).expect("event").form.title,
        "Typed again"
    );
}

#[test]
fn an_invalid_edit_keeps_the_typed_values_and_the_stamp_it_saw() {
    let fake = FakeBackend::new(1);
    let id = full_event(&fake);
    let stamp = stamp_of_event(&fake, id);
    let answer = post_form(
        &fake,
        &format!("/e/{id}"),
        &[
            ("changed", &stamp.to_string()),
            ("title", ""),
            ("place", "Typed place"),
        ],
    );
    assert_eq!(answer.code, 400);
    let html = answer.text();
    assert!(html.contains("Not saved: the title is empty."));
    assert!(html.contains("value=\"Typed place\""));
    assert!(html.contains(&format!("name=\"changed\" value=\"{stamp}\"")));
    assert_eq!(stamp_of_event(&fake, id), stamp);
}

#[test]
fn every_post_needs_a_readable_stamp() {
    let fake = FakeBackend::new(1);
    let id = full_event(&fake);
    for pairs in [
        vec![("title", "No stamp")],
        vec![("changed", ""), ("title", "Empty")],
        vec![("changed", "abc"), ("title", "Letters")],
        vec![("changed", "-5"), ("title", "Negative")],
        vec![("changed", "99999999999999999999"), ("title", "Huge")],
    ] {
        assert_eq!(
            post_form(&fake, &format!("/e/{id}"), &pairs).code,
            400,
            "{pairs:?}"
        );
        assert_eq!(
            post_form(&fake, &format!("/e/{id}/delete"), &pairs).code,
            400,
            "{pairs:?}"
        );
    }
    assert_eq!(
        fake.edit_count(),
        1,
        "only the event's own creation reached the device"
    );
}

#[test]
fn an_event_that_is_gone_is_a_404_and_a_post_sends_the_calendar() {
    let fake = FakeBackend::new(1);
    for target in ["/e/9", "/e/9/delete"] {
        assert_eq!(get(&fake, target).code, 404, "{target}");
    }
    let answer = post_form(&fake, "/e/9", &[("changed", "5"), ("title", "A")]);
    assert_redirect(&answer, "/calendar?msg=event-gone");
    let answer = post_form(&fake, "/e/9/delete", &[("changed", "5")]);
    assert_redirect(&answer, "/calendar?msg=event-gone");
    let page = get(&fake, "/calendar?msg=event-gone").text();
    assert!(page.contains("That event is already gone."));
}

#[test]
fn paths_that_are_not_events_are_not_found() {
    let fake = FakeBackend::new(1);
    full_event(&fake);
    for target in [
        "/e/0",
        "/e/abc",
        "/e/01",
        "/e/1/other",
        "/e/",
        "/e/1/delete/x",
        "/e/-1",
        "/calendar/x",
        "/events",
        "/events/new/x",
    ] {
        assert_eq!(get(&fake, target).code, 404, "{target}");
    }
}

#[test]
fn the_wrong_method_is_a_405_with_the_methods_it_takes() {
    let fake = FakeBackend::new(1);
    full_event(&fake);
    let allow = |method: &str, target: &str| {
        let text =
            format!("{method} {target} HTTP/1.1\r\nHost: nota.local\r\nContent-Length: 0\r\n\r\n");
        let answer = request(&fake, &text);
        assert_eq!(answer.code, 405, "{method} {target}");
        answer.header("allow").map(str::to_string)
    };
    assert_eq!(allow("POST", "/calendar").as_deref(), Some("GET, HEAD"));
    assert_eq!(allow("DELETE", "/calendar").as_deref(), Some("GET, HEAD"));
    assert_eq!(
        allow("PUT", "/events/new").as_deref(),
        Some("GET, HEAD, POST")
    );
    assert_eq!(allow("PUT", "/e/1").as_deref(), Some("GET, HEAD, POST"));
    assert_eq!(
        allow("DELETE", "/e/1/delete").as_deref(),
        Some("GET, HEAD, POST")
    );
}

// ---- delete ---------------------------------------------------------------------------------

#[test]
fn a_delete_asks_first_and_names_the_event() {
    let fake = FakeBackend::new(1);
    let id = full_event(&fake);
    let answer = get(&fake, &format!("/e/{id}/delete"));
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("<p class=\"when\">Dentist</p>"));
    assert!(html.contains("2026-10-21 09:30"));
    assert!(html.contains("Delete this event? This cannot be undone."));
    assert!(html.contains(&format!(
        "<form method=\"post\" action=\"/e/{id}/delete\"><input type=\"hidden\" name=\"changed\" value=\"{}\">",
        stamp_of_event(&fake, id)
    )));
    assert!(html.contains(&format!("href=\"/e/{id}\">Cancel</a>")));
    assert_eq!(fake.event_count(), 1, "the GET deleted nothing");
}

#[test]
fn a_delete_removes_the_event_and_a_second_one_finds_it_gone() {
    let fake = FakeBackend::new(1);
    let id = full_event(&fake);
    let stamp = stamp_of_event(&fake, id);
    let target = format!("/e/{id}/delete");
    let answer = post_form(&fake, &target, &[("changed", &stamp.to_string())]);
    assert_redirect(&answer, "/calendar?week=2026-W43&msg=event-deleted");
    assert_eq!(fake.event_count(), 0);
    assert!(get(&fake, "/calendar?msg=event-deleted")
        .text()
        .contains("The event was deleted."));
    let again = post_form(&fake, &target, &[("changed", &stamp.to_string())]);
    assert_redirect(&again, "/calendar?msg=event-gone");
}

#[test]
fn a_delete_after_a_change_asks_again_and_deletes_nothing() {
    let fake = FakeBackend::new(1);
    let id = full_event(&fake);
    let stale = stamp_of_event(&fake, id);
    fake.touch_event(event_id(id));
    let answer = post_form(
        &fake,
        &format!("/e/{id}/delete"),
        &[("changed", &stale.to_string())],
    );
    assert_eq!(answer.code, 200);
    let html = answer.text();
    assert!(html.contains("Changed since you opened this form"));
    assert!(html.contains(&format!(
        "name=\"changed\" value=\"{}\"",
        stamp_of_event(&fake, id)
    )));
    assert_eq!(fake.event_count(), 1);
}

#[test]
fn a_device_that_cannot_delete_says_so() {
    let fake = FakeBackend::new(1);
    let id = full_event(&fake);
    let stamp = stamp_of_event(&fake, id);
    fake.set_edit_reply(Some(EditOutcome::Failed));
    let answer = post_form(
        &fake,
        &format!("/e/{id}/delete"),
        &[("changed", &stamp.to_string())],
    );
    assert_eq!(answer.code, 503);
    assert!(answer
        .text()
        .contains("The device could not save the event."));
    assert_eq!(fake.event_count(), 1);
}

// ---- the cross-site rule --------------------------------------------------------------------

#[test]
fn a_post_from_another_site_changes_nothing() {
    let fake = FakeBackend::new(1);
    let id = full_event(&fake);
    let stamp = stamp_of_event(&fake, id).to_string();
    let before = fake.edit_count();
    for (target, pairs) in [
        ("/events/new".to_string(), new_event_pairs("Evil")),
        (
            format!("/e/{id}"),
            vec![("changed", stamp.as_str()), ("title", "Evil")],
        ),
        (format!("/e/{id}/delete"), vec![("changed", stamp.as_str())]),
    ] {
        let answer = post(&fake, &target, CROSS, &body(&pairs));
        assert_eq!(answer.code, 403, "{target}");
        assert!(answer.text().contains(strings::FORBIDDEN));
    }
    assert_eq!(fake.edit_count(), before);
    assert_eq!(fake.event_count(), 1);
    assert_eq!(
        fake.event_detail(event_id(id)).expect("event").form.title,
        "Dentist"
    );
}

// ---- hostile text ---------------------------------------------------------------------------

#[test]
fn generated_text_is_escaped_in_every_place_the_page_shows_it() {
    let fake = FakeBackend::new(1);
    let mut hostile = form(HOSTILE, Some("2026-10-21"), Some("10:00"));
    hostile.place = HOSTILE.to_string();
    hostile.people = vec![HOSTILE.to_string()];
    hostile.notes = HOSTILE.to_string();
    let id = add(&fake, hostile);
    let mut all_day = form(HOSTILE, Some("2026-10-22"), None);
    all_day.place = HOSTILE.to_string();
    add(&fake, all_day);
    add(&fake, form(HOSTILE, None, None));
    let pages = [
        get(&fake, "/calendar").text(),
        get(&fake, &format!("/e/{id}")).text(),
        get(&fake, &format!("/e/{id}/delete")).text(),
        get(&fake, "/e/3").text(),
        post_form(
            &fake,
            "/events/new",
            &[
                ("title", ""),
                ("place", HOSTILE),
                ("people", HOSTILE),
                ("notes", HOSTILE),
            ],
        )
        .text(),
    ];
    for (at, html) in pages.iter().enumerate() {
        assert!(!html.contains("<script>alert"), "page {at}: {html}");
        assert!(
            html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
            "page {at}"
        );
    }
    // The weekly grid names the title in the hover text and in the box.
    assert!(pages[0].matches("&lt;script&gt;").count() >= 4);
    // The form shows the place, the people and the notes escaped too.
    for field in ["name=\"place\"", "name=\"people\"", "name=\"notes\""] {
        assert!(pages[1].contains(field));
    }
    assert!(pages[1].matches("&lt;script&gt;").count() >= 4);
}

// --- the edit card ------------------------------------------------------

/// The part of the page from the card's wrapper on.
fn card_of(html: &str) -> &str {
    let at = html.find("<div class=\"cardwrap\"").expect("the card");
    &html[at..]
}

#[test]
fn an_event_opens_in_a_card_over_its_week() {
    let fake = FakeBackend::new(1);
    let id = add(
        &fake,
        with_length(form("Dentist", Some("2026-10-21"), Some("10:00")), 60),
    );
    let answer = get(&fake, &format!("/calendar?week=2026-W43&edit={id}"));
    assert_eq!(answer.code, 200);
    let html = answer.text();
    // The week stays under the card, the card comes after it, inside main.
    let grid = html.find("class=\"cal\"").expect("the week");
    let card = html.find("<div class=\"cardwrap\"").expect("the card");
    assert!(grid < card && card < html.find("</main>").expect("main"));
    let card = card_of(&html);
    assert!(card.contains("<dialog class=\"editcard\" open aria-label=\"Edit entry\">"));
    // The form, its fields and its stamp unchanged.
    assert!(card.contains(&format!(
        "<form method=\"post\" class=\"fields\" action=\"/e/{id}\">"
    )));
    assert!(card.contains("name=\"changed\" value=\""));
    assert!(card.contains("name=\"title\" type=\"text\" required value=\"Dentist\""));
    assert!(card.contains(&format!("href=\"/e/{id}/delete\"")));
    // It closes without a script, to the week it was opened over.
    let close = "/calendar?week=2026-W43";
    assert!(card.contains(&format!("data-close=\"{close}\"")));
    assert!(card.contains(&format!("<a class=\"backdrop\" href=\"{close}\"")));
    assert!(card.contains(&format!(
        "<a class=\"button\" href=\"{close}\" data-close-card>Close</a>"
    )));
    assert!(!card.contains("<script"));
    // Without `edit` there is no card.
    assert!(!get(&fake, "/calendar?week=2026-W43")
        .text()
        .contains("<dialog"));
}

#[test]
fn a_card_without_a_week_opens_over_the_events_own() {
    let fake = FakeBackend::new(1);
    let id = add(&fake, form("Later", Some("2026-11-10"), Some("09:00")));
    let html = get(&fake, &format!("/calendar?edit={id}")).text();
    assert!(html.contains("MON 09 – SUN 15 NOV"), "{html}");
    assert!(card_of(&html).contains("data-close=\"/calendar?week=2026-W46\""));
    // An undated event has no week: this one, and the card closes to the plain calendar.
    let loose = add(&fake, form("Loose one", None, None));
    let html = get(&fake, &format!("/calendar?edit={loose}")).text();
    assert!(html.contains("MON 19 – SUN 25 OCT"), "{html}");
    assert!(card_of(&html).contains("data-close=\"/calendar?week=2026-W43\""));
}

#[test]
fn the_month_gets_the_card_and_closes_back_to_the_month() {
    let fake = FakeBackend::new(1);
    let id = add(&fake, form("Dentist", Some("2026-10-21"), Some("10:00")));
    let html = get(&fake, &format!("/calendar?month=2026-10&edit={id}")).text();
    assert!(html.contains("class=\"mon\""));
    assert!(card_of(&html).contains("data-close=\"/calendar?month=2026-10\""));
    assert!(card_of(&html).contains(&format!("action=\"/e/{id}\"")));
}

#[test]
fn a_card_for_an_event_that_is_gone_is_a_notice_not_a_page_error() {
    let fake = FakeBackend::new(1);
    let html = get(&fake, "/calendar?week=2026-W43&edit=99");
    assert_eq!(html.code, 200);
    let html = html.text();
    assert!(html.contains("That event is already gone."));
    assert!(html.contains("class=\"cal\""));
    assert!(!html.contains("<dialog"));
}

#[test]
fn an_edit_that_is_not_an_event_number_is_a_bad_request() {
    let fake = FakeBackend::new(1);
    for bad in ["abc", "0", "01", "-1", "1x", "", "99999999999"] {
        for base in [
            "/calendar",
            "/calendar?week=2026-W43",
            "/calendar?month=2026-10",
        ] {
            let joiner = if base.contains('?') { '&' } else { '?' };
            let answer = get(&fake, &format!("{base}{joiner}edit={bad}"));
            assert_eq!(answer.code, 400, "{base} {bad:?}");
        }
    }
}

#[test]
fn the_card_escapes_what_the_event_holds() {
    let fake = FakeBackend::new(1);
    let mut hostile = form(HOSTILE, Some("2026-10-21"), Some("10:00"));
    hostile.place = HOSTILE.to_string();
    hostile.notes = HOSTILE.to_string();
    let id = add(&fake, hostile);
    let html = get(&fake, &format!("/calendar?week=2026-W43&edit={id}")).text();
    assert!(!html.contains("<script>alert"), "{html}");
    assert!(card_of(&html).contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
}

// ---- drag and drop ----------------------------------------------

fn due(title: &str, date: &str, time: Option<&str>) -> nota_core::agenda::edit::TaskForm {
    nota_core::agenda::edit::TaskForm {
        due_date: Some(date.to_string()),
        due_time: time.map(str::to_string),
        ..blank_task(title)
    }
}

fn task_stamp(fake: &FakeBackend, id: TaskId) -> i64 {
    fake.task(id).expect("task").changed.get()
}

/// The `a` tag of the event titled `title` in the markup.
fn link_of(html: &str, title: &str) -> String {
    let at = html
        .find(&format!(">{title}</a>"))
        .unwrap_or_else(|| panic!("{title} not in the page"));
    let start = html[..at].rfind("<a ").expect("tag start");
    html[start..at].to_string()
}

#[test]
fn the_grid_carries_the_numbers_the_script_uses() {
    let fake = FakeBackend::new(1);
    let html = get(&fake, "/calendar?week=2026-W43").text();
    assert!(html.contains(
        "<div class=\"cal\" style=\"--rows:10\" data-monday=\"2026-10-19\" data-step=\"15\" data-hour-px=\"44\" data-start-px=\"6\" data-hold-ms=\"250\">"
    ));
    assert!(!html.contains("has-due") && !html.contains("class=\"due"));
    // Without a DUE band the hours start at row 3.
    assert!(html.contains("<div class=\"hr\" style=\"grid-row:3\">08</div>"));
}

#[test]
fn an_event_says_how_to_move_it_and_whether_its_bottom_edge_moves() {
    let fake = FakeBackend::new(1);
    let mut until = form("Workshop", Some("2026-10-21"), Some("09:00"));
    until.end = EndRow::Until {
        date: "2026-10-21".to_string(),
        time: Some("11:30".to_string()),
    };
    let mut trip = form("Trip", Some("2026-10-22"), None);
    trip.end = EndRow::Until {
        date: "2026-10-23".to_string(),
        time: None,
    };
    let workshop = add(&fake, until);
    let trip = add(&fake, trip);
    add(&fake, form("Ping", Some("2026-10-20"), Some("15:00")));
    add(
        &fake,
        with_length(form("Standup", Some("2026-10-20"), Some("10:00")), 15),
    );
    let html = get(&fake, "/calendar?week=2026-W43").text();
    let link = link_of(&html, "Workshop");
    for part in [
        format!("data-move=\"/calendar/e/{workshop}/move\""),
        format!("data-seen=\"{}\"", stamp_of_event(&fake, workshop)),
        "data-start=\"2026-10-21T09:00\"".to_string(),
        "data-end=\"2026-10-21T11:30\"".to_string(),
        "data-resize=\"\"".to_string(),
    ] {
        assert!(link.contains(&part), "{part} in {link}");
    }
    // An all-day trip moves by days: dates only, no bottom edge.
    let link = link_of(&html, "Trip");
    assert!(link.contains(&format!("data-move=\"/calendar/e/{trip}/move\"")));
    assert!(link.contains("data-start=\"2026-10-22\"") && link.contains("data-end=\"2026-10-23\""));
    assert!(!link.contains("data-resize"));
    // A point has neither an end nor a length to keep, and no bottom edge.
    let link = link_of(&html, "Ping");
    assert!(link.contains("data-start=\"2026-10-20T15:00\""));
    assert!(
        !link.contains("data-end")
            && !link.contains("data-length")
            && !link.contains("data-resize")
    );
    // A length is kept by a move and changed by a resize.
    let link = link_of(&html, "Standup");
    assert!(link.contains("data-length=\"15\"") && link.contains("data-resize"));
}

#[test]
fn the_month_has_nothing_to_drag() {
    let fake = FakeBackend::new(1);
    add(&fake, form("Dentist", Some("2026-10-21"), Some("10:00")));
    let html = get(&fake, "/calendar?month=2026-10").text();
    assert!(html.contains(">Dentist</a>"));
    assert!(!html.contains("data-move") && !html.contains("data-monday"));
}

#[test]
fn the_due_band_rings_the_bell_on_the_day_of_a_reminder() {
    use nota_core::agenda::edit::TaskForm;
    use nota_core::agenda::journal::{ReminderRow, ReminderStateRow, WhenRow};
    let fake = FakeBackend::new(1);
    let ring = |date: &str| ReminderRow {
        spec: ReminderSpecRow::At(WhenRow {
            date: date.to_string(),
            time: Some("09:00".to_string()),
            zone: "UTC".to_string(),
        }),
        state: ReminderStateRow::Pending,
        o: false,
    };
    // Due Friday with a reminder on Wednesday: a chip on both days, the bell on Wednesday's.
    fake.add_task(TaskForm {
        reminders: vec![ring("2026-10-21")],
        ..due("Call Anna", "2026-10-23", None)
    });
    let html = get(&fake, "/calendar?week=2026-W43").text();
    let bell = strings::CAL_DUE_BELL;
    assert_eq!(html.matches("Call Anna</a>").count(), 2);
    assert_eq!(html.matches(&format!(">{bell}Call Anna</a>")).count(), 1);
    let wednesday = html.split("style=\"grid-column:4\"><a class=\"tk\"").nth(1);
    assert!(wednesday.is_some_and(|chip| chip.contains(&format!(">{bell}Call Anna</a>"))));
}

#[test]
fn the_due_band_shows_the_open_dated_tasks_of_the_week_by_day() {
    let fake = FakeBackend::new(1);
    let wednesday = fake.add_task(due("Pay rent", "2026-10-21", Some("09:00")));
    let friday = fake.add_task(due("Call <b>Anna</b>", "2026-10-23", None));
    let done = fake.add_task(due("Old job", "2026-10-22", None));
    fake.set_task_done(done, true, None);
    fake.add_task(due("Later job", "2026-10-26", None));
    fake.add_task(blank_task("No date"));
    let html = get(&fake, "/calendar?week=2026-W43").text();
    assert!(html.contains("<div class=\"cal has-due\" style=\"--rows:10\""));
    assert!(html.contains("<div class=\"due k\">DUE</div>"));
    // The hours move down one row for the band.
    assert!(html.contains("<div class=\"hr\" style=\"grid-row:4\">08</div>"));
    let chip = |id: TaskId, title: &str| {
        format!(
            "<a class=\"tk\" href=\"/tasks?edit={}\" title=\"{title}\" data-move=\"/tasks/{}/move\" data-seen=\"{}\">{title}</a>",
            id.get(),
            id.get(),
            task_stamp(&fake, id)
        )
    };
    // Wednesday is column 4, Friday column 6.
    assert!(html.contains(&format!(
        "<div class=\"due\" style=\"grid-column:4\">{}</div>",
        chip(wednesday, "Pay rent")
    )));
    assert!(html.contains(&format!(
        "<div class=\"due\" style=\"grid-column:6\">{}</div>",
        chip(friday, "Call &lt;b&gt;Anna&lt;/b&gt;")
    )));
    for absent in ["Old job", "Later job", "No date", "<b>Anna"] {
        assert!(!html.contains(absent), "{absent}");
    }
    assert_eq!(html.matches("class=\"tk\"").count(), 2);
    // A week without such a task has no band.
    let other = get(&fake, "/calendar?week=2026-W45").text();
    assert!(!other.contains("class=\"due") && !other.contains("has-due"));
}

#[test]
fn a_drag_the_page_posts_is_the_move_the_page_offers() {
    // The script posts `start`, `end` or `length` and `seen` to `data-move`: the endpoint of the
    // markup is the one that takes them.
    let fake = FakeBackend::new(1);
    let id = add(
        &fake,
        with_length(form("Dentist", Some("2026-10-21"), Some("10:00")), 60),
    );
    let html = get(&fake, "/calendar?week=2026-W43").text();
    let tag = link_of(&html, "Dentist");
    assert!(tag.contains(&format!("data-move=\"{}\"", strings::move_event_path(id))));
    let seen = stamp_of_event(&fake, id).to_string();
    let answer = post(
        &fake,
        &strings::move_event_path(id),
        SAME,
        &body(&[
            ("start", "2026-10-22T10:15"),
            ("length", "60"),
            ("seen", &seen),
        ]),
    );
    assert_eq!(answer.code, 303, "{}", answer.head);
    let loc = answer.header("location").expect("location");
    assert!(
        loc.starts_with("/calendar?week=2026-W43&msg=event-moved"),
        "{loc}"
    );
}

// --- the external reference ---------------------------------------------

#[test]
fn the_event_card_shows_the_reference_read_only_and_escaped() {
    let fake = FakeBackend::new(1);
    let with = fake
        .add_event_with_reference(
            form("Dentist", Some("2026-10-21"), Some("10:00")),
            "cal:7f3",
        )
        .expect("event")
        .get();
    let hostile = fake
        .add_event_with_reference(form("Gym", Some("2026-10-21"), Some("12:00")), HOSTILE)
        .expect("event")
        .get();
    let without = add(&fake, form("Lunch", Some("2026-10-21"), Some("13:00")));
    let card = |id: u32| get(&fake, &format!("/calendar?week=2026-W43&edit={id}")).text();

    let html = card(with);
    assert!(
        card_of(&html).contains("<p class=\"dim\">Ref cal:7f3</p>"),
        "{html}"
    );
    assert!(!card_of(&html).contains("name=\"ref"), "never a field");
    assert!(!card_of(&card(without)).contains("Ref "));
    let html = card(hostile);
    assert!(!html.contains(HOSTILE), "{html}");
    assert!(card_of(&html).contains("Ref &lt;script&gt;alert(1)&lt;/script&gt;"));
    // the form page of the event shows it too
    assert!(get(&fake, &format!("/e/{with}"))
        .text()
        .contains("Ref cal:7f3"));
}
