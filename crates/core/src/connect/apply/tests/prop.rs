// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! No plan loses the device's value of a field the kind cannot hold.

use proptest::prelude::*;

use super::*;
use crate::connect::apply::{fold, plan, Device, Remote};
use crate::connect::conv::RemoteReminder;

fn kind() -> impl Strategy<Value = Kind> {
    prop_oneof![
        Just(Kind::CalDav),
        Just(Kind::Microsoft),
        Just(Kind::Google)
    ]
}

fn reminders() -> impl Strategy<Value = Vec<u32>> {
    proptest::collection::vec(1u32..120, 0..4)
}

fn day() -> impl Strategy<Value = (u8, u8)> {
    (1u8..=12, 1u8..=28)
}

fn clock() -> impl Strategy<Value = Option<(u8, u8)>> {
    proptest::option::of((0u8..24, 0u8..60))
}

/// A due date: month and day, and perhaps a time of day.
type Due = Option<((u8, u8), Option<(u8, u8)>)>;

fn device_task(priority: u8, due: Due, rems: &[u32]) -> TaskRow {
    let mut row = task_row("Call");
    row.body.priority = priority;
    row.body.reminders = rems.iter().map(|m| before(*m)).collect();
    if let Some(((m, d), t)) = due {
        row.body.due_date = Some(format!("2027-{m:02}-{d:02}"));
        row.body.due_time = t.map(|(h, mi)| format!("{h:02}:{mi:02}"));
        row.body.zone = Some("Europe/Berlin".to_owned());
    }
    row.body.date_phrase = "soon".to_owned();
    row.body.labels = vec![5];
    row.series = Some(crate::agenda::journal::SeriesRow {
        id: 2,
        rule: crate::agenda::journal::RuleRow::Days(3),
    });
    row.remote_id = "n8n-1".to_owned();
    row
}

fn remote_fields(
    kind: Kind,
    priority: Option<u8>,
    due: Due,
    rems: &[u32],
    done: bool,
) -> RemoteItem {
    let mut remote = remote_task("t-1", "v2", "Call, changed");
    remote.fields.priority = priority;
    remote.fields.done = done;
    remote.fields.reminders = rems.iter().map(|m| RemoteReminder::Before(*m)).collect();
    remote.fields.tags = vec!["x".to_owned()];
    if let Some(((m, d), t)) = due {
        // Google states a date alone.
        let t = if kind == Kind::Google { None } else { t };
        remote.fields.due = Some(when(
            date(2027, m, d),
            t.and_then(|(h, mi)| at(h, mi)),
            None,
        ));
    }
    remote
}

fn rows_of(p: &Plan) -> Vec<&TaskRow> {
    let mut rows = Vec::new();
    match p {
        Plan::Change(m) | Plan::Create(m) => rows.extend(task(m)),
        Plan::Conflict {
            remote: Remote::Changed(m),
            ..
        } => rows.extend(task(m)),
        _ => {}
    }
    rows
}

