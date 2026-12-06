// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)] // helpers of a test file

//! The lists of an account and the device's projects stay one set: the sim's other side makes, renames and deletes lists,
//! `reconcile` says what the agenda must do, and the steps are applied the way the App will (by hand here) until it has
//! nothing left to say.

use nota_core::agenda::arena::TextRef;
use nota_core::agenda::model::{Agenda, ProjectId};
use nota_core::connect::{
    reconcile, ConnSettings, ConnState, Epoch, Kind, Link, ListChoice, Slot, Step, Subject,
};
use nota_core::UnixSecs;
use nota_sim::connect::{FakeRemote, Order, Put};
use nota_sim::ms;

fn ts(secs: i64) -> UnixSecs {
    UnixSecs::new(secs)
}

struct Device {
    agenda: Agenda,
    state: ConnState,
    settings: ConnSettings,
    now: i64,
}

fn device() -> Device {
    let epoch = Epoch::new(0x3f9a_1c22).unwrap();
    Device {
        agenda: Agenda::new(),
        state: ConnState::new(Kind::CalDav, epoch, ts(1_000)),
        settings: ConnSettings::new(Kind::CalDav, epoch),
        now: 2_000,
    }
}

impl Device {
    fn choose(&mut self, id: &str, name: &str, default: bool) {
        self.state.lists.push(ListChoice {
            id: id.to_owned(),
            name: name.to_owned(),
            project: 0,
            default,
            cursor: None,
        });
    }

    fn steps(&self, remote: &mut FakeRemote) -> Vec<Step> {
        let got = remote.serve(ms(0), &Order::Lists).settle();
        assert!(got.failed.is_none());
        reconcile(&self.agenda, &self.state, &self.settings, &got.lists)
    }

    fn link(&mut self, project: ProjectId, list: &str) {
        let link = Link {
            slot: Slot::Task,
            epoch: self.settings.epoch,
            id: self.agenda.add_text(list).unwrap(),
            version: TextRef::EMPTY,
            ds: ts(self.now),
            href: TextRef::EMPTY,
            occ: TextRef::EMPTY,
        };
        assert!(self.agenda.set_link(Subject::Project(project), Some(link)));
    }

    /// What the App does for one step.
    fn apply(&mut self, step: &Step, remote: &mut FakeRemote) {
        self.now += 10;
        let now = ts(self.now);
        match step {
            Step::Match {
                list,
                project,
                name,
            } => {
                self.link(*project, list);
                assert!(self.state.list_synced(list, *project, name));
            }
            Step::Make { list, name } => {
                let project = self.agenda.add_project(name, "", now).unwrap();
                self.link(project, list);
                assert!(self.state.list_synced(list, project, name));
            }
            Step::RenameProject {
                project,
                list,
                name,
            } => {
                self.agenda.rename_project(*project, name, now).unwrap();
                self.link(*project, list);
                assert!(self.state.list_synced(list, *project, name));
            }
            Step::RenameList {
                project,
                list,
                name,
            } => {
                let put = Put::RenameList {
                    id: list.clone(),
                    name: name.clone(),
                };
                let got = remote.serve(ms(0), &Order::Push(vec![put])).settle();
                assert_eq!(got.pushed.len(), 1);
                self.link(*project, list);
                assert!(self.state.list_synced(list, *project, name));
            }
            Step::Remember {
                project,
                list,
                name,
            } => {
                assert!(self.state.list_synced(list, *project, name));
            }
            Step::Drop { list } => {
                self.agenda
                    .drop_links(Slot::Task, self.settings.epoch, Some(list));
                assert!(self.state.list_dropped(list));
            }
            Step::Clash { .. } => panic!("no clash expected"),
        }
    }

    /// Applies steps until none are left (at most a few rounds).
    fn settle(&mut self, remote: &mut FakeRemote) -> usize {
        let mut applied = 0;
        for _ in 0..4 {
            let steps = self.steps(remote);
            if steps.is_empty() {
                return applied;
            }
            for step in &steps {
                self.apply(step, remote);
                applied += 1;
            }
        }
        panic!("the lists never settled");
    }

    fn title(&self, project: ProjectId) -> &str {
        self.agenda
            .text(self.agenda.project(project).unwrap().title)
    }
}

#[test]
fn the_chosen_lists_become_projects_and_stay_in_step_through_renames_and_a_delete() {
    let mut remote = FakeRemote::new();
    remote.set_utc(ts(5_000));
    let inbox = remote.add_list("Tasks");
    let work = remote.add_list("work");
    let home = remote.add_list("Home");
    let mut dev = device();
    let existing = dev.agenda.add_project("Work", "", ts(500)).unwrap();
    dev.choose(&inbox, "Tasks", true);
    dev.choose(&work, "work", false);
    dev.choose(&home, "Home", false);

    // matched by the normalised name, made, and Inbox ↔ the default list
    let steps = dev.steps(&mut remote);
    assert_eq!(steps.len(), 3);
    assert_eq!(dev.settle(&mut remote), 3);
    let home_project = dev.state.lists[2].project;
    assert_eq!(dev.state.lists[1].project, existing.get());
    assert_eq!(dev.state.lists[0].project, ProjectId::INBOX.get());
    assert_eq!(dev.title(ProjectId::new(home_project).unwrap()), "Home");
    assert_eq!(dev.title(existing), "Work", "the device's spelling stays");

    // the other user renames a list: the project follows
    remote.set_utc(ts(6_000));
    remote.rename_list(&home, "House");
    assert_eq!(dev.settle(&mut remote), 1);
    assert_eq!(dev.title(ProjectId::new(home_project).unwrap()), "House");

    // the user renames a project on the device: the list follows
    dev.now = 7_000;
    dev.agenda
        .rename_project(existing, "Office", ts(7_000))
        .unwrap();
    assert_eq!(dev.settle(&mut remote), 1);
    let names: Vec<_> = remote.lists().into_iter().map(|l| l.name).collect();
    assert_eq!(names, ["Tasks", "Office", "House"]);

    // a list deleted on the other side: its project stays, unlinked
    remote.remove_list(&work);
    assert_eq!(dev.settle(&mut remote), 1);
    assert!(dev.agenda.project(existing).unwrap().link.is_none());
    assert_eq!(dev.title(existing), "Office");
    assert_eq!(dev.state.lists.len(), 2);
}
