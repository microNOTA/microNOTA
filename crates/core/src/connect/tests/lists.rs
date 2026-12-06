// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Projects and lists.

use super::super::{
    list_for, moves, project_for, recognise, reconcile, ConnSettings, ConnState, Epoch, First,
    Kind, Link, ListChoice, Merge, Moved, RemoteList, Slot, Step, Subject,
};
use super::{caldav, epoch};
use crate::agenda::arena::TextRef;
use crate::agenda::model::ProjectId;
use crate::agenda::model::{Agenda, Source, Task, TaskBody, TaskId, When};
use crate::connect::waiting;
use crate::date::{CivilDate, Clock};
use crate::params::P_CONN_LISTS;
use crate::time::UnixSecs;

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

fn rig() -> Rig {
    let mut state = ConnState::new(Kind::CalDav, epoch(), ts(FROM));
    state.first = Some(First::Send);
    Rig {
        agenda: Agenda::new(),
        state,
        settings: caldav(),
    }
}

fn remote(id: &str, name: &str, changed: Option<i64>) -> RemoteList {
    RemoteList {
        id: id.to_owned(),
        name: name.to_owned(),
        changed: changed.map(ts),
    }
}

impl Rig {
    fn project(&mut self, title: &str) -> ProjectId {
        self.agenda.add_project(title, "", ts(OLD)).unwrap()
    }

    /// A project synced with list `id`: the choice, the link, both with `name`.
    fn synced(&mut self, id: &str, title: &str) -> ProjectId {
        let project = self.project(title);
        self.sync(id, project, title);
        project
    }

    fn sync(&mut self, id: &str, project: ProjectId, name: &str) {
        assert!(self.state.list_synced(id, project, name));
        self.link_project(project, id, OLD);
    }

    fn link_project(&mut self, project: ProjectId, id: &str, ds: i64) {
        let link = Link {
            slot: Slot::Task,
            epoch: epoch(),
            id: self.agenda.add_text(id).unwrap(),
            version: TextRef::EMPTY,
            ds: ts(ds),
            href: TextRef::EMPTY,
            occ: TextRef::EMPTY,
        };
        assert!(self.agenda.set_link(Subject::Project(project), Some(link)));
    }

    fn default_list(&mut self, id: &str) {
        self.state.lists.push(ListChoice {
            id: id.to_owned(),
            name: "Tasks".to_owned(),
            project: 0,
            default: true,
            cursor: None,
        });
    }

    fn chosen(&mut self, id: &str, name: &str) {
        self.state.lists.push(ListChoice {
            id: id.to_owned(),
            name: name.to_owned(),
            project: 0,
            default: false,
            cursor: None,
        });
    }

    fn steps(&self, lists: &[RemoteList]) -> Vec<Step> {
        reconcile(&self.agenda, &self.state, &self.settings, lists)
    }

    fn rename(&mut self, project: ProjectId, title: &str, at: i64) {
        self.agenda.rename_project(project, title, ts(at)).unwrap();
    }

    fn task(&mut self, title: &str, project: ProjectId, due: Option<When>) -> TaskId {
        let title = self.agenda.add_text(title).unwrap();
        self.agenda
            .add_task(|id| {
                let mut body = TaskBody::new(title, project);
                body.due = due;
                Task::new(id, body, Source::Page, ts(OLD))
            })
            .unwrap()
    }

    fn link_task(&mut self, task: TaskId, href: &str, ds: i64) {
        let link = Link {
            slot: Slot::Task,
            epoch: epoch(),
            id: self.agenda.add_text("t-1").unwrap(),
            version: self.agenda.add_text("v1").unwrap(),
            ds: ts(ds),
            href: self.agenda.add_text(href).unwrap(),
            occ: TextRef::EMPTY,
        };
        assert!(self.agenda.set_link(Subject::Task(task), Some(link)));
    }

    fn touch(&mut self, task: TaskId) {
        self.agenda.task_mut(task).unwrap().changed = ts(NEW);
    }

    fn moves(&self) -> Vec<(TaskId, Moved)> {
        moves(&self.agenda, &self.state, &self.settings)
    }
}

fn due(day: u8, clock: Option<(u8, u8)>, agenda: &mut Agenda) -> When {
    When {
        date: CivilDate::new(2026, 11, day).unwrap(),
        clock: clock.and_then(|(h, m)| Clock::new(h, m)),
        zone: agenda.intern_zone("Europe/Berlin").unwrap(),
    }
}

