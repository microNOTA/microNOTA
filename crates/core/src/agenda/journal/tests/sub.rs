// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sub-projects in the journal, the snapshot and the image:
//! the row's `parent`, what validate and apply refuse alike, the cascade of an archive, the lift of a
//! delete or merge, a sub-project line before its parent's, and a card of today read unchanged.

use super::fixture::{canon, project, put, rec, task};
use crate::agenda::journal::{
    apply, decode_record, encode_record, read_snapshot, validate, Crc32, Error, Op, ProjectRow,
};
use crate::agenda::model::image::{decode, encode, ImageError, IMAGE_SCHEMA};
use crate::agenda::model::{Agenda, Error as Model, ProjectId};
use crate::packed::Packed;

fn pid(n: u32) -> ProjectId {
    ProjectId::new(n).unwrap()
}

fn row(id: u32, title: &str, parent: Option<u32>) -> ProjectRow {
    ProjectRow {
        parent,
        ..project(id, title, id)
    }
}

fn set(id: u32, title: &str, parent: Option<u32>) -> Op {
    Op::ProjectSet {
        project: row(id, title, parent),
    }
}

/// `Work` (2) with `Alpha` (3) and `Beta` (4) under it, `Home` (5) on its own.
fn tree() -> Agenda {
    let mut a = Agenda::new();
    for (seq, op) in [
        set(2, "Work", None),
        set(3, "Alpha", Some(2)),
        set(4, "Beta", Some(2)),
        set(5, "Home", None),
    ]
    .into_iter()
    .enumerate()
    {
        put(&mut a, seq as u64 + 1, 100, op);
    }
    a
}

fn refused(a: &mut Agenda, op: Op) -> Error {
    let before = canon(a, 0);
    let record = rec(20, 600, op);
    let err = apply(a, &record).expect_err("the record is refused");
    assert_eq!(validate(a, &record), Err(err));
    assert_eq!(
        canon(a, 0),
        before,
        "a refused record leaves nothing behind"
    );
    err
}

/// A row puts a project under a parent, moves it and takes it out again.
#[test]
fn a_project_row_sets_moves_and_clears_the_parent() {
    let mut a = tree();
    assert_eq!(a.parent_of(pid(3)), Some(pid(2)));
    assert_eq!(a.parent_of(pid(2)), None);
    put(&mut a, 6, 110, set(3, "Alpha", Some(5)));
    assert_eq!(a.parent_of(pid(3)), Some(pid(5)));
    put(&mut a, 7, 120, set(3, "Alpha", None));
    assert_eq!(a.parent_of(pid(3)), None);
    put(&mut a, 8, 130, set(3, "Alpha 2", None));
    assert_eq!(a.parent_of(pid(3)), None, "a rename keeps it");
}

/// The rows validate and apply refuse the same way, whatever the order the page or an import sends.
#[test]
fn a_row_that_cannot_nest_is_refused_by_validate_and_apply_alike() {
    let mut a = tree();
    let depth = Error::Agenda(Model::Parent);
    assert_eq!(
        refused(&mut a, set(5, "Home", Some(3))),
        depth,
        "under a child"
    );
    assert_eq!(
        refused(&mut a, set(2, "Work", Some(5))),
        depth,
        "has children"
    );
    assert_eq!(
        refused(&mut a, set(5, "Home", Some(1))),
        Error::Bad,
        "under Inbox"
    );
    assert_eq!(
        refused(&mut a, set(5, "Home", Some(5))),
        Error::Bad,
        "itself"
    );
    assert_eq!(
        refused(&mut a, set(1, "Inbox", Some(2))),
        Error::Bad,
        "Inbox as a child"
    );
    assert!(matches!(
        refused(&mut a, set(5, "Home", Some(99))),
        Error::Agenda(Model::Missing)
    ));
    assert!(matches!(
        refused(&mut a, set(6, "New", Some(99))),
        Error::Agenda(Model::Missing)
    ));
}

/// Archiving a parent by its row archives the sub-projects; a rename (the row says
/// archived again) does not touch one that was restored.
#[test]
fn archiving_a_parents_row_archives_its_sub_projects() {
    let mut a = tree();
    let mut work = row(2, "Work", None);
    work.archived = true;
    work.changed = 200;
    put(
        &mut a,
        6,
        200,
        Op::ProjectSet {
            project: work.clone(),
        },
    );
    for n in [2, 3, 4] {
        assert!(a.project(pid(n)).unwrap().archived, "{n}");
    }
    assert!(!a.project(pid(5)).unwrap().archived);
    let mut alpha = row(3, "Alpha", Some(2));
    alpha.changed = 210;
    put(&mut a, 7, 210, Op::ProjectSet { project: alpha });
    work.title = "Work 2".to_owned();
    put(&mut a, 8, 220, Op::ProjectSet { project: work });
    assert!(
        !a.project(pid(3)).unwrap().archived,
        "restored since, left alone"
    );
}

