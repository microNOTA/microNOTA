// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The event form of a request: the typed fields as the
//! page shows them again, and the [`EventForm`] they make for the application. A field that
//! cannot be read says why with an [`Invalid`]; the application checks the rest (lengths, dates
//! that exist, an end after the start).

use nota_core::agenda::edit::EventForm;
use nota_core::agenda::journal::{EndRow, ReminderRow, ReminderSpecRow, ReminderStateRow, WhenRow};
use nota_core::settings::Invalid;

use crate::backend::{reminder_text, EventFields as Fields};
use crate::http::Form;

/// Reminder rows a form may carry (the page shows the event's own and one more).
const REMINDER_FIELDS: usize = 16;
/// Digits of the widest number of minutes (a length, minutes before).
const MINUTE_DIGITS: usize = 7;

/// The fields of the posted form, as typed.
pub(super) fn fields_of(form: &Form) -> Fields {
    let text = |name: &str| form.get(name).unwrap_or_default().to_string();
    let mut reminders: Vec<String> = (0..REMINDER_FIELDS)
        .map(|at| text(&format!("rem{at}")))
        .collect();
    // The page adds one empty row to what it is given: a form shown again keeps none of the empty
    // rows at its end, or every refused save would add another. A blank row between
    // two filled ones stays: its place is how an old reminder is recognised.
    while reminders.last().is_some_and(|row| row.trim().is_empty()) {
        reminders.pop();
    }
    Fields {
        title: text("title"),
        start_date: text("start_date"),
        start_time: text("start_time"),
        end_date: text("end_date"),
        end_time: text("end_time"),
        length: text("length"),
        place: text("place"),
        people: text("people"),
        notes: text("notes"),
        reminders,
    }
}