// --- chosen lists become projects ---------------------------------------------

#[test]
fn a_chosen_list_is_matched_by_the_normalised_name_else_made() {
    let mut r = rig();
    let work = r.project("Work");
    r.chosen("l-work", "  WORK ");
    r.chosen("l-home", "Home");
    assert_eq!(
        r.steps(&[
            remote("l-work", "  WORK ", None),
            remote("l-home", "Home", None)
        ]),
        [
            Step::Match {
                list: "l-work".into(),
                project: work,
                name: "  WORK ".into()
            },
            Step::Make {
                list: "l-home".into(),
                name: "Home".into()
            },
        ]
    );
}

#[test]
fn an_alias_of_a_project_matches_too() {
    let mut r = rig();
    let work = r.project("Work");
    r.agenda.set_aliases(work, &["Office"]).unwrap();
    r.chosen("l", "office");
    assert_eq!(
        r.steps(&[remote("l", "office", None)]),
        [Step::Match {
            list: "l".into(),
            project: work,
            name: "office".into()
        }]
    );
}

#[test]
fn the_default_list_is_inbox_whatever_its_name() {
    let mut r = rig();
    r.project("Tasks");
    r.default_list("l-def");
    let lists = [remote("l-def", "My tasks", None)];
    assert_eq!(
        r.steps(&lists),
        [Step::Match {
            list: "l-def".into(),
            project: ProjectId::INBOX,
            name: "My tasks".into()
        }],
        "Inbox, not the project that happens to be called Tasks"
    );
    r.link_project(ProjectId::INBOX, "l-def", OLD);
    r.state.lists[0].name = "My tasks".into();
    assert!(r.steps(&lists).is_empty(), "linked and in step");
    assert_eq!(project_for(&r.state, "l-def"), Some(ProjectId::INBOX));
    assert_eq!(list_for(&r.state, ProjectId::INBOX).unwrap().id, "l-def");
}

#[test]
fn a_taken_name_is_a_clash_not_a_second_project() {
    let mut r = rig();
    let archived = r.project("Old");
    r.agenda.archive_project(archived, true, ts(NEW)).unwrap();
    r.chosen("a", "old");
    r.chosen("b", "Inbox");
    r.chosen("c", "Twin");
    r.chosen("d", "twin");
    r.chosen("e", "   ");
    let lists = [
        remote("a", "old", None),
        remote("b", "Inbox", None),
        remote("c", "Twin", None),
        remote("d", "twin", None),
        remote("e", "   ", None),
    ];
    let clash = |l: &str| Step::Clash { list: l.into() };
    assert_eq!(
        r.steps(&lists),
        [
            clash("a"),
            clash("b"),
            Step::Make {
                list: "c".into(),
                name: "Twin".into()
            },
            clash("d"),
            clash("e"),
        ]
    );
}

#[test]
fn a_project_another_list_has_is_not_matched_again() {
    let mut r = rig();
    r.synced("l-1", "Work");
    r.chosen("l-2", "work");
    assert_eq!(
        r.steps(&[remote("l-1", "Work", None), remote("l-2", "work", None)]),
        [Step::Clash { list: "l-2".into() }]
    );
}

#[test]
fn a_choice_naming_a_project_that_is_there_links_it_without_looking_at_names() {
    let mut r = rig();
    let work = r.project("Work");
    assert!(r.state.list_synced("l", work, "Office"));
    assert_eq!(
        r.steps(&[remote("l", "Office", None)]),
        [Step::Match {
            list: "l".into(),
            project: work,
            name: "Office".into()
        }]
    );
}

// --- renames both ways -----------------------------------------------------------

#[test]
fn a_synced_project_and_list_with_the_same_names_ask_for_nothing() {
    let mut r = rig();
    r.default_list("d");
    r.link_project(ProjectId::INBOX, "d", OLD);
    r.state.lists[0].project = 1;
    r.synced("l", "Work");
    assert!(r
        .steps(&[remote("d", "Tasks", None), remote("l", "Work", Some(NEW))])
        .is_empty());
}

#[test]
fn a_project_renamed_on_the_device_renames_the_list() {
    let mut r = rig();
    let work = r.synced("l", "Work");
    r.rename(work, "Office", NEW);
    assert_eq!(
        r.steps(&[remote("l", "Work", None)]),
        [Step::RenameList {
            project: work,
            list: "l".into(),
            name: "Office".into()
        }]
    );
}

