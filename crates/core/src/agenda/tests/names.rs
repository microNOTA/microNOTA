// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page's edits of projects and tags as records: each plan is applied with the journal's own `apply`.

use super::model::ts;
use crate::agenda::edit::{plan_edit, Edit, Env, Planned, ProjectEdit, Rejected, TagEdit};
use crate::agenda::journal::{apply, validate, Op, Record};
use crate::agenda::model::{
    Agenda, Error, MemoRecord, ProjectId, Source, TagId, Task, TaskBody, TaskId,
};
use crate::recording::RecordingId;
use crate::settings::Invalid;
use crate::time::UnixSecs;

fn env(now: i64) -> Env<'static> {
    Env {
        now: Some(ts(now)),
        zone: "Europe/Berlin",
    }
}

fn rec(n: u32) -> RecordingId {
    RecordingId::new(n).unwrap()
}

fn store(a: &mut Agenda, planned: &Planned) {
    let record = Record {
        src: None,
        cmd: None,
        seq: 1,
        at: planned.at.get(),
        op: planned.op.clone(),
    };
    validate(a, &record).expect("the plan validates");
    apply(a, &record).expect("and applies");
}

fn project(a: &mut Agenda, title: &str, now: i64) -> ProjectId {
    let edit = Edit::Project(ProjectEdit::New {
        title: title.into(),
        description: String::new(),
    });
    let planned = plan_edit(a, &edit, &env(now)).unwrap();
    let id = a.next_ids().project;
    store(a, &planned);
    ProjectId::new(id).unwrap()
}

fn tag(a: &mut Agenda, title: &str, now: i64) -> TagId {
    a.add_tag(title, ts(now)).unwrap()
}

fn stamp_of(a: &Agenda, id: ProjectId) -> UnixSecs {
    a.project(id).unwrap().changed
}

fn plan(a: &Agenda, edit: Edit, now: i64) -> Result<Planned, Rejected> {
    plan_edit(a, &edit, &env(now))
}

fn task_in(a: &mut Agenda, project: ProjectId, tags: &[TagId], source: Source) -> TaskId {
    let title = a.add_text("A task").unwrap();
    let list = a.add_ids(tags).unwrap();
    a.add_task(|id| {
        let mut body = TaskBody::new(title, project);
        body.tags = list;
        Task::new(id, body, source, ts(10))
    })
    .unwrap()
}

fn memo_naming(a: &mut Agenda, n: u32, projects: &[ProjectId], tags: &[TagId]) {
    let model = a.intern_model("gpt-test").unwrap();
    let record = MemoRecord {
        memo: rec(n),
        title: a.add_text("A memo").unwrap(),
        summary: Default::default(),
        tags: a.add_ids(tags).unwrap(),
        people: Default::default(),
        projects: a.add_ids(projects).unwrap(),
        tasks: Default::default(),
        events: Default::default(),
        changes: Default::default(),
        notes: Default::default(),
        model,
        schema: 2,
        at: ts(1_000),
        usage: None,
    };
    a.add_memo(record).unwrap();
}

#[test]
fn a_new_project_is_trimmed_ordered_and_stamped() {
    let mut a = Agenda::new();
    let first = project(&mut a, "  Kitchen ", 100);
    let second = project(&mut a, "Garden", 200);
    assert_eq!(a.text(a.project(first).unwrap().title), "Kitchen");
    assert!(a.project(second).unwrap().order > a.project(first).unwrap().order);
    assert_eq!(stamp_of(&a, second), ts(200));
}

#[test]
fn a_name_is_checked_before_anything_is_planned() {
    let mut a = Agenda::new();
    project(&mut a, "Kitchen", 100);
    let new = |title: &str| {
        Edit::Project(ProjectEdit::New {
            title: title.into(),
            description: String::new(),
        })
    };
    assert_eq!(
        plan(&a, new("   "), 200).unwrap_err(),
        Rejected::Invalid(Invalid::TitleEmpty)
    );
    let long = "x".repeat(41);
    assert_eq!(
        plan(&a, new(&long), 200).unwrap_err(),
        Rejected::Invalid(Invalid::TextLong { chars: 41, max: 40 })
    );
}

