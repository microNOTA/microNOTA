// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What waits.

use super::super::scope::waiting;
use super::super::{
    ConnSettings, ConnState, Epoch, First, Gone, Kind, Link, ListChoice, Pending, Slot, Subject,
    Waiting, What,
};
use super::{caldav, epoch};
use crate::agenda::arena::{List, TextRef};
use crate::agenda::model::{
    Agenda, Event, EventId, MemoRecord, ProjectId, Series, SeriesId, Source, Task, TaskBody,
    TaskId, When,
};
use crate::agenda::series::Rule;
use crate::date::{CivilDate, Clock};
use crate::params::P_CONN_LISTS;
use crate::recording::RecordingId;
use crate::time::UnixSecs;

/// The connect time; the items made before it are "old".
const FROM: i64 = 1_000;
const OLD: i64 = 500;
const NEW: i64 = 2_000;

fn ts(secs: i64) -> UnixSecs {
    UnixSecs::new(secs)
}

struct Rig {
    agenda: Agenda,
    state: ConnState,
    settings: ConnSettings,
}

fn rig(first: Option<First>) -> Rig {
    let mut state = ConnState::new(Kind::CalDav, epoch(), ts(FROM));
    state.first = first;
    // Inbox is the default list
    state.lists = vec![list("inbox-list", ProjectId::INBOX.get(), true)];
    Rig {
        agenda: Agenda::new(),
        state,
        settings: caldav(),
    }
}

fn list(id: &str, project: u32, default: bool) -> ListChoice {
    ListChoice {
        id: id.to_owned(),
        name: id.to_owned(),
        project,
        default,
        cursor: None,
    }
}

impl Rig {
    fn project(&mut self, title: &str, changed: i64) -> ProjectId {
        let id = self.agenda.add_project(title, "", ts(changed)).unwrap();
        self.state.lists.retain(|l| l.project != id.get());
        id
    }

    fn listed(&mut self, title: &str) -> ProjectId {
        let id = self.project(title, OLD);
        self.state.lists.push(list(title, id.get(), false));
        id
    }

    fn task(&mut self, title: &str, project: ProjectId, created: i64) -> TaskId {
        let title = self.agenda.add_text(title).unwrap();
        self.agenda
            .add_task(|id| Task::new(id, TaskBody::new(title, project), Source::Page, ts(created)))
            .unwrap()
    }

    fn event(&mut self, title: &str, dated: bool, created: i64) -> EventId {
        let title = self.agenda.add_text(title).unwrap();
        let zone = self.agenda.intern_zone("Europe/Berlin").unwrap();
        self.agenda
            .add_event(|id| {
                let mut e = Event::new(id, title, Source::Page, ts(created));
                if dated {
                    e.start = Some(When {
                        date: CivilDate::new(2026, 11, 20).unwrap(),
                        clock: Clock::new(9, 30),
                        zone,
                    });
                }
                e
            })
            .unwrap()
    }

    fn link(&mut self, slot: Slot, epoch: Epoch, ds: i64) -> Link {
        let text = |a: &mut Agenda, s: &str| a.add_text(s).unwrap();
        Link {
            slot,
            epoch,
            id: text(&mut self.agenda, "remote-1"),
            version: text(&mut self.agenda, "v1"),
            ds: ts(ds),
            href: TextRef::EMPTY,
            occ: TextRef::EMPTY,
        }
    }

    fn link_task(&mut self, id: TaskId, ds: i64) {
        let link = self.link(Slot::Task, epoch(), ds);
        assert!(self.agenda.set_link(Subject::Task(id), Some(link)));
    }

    fn link_event(&mut self, id: EventId, ds: i64) {
        let link = self.link(Slot::Cal, epoch(), ds);
        assert!(self.agenda.set_link(Subject::Event(id), Some(link)));
    }

    fn touch_task(&mut self, id: TaskId, at: i64) {
        self.agenda.task_mut(id).unwrap().changed = ts(at);
    }