#[test]
fn a_difference_of_case_or_spaces_is_no_rename() {
    let mut r = rig();
    let work = r.synced("l", "Work");
    assert!(r.steps(&[remote("l", "  WORK ", Some(NEW))]).is_empty());
    r.rename(work, "work", NEW);
    assert!(r.steps(&[remote("l", "Work", None)]).is_empty());
}

#[test]
fn a_list_renamed_on_the_other_side_renames_the_project() {
    let mut r = rig();
    let work = r.synced("l", "Work");
    assert_eq!(
        r.steps(&[remote("l", "Office", Some(NEW))]),
        [Step::RenameProject {
            project: work,
            list: "l".into(),
            name: "Office".into()
        }]
    );
}

#[test]
fn both_renamed_the_later_change_wins_and_an_unknown_time_leaves_the_device_in_front() {
    let mut r = rig();
    let work = r.synced("l", "Work");
    r.rename(work, "Desk", 1_500);
    let project = |name: &str| Step::RenameProject {
        project: work,
        list: "l".into(),
        name: name.into(),
    };
    let list = |name: &str| Step::RenameList {
        project: work,
        list: "l".into(),
        name: name.into(),
    };
    assert_eq!(
        r.steps(&[remote("l", "Office", Some(NEW))]),
        [project("Office")]
    );
    assert_eq!(
        r.steps(&[remote("l", "Office", Some(1_400))]),
        [list("Desk")]
    );
    assert_eq!(
        r.steps(&[remote("l", "Office", Some(1_500))]),
        [list("Desk")],
        "a tie"
    );
    assert_eq!(r.steps(&[remote("l", "Office", None)]), [list("Desk")]);
}

#[test]
fn both_renamed_to_the_same_name_only_remember_it() {
    let mut r = rig();
    let work = r.synced("l", "Work");
    r.rename(work, "Office", NEW);
    assert_eq!(
        r.steps(&[remote("l", "Office", Some(NEW))]),
        [Step::Remember {
            project: work,
            list: "l".into(),
            name: "Office".into()
        }]
    );
}

#[test]
fn inbox_keeps_its_name_whoever_renames_the_list() {
    let mut r = rig();
    r.default_list("d");
    r.link_project(ProjectId::INBOX, "d", OLD);
    r.state.lists[0].project = 1;
    assert_eq!(
        r.steps(&[remote("d", "Errands", Some(NEW))]),
        [Step::Remember {
            project: ProjectId::INBOX,
            list: "d".into(),
            name: "Errands".into()
        }]
    );
}

#[test]
fn a_rename_to_a_name_another_project_holds_is_a_clash() {
    let mut r = rig();
    let work = r.synced("l", "Work");
    r.project("Home");
    assert_eq!(
        r.steps(&[remote("l", "home", Some(NEW))]),
        [Step::Clash { list: "l".into() }]
    );
    assert!(r.agenda.project(work).is_some());
}

// --- a list gone or unchosen -----------------------------------------

#[test]
fn a_list_gone_from_the_account_or_unchosen_is_dropped_first() {
    let mut r = rig();
    r.synced("gone", "Gone");
    r.synced("kept", "Kept");
    let unchosen = r.synced("unchosen", "Unchosen");
    r.state.list_dropped("unchosen");
    r.chosen("new", "Fresh");
    let steps = r.steps(&[remote("kept", "Kept", None), remote("new", "Fresh", None)]);
    assert_eq!(
        steps,
        [
            Step::Drop {
                list: "gone".into()
            },
            Step::Drop {
                list: "unchosen".into()
            },
            Step::Make {
                list: "new".into(),
                name: "Fresh".into()
            },
        ]
    );
    assert!(r.agenda.project(unchosen).is_some());
}

#[test]
fn a_list_gone_and_its_link_drop_leave_the_projects_and_tasks_unlinked() {
    let mut r = rig();
    let work = r.synced("gone", "Work");
    let task = r.task("Pay", work, None);
    r.link_task(task, "gone", OLD);
    let steps = r.steps(&[]);
    assert_eq!(
        steps,
        [Step::Drop {
            list: "gone".into()
        }]
    );
    r.agenda.drop_links(Slot::Task, epoch(), Some("gone"));
    assert!(r.state.list_dropped("gone"));
    assert!(r.state.lists.is_empty());
    assert!(r.agenda.project(work).unwrap().link.is_none());
    assert!(
        r.agenda.task(task).unwrap().link.is_none(),
        "the task stays, unlinked"
    );
    assert!(r.steps(&[]).is_empty(), "nothing left to drop");
}