#[test]
fn a_name_that_exists_by_key_is_refused() {
    let mut a = Agenda::new();
    let kitchen = project(&mut a, "Küche", 100);
    let edit = Edit::Project(ProjectEdit::New {
        title: " KUCHE".into(),
        description: String::new(),
    });
    assert_eq!(
        plan(&a, edit, 200).unwrap_err(),
        Rejected::Refused(Error::Held(kitchen)),
        "the refusal names the holder"
    );
}

#[test]
fn a_rename_keeps_the_archive_flag_and_stamps_the_project() {
    let mut a = Agenda::new();
    let id = project(&mut a, "Kitchen", 100);
    let edit = Edit::Project(ProjectEdit::Archive {
        id,
        seen: stamp_of(&a, id),
        archived: true,
    });
    let planned = plan(&a, edit, 150).unwrap();
    store(&mut a, &planned);
    let edit = Edit::Project(ProjectEdit::Rename {
        id,
        seen: stamp_of(&a, id),
        title: "Remodel".into(),
        description: "The big one".into(),
    });
    let planned = plan(&a, edit, 200).unwrap();
    store(&mut a, &planned);
    let renamed = a.project(id).unwrap();
    assert_eq!(a.text(renamed.title), "Remodel");
    assert_eq!(a.text(renamed.description), "The big one");
    assert!(renamed.archived);
    assert_eq!(renamed.changed, ts(200));
}

#[test]
fn a_stale_stamp_and_a_missing_project_change_nothing() {
    let mut a = Agenda::new();
    let id = project(&mut a, "Kitchen", 100);
    let stale = Edit::Project(ProjectEdit::Delete { id, seen: ts(99) });
    assert_eq!(plan(&a, stale, 200).unwrap_err(), Rejected::ChangedSince);
    let gone = Edit::Project(ProjectEdit::Delete {
        id: ProjectId::new(77).unwrap(),
        seen: ts(100),
    });
    assert_eq!(plan(&a, gone, 200).unwrap_err(), Rejected::Gone);
}

#[test]
fn a_stamp_rises_when_the_clock_is_behind() {
    let mut a = Agenda::new();
    let id = project(&mut a, "Kitchen", 500);
    let edit = Edit::Project(ProjectEdit::Rename {
        id,
        seen: stamp_of(&a, id),
        title: "Kitchen 2".into(),
        description: String::new(),
    });
    assert_eq!(plan(&a, edit, 100).unwrap().at, ts(501));
}

#[test]
fn inbox_stays_as_it_is() {
    let a = Agenda::new();
    let seen = stamp_of(&a, ProjectId::INBOX);
    let inbox = ProjectId::INBOX;
    let refused = |edit: ProjectEdit| plan(&a, Edit::Project(edit), 200).unwrap_err();
    assert_eq!(
        refused(ProjectEdit::Rename {
            id: inbox,
            seen,
            title: "Elsewhere".into(),
            description: String::new(),
        }),
        Rejected::Refused(Error::Inbox)
    );
    assert_eq!(
        refused(ProjectEdit::Archive {
            id: inbox,
            seen,
            archived: true,
        }),
        Rejected::Refused(Error::Inbox)
    );
    assert_eq!(
        refused(ProjectEdit::Delete { id: inbox, seen }),
        Rejected::Refused(Error::Inbox)
    );
    let mut b = Agenda::new();
    let other = project(&mut b, "Kitchen", 100);
    let seen = stamp_of(&b, inbox);
    let merge = Edit::Project(ProjectEdit::Merge {
        id: inbox,
        seen,
        into: other,
        alias: false,
    });
    assert_eq!(
        plan(&b, merge, 200).unwrap_err(),
        Rejected::Refused(Error::Inbox)
    );
    let describe = Edit::Project(ProjectEdit::Rename {
        id: inbox,
        seen,
        title: "inbox".into(),
        description: "Where things land".into(),
    });
    assert!(plan(&b, describe, 200).is_ok());
}