fn task(m: &Made) -> Option<&TaskRow> {
    match &m.row {
        Row::Task(t) => Some(t),
        Row::Event(_) => None,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_task_never_loses_what_its_kind_cannot_hold(
        kind in kind(),
        dev_priority in 0u8..=5,
        dev_due in proptest::option::of((day(), clock())),
        dev_rems in reminders(),
        rem_priority in proptest::option::of(0u8..=5),
        rem_due in proptest::option::of((day(), clock())),
        rem_rems in reminders(),
        done in any::<bool>(),
        waiting in any::<bool>(),
    ) {
        let mut row = device_task(dev_priority, dev_due, &dev_rems);
        let mut remote = remote_fields(kind, rem_priority, rem_due, &rem_rems, done);
        if waiting {
            row.changed = SYNCED + 600;
            remote.modified = Some(UnixSecs::new(SYNCED + 900));
        }
        let tags = vec!["kept".to_owned()];
        let device = Device::held(Held::Task { row: &row, tags: &tags });
        let p = plan(&device, &remote, &tasks(kind));
        for new in rows_of(&p) {
            prop_assert_eq!(new.id, row.id);
            prop_assert_eq!(&new.series, &row.series);
            prop_assert_eq!(&new.remote_id, &row.remote_id);
            prop_assert_eq!(new.created, row.created);
            prop_assert_eq!(new.body.project_id, row.body.project_id);
            prop_assert_eq!(&new.body.labels, &row.body.labels);
            prop_assert!(new.changed > row.changed);
            if fold::priority(kind, row.body.priority).is_none() {
                prop_assert_eq!(new.body.priority, row.body.priority);
            }
            if fold::priority(kind, row.body.priority) == Some(rem_priority.unwrap_or(0)) {
                prop_assert_eq!(new.body.priority, row.body.priority, "fold(device) == remote keeps it");
            }
            if kind == Kind::Google {
                prop_assert_eq!(&new.body.reminders, &row.body.reminders);
                if row.body.due_time.is_some() && new.body.due_date.is_some() {
                    prop_assert_eq!(&new.body.due_time, &row.body.due_time);
                }
            }
            if kind == Kind::Microsoft && row.body.reminders.len() > 1 {
                prop_assert_eq!(&new.body.reminders[new.body.reminders.len() - (row.body.reminders.len() - 1)..], &row.body.reminders[1..]);
            }
            if kind == Kind::Google {
                prop_assert_eq!(p.made().and_then(|m| m.tags.clone()), None);
            }
        }
    }

    #[test]
    fn an_event_never_loses_its_people_or_the_reminders_the_other_side_does_not_hold(
        kind in kind(),
        dev_rems in reminders(),
        rem_rems in reminders(),
        moved in any::<bool>(),
    ) {
        let mut row = event_row("Dentist");
        row.people = vec!["Anna".to_owned(), "Ben".to_owned()];
        row.reminders = dev_rems.iter().map(|m| before(*m)).collect();
        let mut remote = remote_event("e-1", "v2", "Dentist, moved");
        remote.fields.reminders = rem_rems.iter().map(|m| RemoteReminder::Before(*m)).collect();
        if moved {
            remote.fields.start = Some(when(date(2026, 12, 2), at(9, 0), Some("Europe/Berlin")));
            remote.fields.end = Some(when(date(2026, 12, 2), at(10, 0), Some("Europe/Berlin")));
        }
        let p = plan(&Device::held(Held::Event(&row)), &remote, &events(kind));
        if let Plan::Change(m) = &p {
            let Row::Event(new) = &m.row else { panic!() };
            prop_assert_eq!(&new.people, &row.people);
            prop_assert_eq!(new.id, row.id);
            if kind != Kind::CalDav {
                // Google Calendar and Outlook hold the first reminder: the others stay as they were
                let rest: Vec<_> = row.reminders.iter().skip(1).cloned().collect();
                prop_assert!(new.reminders.ends_with(&rest));
            }
        }
    }

    #[test]
    fn a_hostile_item_is_a_plan_never_a_panic(
        title in ".{0,40}",
        zone in proptest::option::of("[A-Za-z/_]{0,20}"),
        y in 1969u16..=2100,
        minutes in 0u32..=u32::MAX,
        kind in kind(),
    ) {
        let mut remote = remote_event("e-1", "v2", &title);
        let Some(d) = crate::date::CivilDate::new(y.clamp(1970, 9999), 6, 15) else { return Ok(()) };
        remote.fields.start = Some(when(d, at(9, 0), zone.as_deref()));
        remote.fields.end = Some(when(d.add_days(400).unwrap_or(d), at(1, 0), None));
        remote.fields.reminders = vec![RemoteReminder::Before(minutes), RemoteReminder::At(UnixSecs::new(i64::from(minutes)))];
        let _ = plan(&Device::none(), &remote, &events(kind));
        let _ = plan(&Device::none(), &remote, &tasks(kind));
    }
}
