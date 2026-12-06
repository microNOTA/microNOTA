// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The table of what a remote item does to the device and the conflict rule, row by row.

use super::*;
use crate::connect::apply::{plan, Device, Remote, Tomb, Winner};
use crate::connect::Reason;

fn later(secs: i64) -> Option<UnixSecs> {
    Some(UnixSecs::new(SYNCED + secs))
}

fn waiting(mut row: TaskRow) -> TaskRow {
    row.changed = SYNCED + 600;
    row.body.title = "Buy oat milk".to_owned();
    row
}

#[test]
fn no_item_and_a_new_remote_one_is_created_with_its_link() {
    let mut remote = remote_task("t-9", "v1", "Call mum");
    remote.fields.notes = "about Sunday".to_owned();
    remote.link.href = Some("/lists/a/t-9.ics".to_owned());
    let p = plan(&Device::none(), &remote, &tasks(Kind::CalDav));
    let row = task_of(&p);
    assert!(matches!(p, Plan::Create(_)));
    assert_eq!(row.id, 0, "the App gives the id");
    assert_eq!(row.body.title, "Call mum");
    assert_eq!(row.body.description, "about Sunday");
    assert_eq!(row.body.project_id, 1);
    assert_eq!((row.created, row.changed), (NOW, NOW));
    let l = row.link.as_ref().unwrap();
    assert_eq!(
        (l.id.as_str(), l.v.as_str(), l.h.as_str()),
        ("t-9", "v1", "/lists/a/t-9.ics")
    );
    assert_eq!(
        (l.c, l.e, l.ds),
        (2, epoch(), NOW),
        "in sync with its own stamp"
    );
}

#[test]
fn a_created_task_goes_to_the_project_of_its_list() {
    let mut env = tasks(Kind::Google);
    env.project = Some(4);
    let p = plan(&Device::none(), &remote_task("t-9", "v1", "Call"), &env);
    assert_eq!(task_of(&p).body.project_id, 4);
}

#[test]
fn a_delete_of_what_is_not_here_is_nothing() {
    let remote = RemoteItem::gone(RemoteRef::new("t-9", "v1"));
    assert!(matches!(
        plan(&Device::none(), &remote, &tasks(Kind::Google)),
        Plan::Nothing
    ));
}

#[test]
fn linked_and_unchanged_since_the_sync_a_changed_remote_item_changes_it() {
    let row = task_row("Buy milk");
    let p = plan(
        &Device::held(held_task(&row)),
        &remote_task("t-1", "v2", "Buy oat milk"),
        &tasks(Kind::CalDav),
    );
    assert!(matches!(p, Plan::Change(_)), "{p:?}");
    let new = task_of(&p);
    assert_eq!((new.id, new.body.title.as_str()), (7, "Buy oat milk"));
    assert_eq!(
        new.changed,
        SYNCED + 1 + (NOW - SYNCED - 1),
        "the stamp rises to now"
    );
    let l = new.link.as_ref().unwrap();
    assert_eq!((l.v.as_str(), l.ds), ("v2", new.changed));
}

#[test]
fn the_stamp_rises_strictly_when_the_clock_is_behind() {
    let mut row = task_row("Buy milk");
    row.changed = NOW + 50;
    row.link = Some(link(Slot::Task, "t-1", "v1", NOW + 50));
    let p = plan(
        &Device::held(held_task(&row)),
        &remote_task("t-1", "v2", "Buy oat milk"),
        &tasks(Kind::CalDav),
    );
    assert_eq!(task_of(&p).changed, NOW + 51);
}

#[test]
fn linked_and_changed_since_the_sync_with_the_remote_unchanged_the_push_goes() {
    let row = waiting(task_row("Buy milk"));
    let p = plan(
        &Device::held(held_task(&row)),
        &remote_task("t-1", "v1", "Buy milk"),
        &tasks(Kind::CalDav),
    );
    assert!(matches!(p, Plan::Skip), "{p:?}");
}

#[test]
fn the_same_version_again_is_nothing() {
    let row = task_row("Buy milk");
    let p = plan(
        &Device::held(held_task(&row)),
        &remote_task("t-1", "v1", "Buy milk"),
        &tasks(Kind::CalDav),
    );
    assert!(matches!(p, Plan::Nothing), "{p:?}");
}

#[test]
fn both_changed_and_the_remote_one_later_the_remote_wins_as_a_whole() {
    let row = waiting(task_row("Buy milk"));
    let mut remote = remote_task("t-1", "v2", "Buy almond milk");
    remote.modified = later(900);
    let p = plan(
        &Device::held(held_task(&row)),
        &remote,
        &tasks(Kind::CalDav),
    );
    let Plan::Conflict {
        winner,
        remote: Remote::Changed(made),
        link,
    } = &p
    else {
        panic!("{p:?}")
    };
    assert_eq!(*winner, Winner::Remote);
    assert!(link.is_none());
    let Row::Task(new) = &made.row else { panic!() };
    assert_eq!(new.body.title, "Buy almond milk");
    assert_eq!(new.link.as_ref().unwrap().v, "v2");
    assert_eq!(task_of(&p).id, 7);
}