    fn gone(&mut self, slot: Slot, epoch: Epoch, id: &str) {
        let text = |a: &mut Agenda, s: &str| a.add_text(s).unwrap();
        let gone = Gone {
            slot,
            epoch,
            what: if slot == Slot::Cal {
                What::Event
            } else {
                What::Task
            },
            id: text(&mut self.agenda, id),
            version: TextRef::EMPTY,
            href: TextRef::EMPTY,
            occ: TextRef::EMPTY,
            list: TextRef::EMPTY,
            at: ts(NEW),
        };
        self.agenda.add_gone(gone).unwrap();
    }

    fn waiting(&self, slot: Slot) -> Waiting {
        waiting(&self.agenda, &self.state, &self.settings, slot)
    }
}

#[test]
fn nothing_waits_in_an_empty_agenda() {
    let r = rig(Some(First::Send));
    for slot in Slot::ALL {
        assert!(r.waiting(slot).is_empty());
    }
}

// --- the calendar ------------------------------------------------------------------------

#[test]
fn every_dated_event_is_a_create_after_send_my_items_and_an_undated_one_is_not() {
    let mut r = rig(Some(First::Send));
    let old = r.event("Dentist", true, OLD);
    let new = r.event("Lunch", true, NEW);
    r.event("Maybe someday", false, NEW);
    let w = r.waiting(Slot::Cal);
    assert_eq!(w.creates, [Subject::Event(old), Subject::Event(new)]);
    assert_eq!(w.count(), 2);
}

#[test]
fn only_new_items_sends_the_events_made_since_the_connect() {
    let mut r = rig(Some(First::New));
    r.event("Before", true, OLD);
    let after = r.event("After", true, NEW);
    let at_the_start = r.event("At the start", true, FROM);
    assert_eq!(
        r.waiting(Slot::Cal).creates,
        [Subject::Event(after), Subject::Event(at_the_start)]
    );
}

#[test]
fn an_unlinked_item_made_before_the_connect_stays_device_only_after_an_edit() {
    let mut r = rig(Some(First::New));
    let t = r.task("Old task", ProjectId::INBOX, OLD);
    let e = r.event("Old event", true, OLD);
    r.touch_task(t, NEW);
    r.agenda.event_mut(e).unwrap().changed = ts(NEW);
    assert!(r.waiting(Slot::Task).is_empty());
    assert!(r.waiting(Slot::Cal).is_empty());
}

#[test]
fn a_linked_event_waits_when_changed_after_its_send_and_not_before() {
    let mut r = rig(Some(First::Send));
    let e = r.event("Dentist", true, OLD);
    r.link_event(e, OLD);
    assert!(r.waiting(Slot::Cal).is_empty(), "changed == ds: in step");
    r.agenda.event_mut(e).unwrap().changed = ts(NEW);
    assert_eq!(r.waiting(Slot::Cal).updates, [Subject::Event(e)]);
    assert!(r.waiting(Slot::Cal).creates.is_empty());
}

#[test]
fn a_linked_event_that_lost_its_date_is_not_sent() {
    let mut r = rig(Some(First::Send));
    let e = r.event("Dentist", true, OLD);
    r.link_event(e, OLD);
    let event = r.agenda.event_mut(e).unwrap();
    (event.start, event.changed) = (None, ts(NEW));
    assert!(r.waiting(Slot::Cal).is_empty());
}

#[test]
fn the_calendar_row_never_looks_at_tasks_or_projects() {
    let mut r = rig(Some(First::Send));
    r.task("A task", ProjectId::INBOX, NEW);
    r.project("Work", NEW);
    assert!(r.waiting(Slot::Cal).is_empty());
}

// --- tasks -------------------------------------------------------------------------------

#[test]
fn a_task_of_inbox_goes_to_the_default_list_and_one_of_a_synced_project_to_its_list() {
    let mut r = rig(Some(First::Send));
    let work = r.listed("Work");
    let a = r.task("In the inbox", ProjectId::INBOX, OLD);
    let b = r.task("At work", work, NEW);
    assert_eq!(
        r.waiting(Slot::Task).creates,
        [Subject::Task(a), Subject::Task(b)]
    );
}

