// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The defaults of the agenda methods: a device that does not know the agenda.

use nota_core::agenda::model::{ChangeId, TagId};

use super::*;
use crate::fake::FakeBackend;

/// A device that implements only what the page's first routes require: everything else is the
/// default.
struct Bare(FakeBackend);

impl WebBackend for Bare {
    fn list(&self, offset: usize, count: usize) -> Result<ListPage, BackendError> {
        self.0.list(offset, count)
    }
    fn open(&self, id: RecordingId) -> Result<RecordingBody, OpenError> {
        self.0.open(id)
    }
    fn delete(&self, id: RecordingId) -> WebReply {
        self.0.delete(id)
    }
    fn status(&self) -> Status {
        self.0.status()
    }
    fn settings(&self) -> SettingsView {
        self.0.settings()
    }
    fn change(&self, change: SettingsChange) -> WebReply {
        self.0.change(change)
    }
    fn set_clock(&self, utc: UnixSecs) -> WebReply {
        self.0.set_clock(utc)
    }
    fn join_progress(&self) -> JoinProgress {
        self.0.join_progress()
    }
}

fn id(n: u32) -> RecordingId {
    RecordingId::new(n).expect("id")
}

#[test]
fn a_device_without_the_agenda_knows_no_result_no_tag_and_no_change() {
    let bare = Bare(FakeBackend::new(3));
    let none = MemoFilter::default();
    assert!(none.is_empty());
    assert_eq!(bare.list_filtered(&none, 0, 50).expect("list").total, 3);
    let tag = MemoFilter {
        tag: Some("home".to_string()),
        ..MemoFilter::default()
    };
    let list = bare.list_filtered(&tag, 0, 50).expect("list");
    assert_eq!((list.total, list.rows.len()), (0, 0));
    bare.0.set_card(false);
    assert_eq!(
        bare.list_filtered(&tag, 0, 50).unwrap_err(),
        BackendError::NoCard
    );
    bare.0.set_card(true);
    assert_eq!(
        bare.row_orgs(&[id(1), id(2)]),
        vec![RowOrg::not_organised(); 2]
    );
    assert_eq!(bare.memo_result(id(1)), Ok(MemoOrg::not_organised()));
    assert_eq!(bare.memo_result(id(9)).unwrap_err(), OpenError::NotFound);
    assert_eq!(bare.org_status(), OrgStatus::off());
    assert_eq!(bare.process_again(id(1)), WebReply::Failed);
    assert_eq!(bare.organise_all(3), WebReply::Failed);
    let change = ChangeId::new(1).expect("change");
    assert_eq!(bare.undo(change, true), WebReply::Failed);
}

#[test]
fn a_device_without_the_agenda_has_no_project_no_tag_and_takes_no_edit() {
    let bare = Bare(FakeBackend::new(3));
    let project = ProjectId::INBOX;
    let tag = TagId::new(1).expect("tag");
    let seen = UnixSecs::new(1);
    assert!(bare.projects().is_empty() && bare.project(project).is_none());
    assert!(bare.tags().is_empty() && bare.tag("home").is_none());
    for edit in [
        ProjectEdit::New {
            title: "a".to_string(),
            description: String::new(),
        },
        ProjectEdit::Archive {
            id: project,
            seen,
            archived: true,
        },
        ProjectEdit::Delete { id: project, seen },
    ] {
        assert_eq!(bare.edit_project(edit), EditOutcome::Failed);
    }
    assert_eq!(
        bare.edit_tag(TagEdit::Delete { id: tag, seen }),
        EditOutcome::Failed
    );
}

/// A device that implements only `edit` (as the firmware does) and keeps what it got.
struct EditOnly(FakeBackend, std::sync::Mutex<Vec<Edit>>);

impl WebBackend for EditOnly {
    fn list(&self, offset: usize, count: usize) -> Result<ListPage, BackendError> {
        self.0.list(offset, count)
    }
    fn open(&self, id: RecordingId) -> Result<RecordingBody, OpenError> {
        self.0.open(id)
    }
    fn delete(&self, id: RecordingId) -> WebReply {
        self.0.delete(id)
    }
    fn status(&self) -> Status {
        self.0.status()
    }
    fn settings(&self) -> SettingsView {
        self.0.settings()
    }
    fn change(&self, change: SettingsChange) -> WebReply {
        self.0.change(change)
    }
    fn set_clock(&self, utc: UnixSecs) -> WebReply {
        self.0.set_clock(utc)
    }
    fn join_progress(&self) -> JoinProgress {
        self.0.join_progress()
    }
    fn edit(&self, edit: Edit) -> EditOutcome {
        self.1.lock().expect("lock").push(edit);
        EditOutcome::Saved
    }
}

#[test]
fn a_device_that_takes_edits_takes_series_through_them_not_as_a_failure() {
    use nota_core::agenda::model::TaskId;
    use nota_core::agenda::series::Rule;
    use nota_core::date::CivilDate;

    let device = EditOnly(FakeBackend::new(0), Default::default());
    let form = || TaskForm {
        title: "Water".to_string(),
        description: String::new(),
        project: 1,
        tags: Vec::new(),
        priority: 0,
        due_date: Some("2026-10-27".to_string()),
        due_time: None,
        reminders: Vec::new(),
        done: false,
    };
    let series = SeriesRule {
        rule: Rule::Days(7),
        until: CivilDate::parse("2026-12-01").expect("date"),
    };
    let (id, seen) = (TaskId::new(4).expect("task"), UnixSecs::new(9));
    assert_eq!(device.new_series(form(), series), EditOutcome::Saved);
    assert_eq!(
        device.change_series(id, seen, form(), series),
        EditOutcome::Saved
    );
    let got = device.1.lock().expect("lock");
    assert!(matches!(
        &got[..],
        [
            Edit::NewSeries { series: first, .. },
            Edit::ChangeSeries { id: changed, seen: stamp, series: second, .. },
        ] if *first == series && *second == series && *changed == id && *stamp == seen
    ));
}