/// A new name or a rename equal to another project's alias is refused naming it.
#[test]
fn a_name_that_is_another_projects_alias_is_refused_naming_it() {
    let mut a = Agenda::new();
    let nota = project(&mut a, "microNOTA", 100);
    let home = project(&mut a, "Home", 100);
    a.set_aliases(nota, &["Nota project"]).unwrap();
    let new = Edit::Project(ProjectEdit::New {
        title: "NOTA-project".into(),
        description: String::new(),
    });
    assert_eq!(
        plan(&a, new, 200).unwrap_err(),
        Rejected::Refused(Error::Held(nota))
    );
    let rename = Edit::Project(ProjectEdit::Rename {
        id: home,
        seen: ts(100),
        title: "nota project".into(),
        description: String::new(),
    });
    assert_eq!(
        plan(&a, rename, 200).unwrap_err(),
        Rejected::Refused(Error::Held(nota))
    );
}

/// A rename keeps the aliases (the row is the project's own) and takes one that is the new name.
#[test]
fn a_rename_keeps_the_aliases_and_drops_the_one_that_became_the_name() {
    let mut a = Agenda::new();
    let nota = project(&mut a, "microNOTA", 100);
    a.set_aliases(nota, &["Nota", "Project N"]).unwrap();
    let rename = |title: &str, seen: i64| {
        Edit::Project(ProjectEdit::Rename {
            id: nota,
            seen: ts(seen),
            title: title.into(),
            description: String::new(),
        })
    };
    let planned = plan(&a, rename("Nota", 100), 200).unwrap();
    store(&mut a, &planned);
    assert_eq!(a.aliases(nota).collect::<Vec<_>>(), ["Project N"]);
    let planned = plan(&a, rename("Notes", 200), 300).unwrap();
    store(&mut a, &planned);
    assert_eq!(a.aliases(nota).collect::<Vec<_>>(), ["Project N"], "kept");
}

#[test]
fn a_rename_to_another_projects_name_is_refused_but_to_its_own_in_another_case_is_not() {
    let mut a = Agenda::new();
    let kitchen = project(&mut a, "Kitchen", 100);
    let garden = project(&mut a, "Garden", 100);
    let rename = |title: &str| {
        Edit::Project(ProjectEdit::Rename {
            id: kitchen,
            seen: ts(100),
            title: title.into(),
            description: String::new(),
        })
    };
    assert_eq!(
        plan(&a, rename("garden"), 200).unwrap_err(),
        Rejected::Refused(Error::Held(garden))
    );
    assert!(plan(&a, rename("KITCHEN"), 200).is_ok());
}

#[test]
fn a_merge_moves_the_tasks_and_names_the_memos_to_write_again() {
    let mut a = Agenda::new();
    let from = project(&mut a, "Kitchen", 100);
    let into = project(&mut a, "House", 100);
    let made = task_in(&mut a, from, &[], Source::Memo(rec(4)));
    task_in(&mut a, from, &[], Source::Page);
    memo_naming(&mut a, 7, &[from], &[]);
    memo_naming(&mut a, 9, &[into], &[]);
    let edit = Edit::Project(ProjectEdit::Merge {
        id: from,
        seen: ts(100),
        into,
        alias: false,
    });
    let planned = plan(&a, edit, 300).unwrap();
    assert_eq!(planned.memos, [rec(4), rec(7)]);
    store(&mut a, &planned);
    assert!(a.project(from).is_none());
    assert_eq!(a.task(made).unwrap().body.project, into);
    assert_eq!(a.task(made).unwrap().changed, ts(300));
}