#[test]
fn without_a_default_list_inbox_tasks_do_not_go() {
    let mut r = rig(Some(First::Send));
    r.state.lists.clear();
    r.task("In the inbox", ProjectId::INBOX, NEW);
    assert!(r.waiting(Slot::Task).creates.is_empty());
}

#[test]
fn only_new_items_sends_the_tasks_made_since_the_connect() {
    let mut r = rig(Some(First::New));
    r.task("Before", ProjectId::INBOX, OLD);
    let after = r.task("After", ProjectId::INBOX, NEW);
    assert_eq!(r.waiting(Slot::Task).creates, [Subject::Task(after)]);
}

#[test]
fn an_old_item_the_device_won_over_a_remote_delete_goes_out_again_after_only_new_items() {
    let mut r = rig(Some(First::New));
    let task = r.task("Old task", ProjectId::INBOX, OLD);
    let event = r.event("Old event", true, OLD);
    let other = r.task("Old other", ProjectId::INBOX, OLD);
    r.state.send_again(&format!("t{}", task.get()));
    r.state.send_again(&format!("e{}", event.get()));
    assert_eq!(r.waiting(Slot::Task).creates, [Subject::Task(task)]);
    assert_eq!(r.waiting(Slot::Cal).creates, [Subject::Event(event)]);
    assert!(
        !r.waiting(Slot::Task)
            .creates
            .contains(&Subject::Task(other)),
        "only the named item: the others stay device only"
    );
    // once linked again it is an update like any
    r.link_task(task, OLD);
    assert!(r.waiting(Slot::Task).creates.is_empty());
}

#[test]
fn an_unanswered_first_sync_question_reads_as_send_my_items() {
    let mut r = rig(None);
    let old = r.task("Before", ProjectId::INBOX, OLD);
    assert_eq!(r.waiting(Slot::Task).creates, [Subject::Task(old)]);
}

#[test]
fn a_series_goes_out_as_its_instances_each_one_task() {
    let mut r = rig(Some(First::Send));
    let series = Series {
        id: SeriesId::new(1).unwrap(),
        rule: Rule::Days(1),
    };
    let ids: Vec<_> = (0..3)
        .map(|n| {
            let id = r.task(&format!("Water the plants {n}"), ProjectId::INBOX, NEW);
            r.agenda.task_mut(id).unwrap().series = Some(series);
            Subject::Task(id)
        })
        .collect();
    assert_eq!(r.waiting(Slot::Task).creates, ids);
}

#[test]
fn a_linked_task_waits_after_a_change_and_several_edits_are_one_entry() {
    let mut r = rig(Some(First::Send));
    let t = r.task("Pay rent", ProjectId::INBOX, OLD);
    r.link_task(t, OLD);
    assert!(r.waiting(Slot::Task).is_empty());
    for at in [NEW, NEW + 60, NEW + 120] {
        r.touch_task(t, at);
    }
    let w = r.waiting(Slot::Task);
    assert_eq!(w.updates, [Subject::Task(t)], "latest state, once");
    assert_eq!(w.count(), 1);
}

#[test]
fn an_item_changed_after_its_batch_was_built_keeps_waiting() {
    let mut r = rig(Some(First::Send));
    let t = r.task("Pay rent", ProjectId::INBOX, OLD);
    r.touch_task(t, NEW);
    // the batch was built when the task stood at NEW: link.set wrote ds = NEW
    r.link_task(t, NEW);
    assert!(r.waiting(Slot::Task).is_empty());
    // an edit while the request was in flight
    r.touch_task(t, NEW + 5);
    assert_eq!(r.waiting(Slot::Task).updates, [Subject::Task(t)]);
}

#[test]
fn a_dropped_link_sends_the_item_only_as_a_new_one_of_a_new_link() {
    let mut r = rig(Some(First::New));
    let t = r.task("Made after the connect", ProjectId::INBOX, NEW);
    r.link_task(t, NEW);
    assert!(r.waiting(Slot::Task).is_empty());
    r.agenda.drop_links(Slot::Task, epoch(), None);
    assert!(r.agenda.link_of(Subject::Task(t)).is_none());
    // the same connection, the item is unlinked and was made after `from`: a create
    assert_eq!(r.waiting(Slot::Task).creates, [Subject::Task(t)]);
    // a new connection (disconnect, connect again): `from` moves past the item, nothing is sent
    let mut again = ConnState::new(Kind::CalDav, epoch(), ts(NEW + 1_000));
    again.first = Some(First::New);
    again.lists = r.state.lists.clone();
    assert!(waiting(&r.agenda, &again, &r.settings, Slot::Task).is_empty());
}