#[test]
fn a_state_of_another_connection_asks_for_nothing() {
    let mut r = rig();
    r.chosen("l", "Work");
    r.state.epoch = Epoch::new(0xaa).unwrap();
    assert!(r.steps(&[remote("l", "Work", None)]).is_empty());
    assert!(r.steps(&[]).is_empty());
}

// --- the state --------------------------------------------------------------------------------

#[test]
fn a_list_made_for_a_device_project_enters_the_state_while_there_is_room() {
    let mut r = rig();
    let a = r.project("A");
    for n in 0..P_CONN_LISTS {
        assert!(r.state.list_synced(&format!("l{n}"), a, "A"));
    }
    assert!(!r.state.list_synced("one-too-many", a, "A"));
    assert!(
        r.state.list_synced("l3", a, "Renamed"),
        "a known list is updated"
    );
    assert_eq!(r.state.lists[3].name, "Renamed");
    assert!(!r.state.list_synced("l3", a, &"x".repeat(129)));
    assert!(!r.state.list_dropped("never"));
}

#[test]
fn the_room_counts_the_chosen_lists_and_a_made_list_takes_one() {
    let mut r = rig();
    for n in 0..P_CONN_LISTS - 1 {
        r.chosen(&format!("c{n}"), &format!("C{n}"));
    }
    let a = r.project("A");
    let b = r.project("B");
    assert_eq!(
        waiting(&r.agenda, &r.state, &r.settings, Slot::Task).lists,
        [a]
    );
    assert!(r.state.list_synced("made", a, "A"));
    let w = waiting(&r.agenda, &r.state, &r.settings, Slot::Task);
    assert!(w.lists.is_empty());
    assert_eq!(w.device_only, [b]);
}

// --- moves -------------------------------------------------------------------------

#[test]
fn a_task_moved_to_another_project_moves_to_its_list() {
    let mut r = rig();
    let work = r.synced("work/", "Work");
    let home = r.synced("home/", "Home");
    let task = r.task("Pay", home, None);
    r.link_task(task, "work/pay.ics", OLD);
    assert!(r.moves().is_empty(), "unchanged since the send");
    r.touch(task);
    assert_eq!(
        r.moves(),
        [(
            task,
            Moved::To {
                from: "work/".into(),
                to: "home/".into()
            }
        )]
    );
    r.agenda.task_mut(task).unwrap().body.project = work;
    assert!(r.moves().is_empty(), "back where its list is");
}

#[test]
fn a_task_moved_to_a_device_only_project_leaves_its_list() {
    let mut r = rig();
    r.synced("work", "Work");
    let alone = r.project("Alone");
    let task = r.task("Pay", alone, None);
    r.link_task(task, "work", OLD);
    r.touch(task);
    assert_eq!(
        r.moves(),
        [(
            task,
            Moved::Leave {
                from: "work".into()
            }
        )]
    );
}

#[test]
fn a_move_needs_a_list_the_link_names() {
    let mut r = rig();
    let work = r.synced("work", "Work");
    let home = r.synced("home", "Home");
    let nameless = r.task("No href", home, None);
    let strange = r.task("Strange", home, None);
    let prefix = r.task("Prefix of an id", home, None);
    r.link_task(nameless, "", OLD);
    r.link_task(strange, "elsewhere", OLD);
    r.link_task(prefix, "work-2", OLD);
    for t in [nameless, strange, prefix] {
        r.touch(t);
    }
    assert!(r.moves().is_empty(), "no `/`: only an equal id counts");
    assert!(r.agenda.project(work).is_some());
}

#[test]
fn the_longest_collection_wins_and_other_connections_tasks_are_not_moved() {
    let mut r = rig();
    r.synced("/dav/", "Root");
    r.synced("/dav/sub/", "Sub");
    let home = r.synced("/home/", "Home");
    let a = r.task("A", home, None);
    r.link_task(a, "/dav/sub/a.ics", OLD);
    r.touch(a);
    let b = r.task("B", home, None);
    r.link_task(b, "/dav/b.ics", OLD);
    r.touch(b);
    let foreign = r.task("Foreign", home, None);
    r.link_task(foreign, "/dav/f.ics", OLD);
    let mut link = r.agenda.task(foreign).unwrap().link.unwrap();
    link.epoch = Epoch::new(0xaa).unwrap();
    r.agenda.set_link(Subject::Task(foreign), Some(link));
    r.touch(foreign);
    let moved = r.moves();
    let to = |from: &str| Moved::To {
        from: from.into(),
        to: "/home/".into(),
    };
    assert_eq!(moved, [(a, to("/dav/sub/")), (b, to("/dav/"))]);
}