#[test]
fn a_merge_needs_another_project_that_is_not_archived() {
    let mut a = Agenda::new();
    let from = project(&mut a, "Kitchen", 100);
    let archived = project(&mut a, "Old", 100);
    let seen = ts(100);
    let archive = Edit::Project(ProjectEdit::Archive {
        id: archived,
        seen,
        archived: true,
    });
    let planned = plan(&a, archive, 150).unwrap();
    store(&mut a, &planned);
    let merge = |into: ProjectId| {
        Edit::Project(ProjectEdit::Merge {
            id: from,
            seen,
            into,
            alias: false,
        })
    };
    assert!(plan(&a, merge(archived), 200).is_err());
    assert_eq!(
        plan(&a, merge(from), 200).unwrap_err(),
        Rejected::Refused(Error::Exists)
    );
    assert_eq!(
        plan(&a, merge(ProjectId::new(50).unwrap()), 200).unwrap_err(),
        Rejected::Gone
    );
}

#[test]
fn a_delete_sends_the_tasks_to_inbox() {
    let mut a = Agenda::new();
    let id = project(&mut a, "Kitchen", 100);
    let task = task_in(&mut a, id, &[], Source::Page);
    let edit = Edit::Project(ProjectEdit::Delete { id, seen: ts(100) });
    let planned = plan(&a, edit, 300).unwrap();
    assert!(matches!(planned.op, Op::ProjectDelete { .. }));
    store(&mut a, &planned);
    assert!(a.project(id).is_none());
    assert_eq!(a.task(task).unwrap().body.project, ProjectId::INBOX);
}

#[test]
fn tags_are_renamed_merged_and_deleted_by_stamp() {
    let mut a = Agenda::new();
    let work = tag(&mut a, "work", 100);
    let job = tag(&mut a, "job", 100);
    let made = task_in(&mut a, ProjectId::INBOX, &[work], Source::Memo(rec(3)));
    memo_naming(&mut a, 5, &[], &[work]);

    let rename = |title: &str, seen: i64| {
        Edit::Tag(TagEdit::Rename {
            id: work,
            seen: ts(seen),
            title: title.into(),
        })
    };
    assert_eq!(
        plan(&a, rename("Job", 100), 200).unwrap_err(),
        Rejected::Refused(Error::Exists)
    );
    assert_eq!(
        plan(&a, rename("Work 2", 99), 200).unwrap_err(),
        Rejected::ChangedSince
    );
    assert_eq!(
        plan(&a, rename("  ", 100), 200).unwrap_err(),
        Rejected::Invalid(Invalid::TitleEmpty)
    );
    let planned = plan(&a, rename("Work 2", 100), 200).unwrap();
    assert_eq!(planned.memos, [rec(3), rec(5)]);
    store(&mut a, &planned);
    assert_eq!(a.text(a.tag(work).unwrap().name), "Work 2");

    let merge = Edit::Tag(TagEdit::Merge {
        id: work,
        seen: ts(200),
        into: job,
    });
    let planned = plan(&a, merge, 300).unwrap();
    store(&mut a, &planned);
    assert!(a.tag(work).is_none());
    let tags: Vec<TagId> = a.ids(a.task(made).unwrap().body.tags).collect();
    assert_eq!(tags, [job]);

    let delete = Edit::Tag(TagEdit::Delete {
        id: job,
        seen: ts(100),
    });
    let planned = plan(&a, delete, 400).unwrap();
    assert_eq!(planned.memos, [rec(3), rec(5)]);
    store(&mut a, &planned);
    assert!(a.tag(job).is_none());
}

#[test]
fn a_tag_cannot_merge_into_itself_or_into_nothing() {
    let mut a = Agenda::new();
    let work = tag(&mut a, "work", 100);
    let merge = |into: TagId| {
        Edit::Tag(TagEdit::Merge {
            id: work,
            seen: ts(100),
            into,
        })
    };
    assert_eq!(
        plan(&a, merge(work), 200).unwrap_err(),
        Rejected::Refused(Error::Exists)
    );
    assert_eq!(
        plan(&a, merge(TagId::new(40).unwrap()), 200).unwrap_err(),
        Rejected::Gone
    );
}