#[test]
fn a_link_of_another_connection_counts_as_unlinked_and_is_never_an_update() {
    let mut r = rig(Some(First::Send));
    let t = r.task("Pay rent", ProjectId::INBOX, OLD);
    let other = Epoch::new(0x0000_00aa).unwrap();
    let link = r.link(Slot::Task, other, 0);
    r.agenda.set_link(Subject::Task(t), Some(link));
    r.touch_task(t, NEW);
    let w = r.waiting(Slot::Task);
    assert_eq!(
        (w.creates.as_slice(), w.updates.len()),
        (&[Subject::Task(t)][..], 0)
    );
}

#[test]
fn a_pending_create_is_still_a_create_until_its_link_is_set() {
    let mut r = rig(Some(First::Send));
    let t = r.task("Pay rent", ProjectId::INBOX, NEW);
    r.agenda
        .set_pending(Pending {
            slot: Slot::Task,
            epoch: epoch(),
            task: t,
            at: ts(NEW),
        })
        .unwrap();
    assert_eq!(r.waiting(Slot::Task).creates, [Subject::Task(t)]);
}

// --- projects without a list -------------------------------------------------------------

#[test]
fn a_project_without_a_list_needs_one_made() {
    let mut r = rig(Some(First::Send));
    let home = r.project("Home", OLD);
    let w = r.waiting(Slot::Task);
    assert_eq!(w.lists, [home]);
    assert!(w.creates.is_empty());
    assert_eq!(w.count(), 1);
}

#[test]
fn inbox_an_archived_project_and_a_listed_one_need_no_list() {
    let mut r = rig(Some(First::Send));
    r.listed("Work");
    let old = r.project("Old", OLD);
    r.agenda.archive_project(old, true, ts(OLD)).unwrap();
    assert!(r.waiting(Slot::Task).lists.is_empty());
}

#[test]
fn lists_are_made_only_while_there_is_room_under_the_limit() {
    let mut r = rig(Some(First::Send));
    for n in 0..P_CONN_LISTS + 5 {
        r.project(&format!("Project {n}"), OLD);
    }
    // Inbox's list is one of the chosen
    assert_eq!(r.waiting(Slot::Task).lists.len(), P_CONN_LISTS - 1);
}

#[test]
fn after_only_new_items_a_project_gets_a_list_when_it_or_one_of_its_tasks_is_new() {
    let mut r = rig(Some(First::New));
    let old = r.project("Old", OLD);
    let touched = r.project("Touched", NEW);
    let holder = r.project("Holder", OLD);
    r.task("Brand new", holder, NEW);
    r.task("Old one", old, OLD);
    let w = r.waiting(Slot::Task);
    assert_eq!(w.lists, [touched, holder]);
    assert!(w.creates.is_empty(), "no list yet, so no create");
}

#[test]
fn a_renamed_linked_project_is_an_update() {
    let mut r = rig(Some(First::Send));
    let work = r.listed("Work");
    r.state.lists.last_mut().unwrap().id = "remote-1".to_owned();
    let link = r.link(Slot::Task, epoch(), OLD);
    r.agenda.set_link(Subject::Project(work), Some(link));
    assert!(r.waiting(Slot::Task).is_empty());
    r.agenda.rename_project(work, "Office", ts(NEW)).unwrap();
    assert_eq!(r.waiting(Slot::Task).updates, [Subject::Project(work)]);
    assert!(r.waiting(Slot::Task).lists.is_empty());
}