/// Deleting a parent lifts its sub-projects, their tasks stay with them; so does
/// merging a parent into another project (its tasks move, its sub-projects stay as they are).
#[test]
fn deleting_or_merging_a_parent_lifts_its_sub_projects() {
    let mut a = tree();
    put(
        &mut a,
        6,
        110,
        Op::TaskSet {
            task: task(1, "In Alpha", 3),
        },
    );
    put(&mut a, 7, 120, Op::ProjectDelete { id: 2 });
    assert_eq!(a.parent_of(pid(3)), None);
    assert_eq!(a.parent_of(pid(4)), None);
    assert_eq!(a.tasks_in(pid(3)).count(), 1);
    let mut b = tree();
    put(
        &mut b,
        6,
        120,
        Op::ProjectMerge {
            from: 2,
            into: 5,
            alias: false,
        },
    );
    assert_eq!((b.parent_of(pid(3)), b.parent_of(pid(4))), (None, None));
    assert!(b.project(pid(2)).is_none());
    assert_eq!(read_back(&b), canon(&b, 6));
}

fn read_back(a: &Agenda) -> String {
    let text = canon(a, 6);
    let read = read_snapshot(&text).expect("the snapshot reads");
    canon(&read.agenda, read.seq)
}

/// A card of today: no `parent` key reads as none and is written without one; with one it is the
/// project's id.
#[test]
fn a_project_row_of_today_has_no_parent_and_writes_no_key() {
    let old = r#"{"seq":3,"at":110,"op":"project.set","project":{"id":2,"title":"Work","order":1,"changed":100}}"#;
    let line = format!("{old} {:08x}", Crc32::of(old.as_bytes()));
    let record = decode_record(&line).expect("today's line decodes");
    let Op::ProjectSet { project } = &record.op else {
        panic!("a project row");
    };
    assert_eq!(project.parent, None);
    assert_eq!(encode_record(&record).unwrap(), format!("{line}\n"));
    let with = encode_record(&rec(3, 110, set(3, "Alpha", Some(2)))).unwrap();
    assert!(with.contains(r#""parent":2"#), "{with}");
}

/// The snapshot writes projects in id order, so a sub-project made before the project it was put
/// under comes first; the read sets every parent after all lines.
#[test]
fn a_snapshot_with_a_sub_project_before_its_parent_reads_back() {
    let mut a = Agenda::new();
    put(&mut a, 1, 100, set(2, "Alpha", None));
    put(&mut a, 2, 100, set(3, "Work", None));
    put(&mut a, 3, 110, set(2, "Alpha", Some(3)));
    let text = canon(&a, 3);
    assert!(text.find("Alpha").unwrap() < text.find("Work").unwrap());
    let read = read_snapshot(&text).unwrap();
    assert_eq!(read.agenda.parent_of(pid(2)), Some(pid(3)));
    assert_eq!(canon(&read.agenda, read.seq), text);
}

fn import_of(projects: Vec<ProjectRow>) -> Op {
    Op::Import {
        from: "nota-9999".to_owned(),
        same: false,
        projects: Packed::from_slice(&projects).expect("packs"),
        tags: Packed::from_slice(&[]).expect("packs"),
        tasks: Packed::from_slice(&[]).expect("packs"),
        events: Packed::from_slice(&[]).expect("packs"),
        questions: Packed::from_slice(&[]).expect("packs"),
    }
}

/// A record that brings projects (an import) may list a sub-project before its parent, or
/// put one under a project that is already there; not under a sub-project, in either place.
#[test]
fn an_import_brings_sub_projects_in_any_order_and_one_level_deep() {
    let mut a = tree();
    let op = import_of(vec![
        row(7, "Child", Some(6)),
        row(6, "Parent", None),
        row(8, "Under Work", Some(2)),
    ]);
    put(&mut a, 6, 130, op);
    assert_eq!(a.parent_of(pid(7)), Some(pid(6)));
    assert_eq!(a.parent_of(pid(8)), Some(pid(2)));
    let depth = Error::Agenda(Model::Parent);
    let mut b = tree();
    let nested = import_of(vec![row(6, "Child", Some(7)), row(7, "Middle", Some(2))]);
    assert_eq!(
        refused(&mut b, nested),
        depth,
        "a new parent that is a child"
    );
    assert_eq!(
        refused(&mut b, import_of(vec![row(6, "Deep", Some(3))])),
        depth,
        "under a sub-project that is there"
    );
    assert!(matches!(
        refused(&mut b, import_of(vec![row(6, "Lost", Some(40))])),
        Error::Agenda(Model::Missing)
    ));
}

/// The image carries the parent (schema 4); the images of schemas 2 and 3 are ignored.
#[test]
fn the_parent_is_in_the_image_and_the_older_images_are_ignored() {
    let a = tree();
    let text = canon(&a, 6);
    let tie = super::image::tie_of(&text);
    let bytes = encode(&a, 6, tie);
    let (_, loaded) = decode(&bytes, tie).unwrap();
    assert_eq!(loaded.parent_of(pid(3)), Some(pid(2)));
    assert_eq!(canon(&loaded, 6), text);
    assert_eq!(IMAGE_SCHEMA, 5, "links raised it from 4");
    for older in [2u32, 3, 4] {
        let mut stale = bytes.clone();
        stale[4..8].copy_from_slice(&older.to_le_bytes());
        assert_eq!(
            decode(&super::image::refreshed(stale), tie).unwrap_err(),
            ImageError::Unsupported,
            "schema {older}"
        );
    }
}