#[test]
fn a_full_agenda_refuses_a_new_project() {
    let mut a = Agenda::new();
    let slots = a.slots().projects;
    for n in 0..slots {
        project(&mut a, &format!("P{n}"), 100);
    }
    let edit = Edit::Project(ProjectEdit::New {
        title: "One more".into(),
        description: String::new(),
    });
    assert!(matches!(
        plan(&a, edit, 200).unwrap_err(),
        Rejected::Refused(Error::Full(_))
    ));
}

#[test]
fn debug_prints_ids_and_never_the_words() {
    let shown = format!(
        "{:?} {:?}",
        Edit::Project(ProjectEdit::New {
            title: "Secret plan".into(),
            description: "Secret".into(),
        }),
        Edit::Tag(TagEdit::Rename {
            id: TagId::new(2).unwrap(),
            seen: ts(1),
            title: "Secret".into(),
        })
    );
    assert!(!shown.contains("Secret"));
    assert!(shown.contains("NewProject") && shown.contains("RenameTag(2)"));
}

fn alias_edit(id: ProjectId, seen: i64, alias: &str) -> Edit {
    Edit::Project(ProjectEdit::AddAlias {
        id,
        seen: ts(seen),
        alias: alias.into(),
    })
}

/// An alias is added with a rising stamp, found by the name lookups and kept by
/// the page's other edits; a second edit with the old stamp is `ChangedSince`.
#[test]
fn an_alias_is_added_stamped_and_found_like_a_name() {
    let mut a = Agenda::new();
    let nota = project(&mut a, "microNOTA", 100);
    let planned = plan(&a, alias_edit(nota, 100, "  Nota project "), 200).unwrap();
    assert!(planned.memos.is_empty(), "no memo shows an alias");
    store(&mut a, &planned);
    assert_eq!(a.aliases(nota).collect::<Vec<_>>(), ["Nota project"]);
    assert_eq!(a.project_by_name("NOTA PROJECT"), Some(nota));
    assert_eq!(stamp_of(&a, nota), ts(200));
    assert_eq!(
        plan(&a, alias_edit(nota, 100, "Other"), 300).unwrap_err(),
        Rejected::ChangedSince
    );
    let planned = plan(&a, alias_edit(nota, 200, "Nota"), 150).unwrap();
    store(&mut a, &planned);
    assert_eq!(stamp_of(&a, nota), ts(201), "the stamp rises strictly");
    assert_eq!(a.aliases(nota).count(), 2);
}

/// An alias equal to another project's name or alias names that project; one
/// equal to the project's own name or alias names the project itself.
#[test]
fn an_alias_another_project_holds_is_refused_naming_it() {
    let mut a = Agenda::new();
    let nota = project(&mut a, "microNOTA", 100);
    let home = project(&mut a, "Home", 100);
    a.set_aliases(home, &["Flat"]).unwrap();
    for (text, holder) in [
        ("home", home),
        ("FLAT", home),
        ("Fläť", home),
        ("micronota", nota),
    ] {
        assert_eq!(
            plan(&a, alias_edit(nota, 100, text), 200).unwrap_err(),
            Rejected::Refused(Error::Held(holder)),
            "{text}"
        );
    }
}

#[test]
fn an_alias_that_is_empty_too_long_or_over_the_limit_is_refused() {
    let mut a = Agenda::new();
    let nota = project(&mut a, "microNOTA", 100);
    for text in ["", "   "] {
        assert_eq!(
            plan(&a, alias_edit(nota, 100, text), 200).unwrap_err(),
            Rejected::Invalid(Invalid::TitleEmpty),
            "{text:?}"
        );
    }
    let long = "x".repeat(crate::params::K_NAME_MAX + 1);
    assert!(matches!(
        plan(&a, alias_edit(nota, 100, &long), 200).unwrap_err(),
        Rejected::Invalid(Invalid::TextLong { .. })
    ));
    a.set_aliases(nota, &["a1", "a2", "a3", "a4", "a5"])
        .unwrap();
    assert_eq!(
        plan(&a, alias_edit(nota, 100, "a6"), 200).unwrap_err(),
        Rejected::Refused(Error::TooLong)
    );
    let inbox = ProjectId::INBOX;
    assert_eq!(
        plan(&a, alias_edit(inbox, 0, "Unsorted"), 200).unwrap_err(),
        Rejected::Refused(Error::Inbox)
    );
}