#[test]
fn both_changed_and_the_device_one_later_the_device_wins_and_the_remote_version_is_kept() {
    let row = waiting(task_row("Buy milk"));
    let mut remote = remote_task("t-1", "v2", "Buy almond milk");
    remote.modified = later(300);
    let p = plan(
        &Device::held(held_task(&row)),
        &remote,
        &tasks(Kind::CalDav),
    );
    let Plan::Conflict {
        winner,
        remote: Remote::Changed(made),
        link,
    } = &p
    else {
        panic!("{p:?}")
    };
    assert_eq!(*winner, Winner::Device);
    let Row::Task(lost) = &made.row else { panic!() };
    assert_eq!(
        lost.body.title, "Buy almond milk",
        "the lost version, for the undo line"
    );
    let l = link.as_ref().expect("the new version is held meanwhile");
    assert_eq!((l.v.as_str(), l.ds), ("v2", SYNCED), "still waiting");
}

#[test]
fn equal_times_and_a_remote_without_a_time_leave_the_device_in_front() {
    let row = waiting(task_row("Buy milk"));
    let mut tie = remote_task("t-1", "v2", "Buy almond milk");
    tie.modified = Some(UnixSecs::new(row.changed));
    let none = remote_task("t-1", "v2", "Buy almond milk");
    for remote in [tie, none] {
        let p = plan(
            &Device::held(held_task(&row)),
            &remote,
            &tasks(Kind::CalDav),
        );
        assert!(
            matches!(
                p,
                Plan::Conflict {
                    winner: Winner::Device,
                    ..
                }
            ),
            "{p:?}"
        );
    }
}

#[test]
fn a_remote_delete_of_an_unchanged_item_deletes_it() {
    let row = task_row("Buy milk");
    let remote = RemoteItem::gone(RemoteRef::new("t-1", "v2"));
    let p = plan(
        &Device::held(held_task(&row)),
        &remote,
        &tasks(Kind::Google),
    );
    assert!(matches!(p, Plan::Delete), "{p:?}");
}

#[test]
fn a_delete_counts_as_a_change_and_the_later_wins() {
    let row = waiting(task_row("Buy milk"));
    let mut late = RemoteItem::gone(RemoteRef::new("t-1", "v2"));
    late.modified = later(900);
    let mut early = RemoteItem::gone(RemoteRef::new("t-1", "v2"));
    early.modified = later(300);
    let device = Device::held(held_task(&row));
    let p = plan(&device, &late, &tasks(Kind::Google));
    assert!(
        matches!(
            p,
            Plan::Conflict {
                winner: Winner::Remote,
                remote: Remote::Deleted,
                ..
            }
        ),
        "{p:?}"
    );
    let p = plan(&device, &early, &tasks(Kind::Google));
    assert!(
        matches!(
            p,
            Plan::Conflict {
                winner: Winner::Device,
                remote: Remote::Deleted,
                ..
            }
        ),
        "{p:?}"
    );
}

#[test]
fn a_remote_delete_without_a_time_loses_to_a_device_change_since_the_sync() {
    let row = waiting(task_row("Buy milk"));
    let remote = RemoteItem::gone(RemoteRef::new("t-1", "v2"));
    let p = plan(
        &Device::held(held_task(&row)),
        &remote,
        &tasks(Kind::CalDav),
    );
    assert!(
        matches!(
            p,
            Plan::Conflict {
                winner: Winner::Device,
                remote: Remote::Deleted,
                ..
            }
        ),
        "{p:?}"
    );
}

#[test]
fn a_device_delete_the_other_side_has_not_confirmed_waits_for_the_push() {
    let tomb = Tomb {
        version: "v1",
        at: UnixSecs::new(SYNCED + 100),
    };
    let p = plan(
        &Device::deleted(tomb),
        &remote_task("t-1", "v1", "Buy milk"),
        &tasks(Kind::Google),
    );
    assert!(matches!(p, Plan::Skip), "{p:?}");
}

#[test]
fn a_remote_change_after_the_devices_delete_brings_the_item_back() {
    let tomb = Tomb {
        version: "v1",
        at: UnixSecs::new(SYNCED + 100),
    };
    let mut remote = remote_task("t-1", "v2", "Buy milk, twice");
    remote.modified = later(500);
    let p = plan(&Device::deleted(tomb), &remote, &tasks(Kind::Google));
    assert!(
        matches!(
            p,
            Plan::Conflict {
                winner: Winner::Remote,
                ..
            }
        ),
        "{p:?}"
    );
    assert_eq!(task_of(&p).id, 0, "a new item with the link");
}