#[test]
fn an_archive_or_a_reorder_of_a_linked_project_is_not_an_update() {
    let mut r = rig(Some(First::Send));
    let work = r.listed("Work");
    r.state.lists.last_mut().unwrap().id = "remote-1".to_owned();
    let link = r.link(Slot::Task, epoch(), OLD);
    r.agenda.set_link(Subject::Project(work), Some(link));
    r.agenda.project_mut(work).unwrap().changed = ts(NEW);
    assert!(
        r.waiting(Slot::Task).is_empty(),
        "same name as at the last sync"
    );
}

#[test]
fn projects_beyond_the_list_limit_are_device_only_and_not_counted() {
    let mut r = rig(Some(First::Send));
    let room = P_CONN_LISTS - r.state.lists.len();
    let made: Vec<_> = (0..room + 2)
        .map(|n| r.project(&format!("P{n}"), OLD))
        .collect();
    let w = r.waiting(Slot::Task);
    assert_eq!(w.lists, made[..room]);
    assert_eq!(w.device_only, made[room..]);
    assert_eq!(w.count(), room);
}

// --- deletes -----------------------------------------------------------------------------

#[test]
fn the_deletes_are_the_slots_gone_rows_of_its_epoch() {
    let mut r = rig(Some(First::Send));
    let other = Epoch::new(0x0000_00aa).unwrap();
    r.gone(Slot::Task, epoch(), "t-1");
    r.gone(Slot::Cal, epoch(), "e-1");
    r.gone(Slot::Task, other, "t-old");
    r.gone(Slot::Task, epoch(), "t-2");
    let ids = |w: &Waiting| -> Vec<String> {
        w.deletes
            .iter()
            .map(|g| r.agenda.text(g.id).to_owned())
            .collect()
    };
    assert_eq!(ids(&r.waiting(Slot::Task)), ["t-1", "t-2"]);
    assert_eq!(ids(&r.waiting(Slot::Cal)), ["e-1"]);
    assert_eq!(r.waiting(Slot::Task).count(), 2);
}

// --- what never goes ---------------------------------------------------------------------

#[test]
fn memos_tags_and_questions_never_wait() {
    let mut r = rig(Some(First::Send));
    let model = r.agenda.intern_zone("test-model").unwrap();
    let title = r.agenda.add_text("A memo").unwrap();
    r.agenda
        .add_memo(MemoRecord {
            memo: RecordingId::new(1).unwrap(),
            title,
            summary: List::EMPTY,
            tags: List::EMPTY,
            people: List::EMPTY,
            projects: List::EMPTY,
            tasks: List::EMPTY,
            events: List::EMPTY,
            changes: List::EMPTY,
            notes: List::EMPTY,
            model,
            schema: 2,
            at: ts(NEW),
            usage: None,
        })
        .unwrap();
    r.agenda.add_tag("urgent", ts(NEW)).unwrap();
    for slot in Slot::ALL {
        assert!(r.waiting(slot).is_empty());
    }
}

#[test]
fn a_state_of_another_connection_waits_for_nothing() {
    let mut r = rig(Some(First::Send));
    r.task("Pay rent", ProjectId::INBOX, NEW);
    r.event("Dentist", true, NEW);
    r.state.epoch = Epoch::new(0x0000_00aa).unwrap();
    for slot in Slot::ALL {
        assert!(r.waiting(slot).is_empty());
    }
    r.state.epoch = epoch();
    r.state.kind = Kind::Google;
    assert!(r.waiting(Slot::Task).is_empty());
}

#[test]
fn the_order_a_push_goes_out_in_is_lists_deletes_creates_updates() {
    let mut r = rig(Some(First::Send));
    let home = r.project("Home", OLD);
    r.gone(Slot::Task, epoch(), "t-gone");
    let new = r.task("New", ProjectId::INBOX, NEW);
    let old = r.task("Old", ProjectId::INBOX, OLD);
    r.link_task(old, OLD);
    r.touch_task(old, NEW);
    let w = r.waiting(Slot::Task);
    assert_eq!(
        (w.lists, w.creates, w.updates, w.deletes.len()),
        (
            vec![home],
            vec![Subject::Task(new)],
            vec![Subject::Task(old)],
            1
        )
    );
}