#[test]
fn an_alias_is_removed_by_its_key_and_one_that_is_not_there_is_no_change() {
    let mut a = Agenda::new();
    let nota = project(&mut a, "microNOTA", 100);
    a.set_aliases(nota, &["Nota project", "Project N"]).unwrap();
    let remove = |seen: i64, text: &str| {
        Edit::Project(ProjectEdit::RemoveAlias {
            id: nota,
            seen: ts(seen),
            alias: text.into(),
        })
    };
    let planned = plan(&a, remove(100, "nota PROJECT"), 200).unwrap();
    store(&mut a, &planned);
    assert_eq!(a.aliases(nota).collect::<Vec<_>>(), ["Project N"]);
    assert_eq!(a.project_by_name("Nota project"), None);
    assert_eq!(
        plan(&a, remove(200, "Nota project"), 300).unwrap_err(),
        Rejected::Unchanged
    );
    assert_eq!(
        plan(&a, remove(100, "Project N"), 300).unwrap_err(),
        Rejected::ChangedSince
    );
}

/// The merge plan carries the offer to the record; Debug prints ids only.
#[test]
fn a_merge_plan_carries_the_offer_to_keep_the_name() {
    let mut a = Agenda::new();
    let from = project(&mut a, "Kitchen", 100);
    let into = project(&mut a, "House", 100);
    let merge = |alias: bool| {
        Edit::Project(ProjectEdit::Merge {
            id: from,
            seen: ts(100),
            into,
            alias,
        })
    };
    let planned = plan(&a, merge(true), 200).unwrap();
    assert_eq!(
        planned.op,
        Op::ProjectMerge {
            from: from.get(),
            into: into.get(),
            alias: true
        }
    );
    store(&mut a, &planned);
    assert_eq!(a.aliases(into).collect::<Vec<_>>(), ["Kitchen"]);
    assert_eq!(a.project_by_name("kitchen"), Some(into));
    let shown = format!("{:?}", alias_edit(into, 1, "secret words"));
    assert!(!shown.contains("secret"), "{shown}");
}

fn parent_edit(id: ProjectId, seen: i64, parent: Option<ProjectId>) -> Edit {
    Edit::Project(ProjectEdit::SetParent {
        id,
        seen: ts(seen),
        parent,
    })
}

/// A project goes under a parent and out again, as a `project.set` that
/// stamps the project (strictly rising) and not the parent, and no memo copy is rewritten.
#[test]
fn a_project_goes_under_a_parent_and_out_again_with_a_rising_stamp() {
    let mut a = Agenda::new();
    let work = project(&mut a, "Work", 100);
    let alpha = project(&mut a, "Alpha", 100);
    let planned = plan(&a, parent_edit(alpha, 100, Some(work)), 200).unwrap();
    assert!(planned.memos.is_empty());
    store(&mut a, &planned);
    assert_eq!(a.parent_of(alpha), Some(work));
    assert_eq!(stamp_of(&a, alpha), ts(200));
    assert_eq!(
        stamp_of(&a, work),
        ts(100),
        "the parent's card is unchanged"
    );
    assert_eq!(
        plan(&a, parent_edit(alpha, 100, None), 300).unwrap_err(),
        Rejected::ChangedSince
    );
    let planned = plan(&a, parent_edit(alpha, 200, None), 150).unwrap();
    store(&mut a, &planned);
    assert_eq!(a.parent_of(alpha), None);
    assert_eq!(stamp_of(&a, alpha), ts(201), "the stamp rises strictly");
}

#[test]
fn a_parent_that_is_already_the_parent_is_no_change() {
    let mut a = Agenda::new();
    let work = project(&mut a, "Work", 100);
    let alpha = project(&mut a, "Alpha", 100);
    assert_eq!(
        plan(&a, parent_edit(alpha, 100, None), 200).unwrap_err(),
        Rejected::Unchanged
    );
    let planned = plan(&a, parent_edit(alpha, 100, Some(work)), 200).unwrap();
    store(&mut a, &planned);
    assert_eq!(
        plan(&a, parent_edit(alpha, 200, Some(work)), 300).unwrap_err(),
        Rejected::Unchanged
    );
}