#[test]
fn a_remote_change_before_the_devices_delete_loses_to_it() {
    let tomb = Tomb {
        version: "v1",
        at: UnixSecs::new(SYNCED + 100),
    };
    let mut remote = remote_task("t-1", "v2", "Buy milk, twice");
    remote.modified = later(50);
    let p = plan(&Device::deleted(tomb), &remote, &tasks(Kind::Google));
    assert!(
        matches!(
            p,
            Plan::Conflict {
                winner: Winner::Device,
                ..
            }
        ),
        "{p:?}"
    );
}

#[test]
fn a_remote_delete_confirms_the_devices_delete() {
    let tomb = Tomb {
        version: "v1",
        at: UnixSecs::new(SYNCED + 100),
    };
    let remote = RemoteItem::gone(RemoteRef::new("t-1", "v2"));
    assert!(matches!(
        plan(&Device::deleted(tomb), &remote, &tasks(Kind::Google)),
        Plan::Nothing
    ));
}

#[test]
fn an_item_found_by_key_is_linked_when_nothing_differs() {
    let mut row = task_row("Buy milk");
    row.link = None;
    let mut remote = remote_task("t-1", "v1", "Buy milk");
    remote.link.href = Some("/x.ics".to_owned());
    let p = plan(
        &Device::held(held_task(&row)),
        &remote,
        &tasks(Kind::CalDav),
    );
    let Plan::Link(l) = &p else { panic!("{p:?}") };
    assert_eq!(
        (l.id.as_str(), l.v.as_str(), l.h.as_str(), l.ds),
        ("t-1", "v1", "/x.ics", SYNCED)
    );
}

#[test]
fn an_item_found_by_key_that_differs_is_a_conflict_decided_by_the_times() {
    let mut row = task_row("Buy milk");
    row.link = None;
    let mut remote = remote_task("t-1", "v1", "Buy oat milk");
    remote.modified = later(10);
    let device = Device::held(held_task(&row));
    let p = plan(&device, &remote, &tasks(Kind::CalDav));
    assert!(
        matches!(
            p,
            Plan::Conflict {
                winner: Winner::Remote,
                ..
            }
        ),
        "{p:?}"
    );
    remote.modified = Some(UnixSecs::new(SYNCED - 10));
    let p = plan(&device, &remote, &tasks(Kind::CalDav));
    let Plan::Conflict {
        winner: Winner::Device,
        link: Some(l),
        ..
    } = &p
    else {
        panic!("{p:?}")
    };
    assert!(
        l.ds < SYNCED,
        "the item still waits: its push overwrites the other side"
    );
}

#[test]
fn a_new_version_with_nothing_the_device_keeps_is_only_a_link() {
    let row = task_row("Buy milk");
    let p = plan(
        &Device::held(held_task(&row)),
        &remote_task("t-1", "v2", "Buy milk"),
        &tasks(Kind::CalDav),
    );
    let Plan::Link(l) = &p else { panic!("{p:?}") };
    assert_eq!(
        (l.v.as_str(), l.ds),
        ("v2", SYNCED),
        "no change, no stamp, no undo line"
    );
}

#[test]
fn both_sides_changed_to_the_same_content_are_in_sync_again() {
    let row = waiting(task_row("Buy milk"));
    let p = plan(
        &Device::held(held_task(&row)),
        &remote_task("t-1", "v2", "Buy oat milk"),
        &tasks(Kind::CalDav),
    );
    let Plan::Link(l) = &p else { panic!("{p:?}") };
    assert_eq!((l.v.as_str(), l.ds), ("v2", row.changed));
}

#[test]
fn an_item_of_another_connection_is_left_alone() {
    let mut row = task_row("Buy milk");
    row.link = Some(LinkRow {
        e: Epoch::new(7).unwrap(),
        ..link(Slot::Task, "t-1", "v1", SYNCED)
    });
    let p = plan(
        &Device::held(held_task(&row)),
        &remote_task("t-1", "v2", "Other"),
        &tasks(Kind::CalDav),
    );
    assert!(matches!(p, Plan::Nothing), "{p:?}");
}

#[test]
fn a_row_of_the_wrong_kind_for_the_connection_is_refused() {
    let row = task_row("Buy milk");
    let p = plan(
        &Device::held(held_task(&row)),
        &remote_event("e-1", "v2", "Dentist"),
        &events(Kind::CalDav),
    );
    assert!(matches!(p, Plan::Refuse(Reason::Malformed)), "{p:?}");
}

#[test]
fn debug_names_the_plan_and_never_the_words() {
    let p = plan(
        &Device::none(),
        &remote_task("t-9", "v1", "Call the secret clinic"),
        &tasks(Kind::Google),
    );
    let text = format!("{p:?}");
    assert!(text.starts_with("Create"));
    assert!(!text.contains("secret") && !text.contains("t-9"), "{text}");
}