fn filled(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn minutes(text: &str) -> Option<u32> {
    (!text.is_empty() && text.len() <= MINUTE_DIGITS && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// The end: none, a date with an optional time, or a length (not both).
fn end_of(fields: &Fields) -> Result<EndRow, Invalid> {
    let date = filled(&fields.end_date);
    let time = filled(&fields.end_time);
    let length = filled(&fields.length);
    match (date, time, length) {
        (None, None, None) => Ok(EndRow::Point),
        (Some(date), time, None) => Ok(EndRow::Until { date, time }),
        (None, Some(_), None) => Err(Invalid::TimeWithoutDate),
        (None, None, Some(length)) => minutes(&length)
            .map(EndRow::Length)
            .ok_or(Invalid::EndInvalid),
        (_, _, Some(_)) => Err(Invalid::EndInvalid),
    }
}

/// The reminders of the rows: an empty row is none; a row that still reads as the event's
/// reminder of that place is that reminder, so its state and zone stay.
fn reminders_of(
    fields: &Fields,
    old: &[ReminderRow],
    zone: &str,
) -> Result<Vec<ReminderRow>, Invalid> {
    let mut found = Vec::new();
    for (at, text) in fields.reminders.iter().enumerate() {
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(kept) = old.get(at).filter(|row| reminder_text(row) == text) {
            found.push(kept.clone());
            continue;
        }
        let spec = match minutes(text) {
            Some(before) => ReminderSpecRow::Before(before),
            None => {
                let (date, time) = text.split_once(' ').ok_or(Invalid::TimeInvalid)?;
                ReminderSpecRow::At(WhenRow {
                    date: date.to_string(),
                    time: Some(time.trim().to_string()),
                    zone: zone.to_string(),
                })
            }
        };
        found.push(ReminderRow {
            spec,
            state: ReminderStateRow::Pending,
            o: false,
        });
    }
    Ok(found)
}

/// The form for the application. `old` are the reminders the event had when the form was made;
/// `zone` is the device's zone name, the one a typed reminder time is meant in.
pub(super) fn event_form(
    fields: &Fields,
    old: &[ReminderRow],
    zone: &str,
) -> Result<EventForm, Invalid> {
    Ok(EventForm {
        title: fields.title.clone(),
        start_date: filled(&fields.start_date),
        start_time: filled(&fields.start_time),
        end: end_of(fields)?,
        place: fields.place.trim().to_string(),
        people: fields.people.lines().filter_map(filled).collect(),
        notes: fields.notes.replace("\r\n", "\n"),
        reminders: reminders_of(fields, old, zone)?,
    })
}

/// `text` cut at its `T`: the date, and the time when there is one.
fn split_when(text: &str) -> (String, String) {
    match text.split_once('T') {
        Some((date, time)) => (date.to_string(), time.to_string()),
        None => (text.to_string(), String::new()),
    }
}

/// The event as it is with a new start and end (a drop): `start` and `end` are
/// `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM`, `length` minutes; the end is one of the three things of
/// [`end_of`], so the rules of the form's end are the move's.
pub(in crate::routes::agenda) fn moved_form(
    old: &EventForm,
    start: &str,
    end: &str,
    length: &str,
) -> Result<EventForm, Invalid> {
    let (start_date, start_time) = split_when(start);
    let (end_date, end_time) = split_when(end);
    let end = end_of(&Fields {
        end_date,
        end_time,
        length: length.to_string(),
        ..Fields::default()
    })?;
    Ok(EventForm {
        start_date: filled(&start_date),
        start_time: filled(&start_time),
        end,
        ..old.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> Fields {
        Fields {
            title: "Dentist".to_string(),
            ..Fields::default()
        }
    }

    #[test]
    fn an_end_is_one_of_three_things() {
        let end = |date: &str, time: &str, length: &str| {
            end_of(&Fields {
                end_date: date.to_string(),
                end_time: time.to_string(),
                length: length.to_string(),
                ..fields()
            })
        };
        assert!(end("", "", "") == Ok(EndRow::Point));
        assert!(
            end("2026-10-22", "", "")
                == Ok(EndRow::Until {
                    date: "2026-10-22".to_string(),
                    time: None
                })
        );
        assert!(
            end("2026-10-22", "10:30", "")
                == Ok(EndRow::Until {
                    date: "2026-10-22".to_string(),
                    time: Some("10:30".to_string())
                })
        );
        assert!(end("", "", "45") == Ok(EndRow::Length(45)));
        assert_eq!(end("", "10:30", "").err(), Some(Invalid::TimeWithoutDate));
        assert_eq!(end("2026-10-22", "", "45").err(), Some(Invalid::EndInvalid));
        assert_eq!(end("", "", "-5").err(), Some(Invalid::EndInvalid));
        assert_eq!(end("", "", "forty").err(), Some(Invalid::EndInvalid));
        assert_eq!(end("", "", "99999999").err(), Some(Invalid::EndInvalid));
    }

    #[test]
    fn a_reminder_is_minutes_before_or_a_date_and_a_time() {
        let reminders = |rows: &[&str], old: &[ReminderRow]| {
            reminders_of(
                &Fields {
                    reminders: rows.iter().map(ToString::to_string).collect(),
                    ..fields()
                },
                old,
                "Europe/Berlin",
            )
        };
        let found = reminders(&["", " 15 ", "2026-10-21 09:00", ""], &[]).expect("reminders");
        assert_eq!(found.len(), 2);
        assert!(found[0].spec == ReminderSpecRow::Before(15));
        match &found[1].spec {
            ReminderSpecRow::At(when) => {
                assert_eq!(
                    (when.date.as_str(), when.time.as_deref(), when.zone.as_str()),
                    ("2026-10-21", Some("09:00"), "Europe/Berlin")
                );
            }
            ReminderSpecRow::Before(_) => panic!("an absolute reminder"),
        }
        assert_eq!(reminders(&["soon"], &[]).err(), Some(Invalid::TimeInvalid));
    }

    #[test]
    fn a_reminder_that_reads_as_before_keeps_its_state_and_zone() {
        let old = [ReminderRow {
            spec: ReminderSpecRow::At(WhenRow {
                date: "2026-10-21".to_string(),
                time: Some("09:00".to_string()),
                zone: "UTC".to_string(),
            }),
            state: ReminderStateRow::Dismissed,
            o: false,
        }];
        let kept = reminders_of(
            &Fields {
                reminders: vec!["2026-10-21 09:00".to_string()],
                ..fields()
            },
            &old,
            "Europe/Berlin",
        )
        .expect("reminders");
        assert!(kept == old);
    }

    #[test]
    fn people_are_lines_and_a_blank_line_is_none() {
        let form = event_form(
            &Fields {
                people: "Anna\r\n\r\n  Ben  \r\n".to_string(),
                notes: "a\r\nb".to_string(),
                ..fields()
            },
            &[],
            "UTC",
        )
        .expect("form");
        assert_eq!(form.people, ["Anna", "Ben"]);
        assert_eq!(form.notes, "a\nb");
    }
}