// --- a remote move: a delete and a new task in another list ---------------------

#[test]
fn a_delete_and_a_new_task_of_the_same_title_and_due_are_one_move() {
    let mut r = rig();
    let work = r.synced("w", "Work");
    let home = r.synced("h", "Home");
    let d = due(20, Some((9, 30)), &mut r.agenda);
    let old = r.task("Pay the rent", work, Some(d));
    let new = r.task("  pay the RENT", home, Some(d));
    assert_eq!(
        recognise(&r.agenda, &[old], &[new]),
        [Merge {
            keep: old,
            created: new
        }]
    );
}

#[test]
fn a_date_alone_matches_a_date_and_time_since_to_do_and_google_lose_the_time() {
    let mut r = rig();
    let work = r.synced("w", "Work");
    let home = r.synced("h", "Home");
    let timed = due(20, Some((9, 30)), &mut r.agenda);
    let day = due(20, None, &mut r.agenda);
    let old = r.task("Pay", work, Some(timed));
    let new = r.task("Pay", home, Some(day));
    assert_eq!(recognise(&r.agenda, &[old], &[new]).len(), 1);
    assert_eq!(recognise(&r.agenda, &[new], &[old]).len(), 1);
}

#[test]
fn another_title_due_or_the_same_project_is_no_move() {
    let mut r = rig();
    let work = r.synced("w", "Work");
    let home = r.synced("h", "Home");
    let d = due(20, None, &mut r.agenda);
    let other_day = due(21, None, &mut r.agenda);
    let at_nine = due(20, Some((9, 0)), &mut r.agenda);
    let at_ten = due(20, Some((10, 0)), &mut r.agenda);
    let old = r.task("Pay", work, Some(d));
    let title = r.task("Pay later", home, Some(d));
    let day = r.task("Pay", home, Some(other_day));
    let none = r.task("Pay", home, None);
    let same = r.task("Pay", work, Some(d));
    let empty = r.task("  ", home, Some(d));
    let timed = r.task("Pay", work, Some(at_nine));
    let clock = r.task("Pay", home, Some(at_ten));
    for new in [title, day, none, same, empty] {
        assert!(recognise(&r.agenda, &[old], &[new]).is_empty(), "{new:?}");
    }
    assert!(recognise(&r.agenda, &[empty], &[empty]).is_empty());
    assert!(
        recognise(&r.agenda, &[timed], &[clock]).is_empty(),
        "two different times"
    );
}

#[test]
fn moves_pair_one_to_one_in_order_and_a_missing_task_is_skipped() {
    let mut r = rig();
    let work = r.synced("w", "Work");
    let home = r.synced("h", "Home");
    let old_a = r.task("Pay", work, None);
    let old_b = r.task("Pay", work, None);
    let new_a = r.task("Pay", home, None);
    let new_b = r.task("Pay", home, None);
    let gone = TaskId::new(999).unwrap();
    assert_eq!(
        recognise(&r.agenda, &[old_a, gone, old_b], &[new_a, new_b]),
        [
            Merge {
                keep: old_a,
                created: new_a
            },
            Merge {
                keep: old_b,
                created: new_b
            }
        ]
    );
    assert_eq!(recognise(&r.agenda, &[old_a, old_b], &[new_a]).len(), 1);
    assert!(recognise(&r.agenda, &[], &[new_a]).is_empty());
}

#[test]
fn a_remote_move_into_a_list_is_that_lists_project() {
    let mut r = rig();
    let work = r.synced("w", "Work");
    r.default_list("d");
    assert_eq!(project_for(&r.state, "w"), Some(work));
    assert_eq!(project_for(&r.state, "d"), Some(ProjectId::INBOX));
    assert_eq!(project_for(&r.state, "nope"), None);
    r.chosen("unmatched", "Fresh");
    assert_eq!(project_for(&r.state, "unmatched"), None);
}