/// One level only, `Inbox` neither side, a live parent (`P_SUBPROJECT_DEPTH`).
#[test]
fn the_parent_rules_refuse_inbox_itself_a_second_level_and_an_archived_parent() {
    let mut a = Agenda::new();
    let work = project(&mut a, "Work", 100);
    let alpha = project(&mut a, "Alpha", 100);
    let home = project(&mut a, "Home", 100);
    let old = project(&mut a, "Old", 100);
    let planned = plan(&a, parent_edit(alpha, 100, Some(work)), 200).unwrap();
    store(&mut a, &planned);
    a.archive_project(old, true, ts(150)).unwrap();
    let refused = |error| Rejected::Refused(error);
    let inbox = ProjectId::INBOX;
    for (id, seen, parent, error) in [
        (inbox, 0, Some(work), Error::Inbox),
        (home, 100, Some(inbox), Error::Parent),
        (home, 100, Some(home), Error::Parent),
        (home, 100, Some(alpha), Error::Parent),
        (work, 100, Some(home), Error::Parent),
        (home, 100, Some(old), Error::Parent),
        (home, 100, Some(ProjectId::new(77).unwrap()), Error::Missing),
    ] {
        assert_eq!(
            plan(&a, parent_edit(id, seen, parent), 300).unwrap_err(),
            refused(error),
            "{id:?} under {parent:?}"
        );
    }
}

/// The cascade: a page holding a sub-project's stamp is stale once its
/// parent was archived; a merge of a parent lifts its sub-projects and moves its own tasks only.
#[test]
fn archiving_a_parent_restamps_its_sub_projects_and_merging_one_lifts_them() {
    let mut a = Agenda::new();
    let work = project(&mut a, "Work", 100);
    let alpha = project(&mut a, "Alpha", 100);
    let home = project(&mut a, "Home", 100);
    let planned = plan(&a, parent_edit(alpha, 100, Some(work)), 150).unwrap();
    store(&mut a, &planned);
    let seen = stamp_of(&a, alpha).get();
    task_in(&mut a, work, &[], Source::Page);
    let kept = task_in(&mut a, alpha, &[], Source::Page);
    let archive = Edit::Project(ProjectEdit::Archive {
        id: work,
        seen: ts(100),
        archived: true,
    });
    let planned = plan(&a, archive, 200).unwrap();
    store(&mut a, &planned);
    assert!(a.project(alpha).unwrap().archived);
    assert_eq!(
        plan(&a, parent_edit(alpha, seen, None), 300).unwrap_err(),
        Rejected::ChangedSince,
        "the sub-project's stamp moved with the parent's archive"
    );
    a.archive_project(work, false, ts(210)).unwrap();
    a.archive_project(alpha, false, ts(210)).unwrap();
    let merge = Edit::Project(ProjectEdit::Merge {
        id: work,
        seen: stamp_of(&a, work),
        into: home,
        alias: false,
    });
    let planned = plan(&a, merge, 400).unwrap();
    store(&mut a, &planned);
    assert!(a.project(work).is_none());
    assert_eq!(a.parent_of(alpha), None, "lifted, not moved under Home");
    assert_eq!(a.task(kept).unwrap().body.project, alpha);
    assert_eq!(
        a.tasks_in(home).count(),
        1,
        "only the parent's own task moved"
    );
}

#[test]
fn a_set_parent_edit_prints_ids_only() {
    let shown = format!(
        "{:?} {:?}",
        parent_edit(
            ProjectId::new(3).unwrap(),
            1,
            Some(ProjectId::new(2).unwrap())
        ),
        parent_edit(ProjectId::new(3).unwrap(), 1, None)
    );
    assert_eq!(shown, "SetParent(3, Some(2)) SetParent(3, None)");
}
