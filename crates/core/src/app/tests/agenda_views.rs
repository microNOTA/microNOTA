// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the agenda adds to the views the application builds: the glyph that counts a memo once,
//! the memo list's titles and marks, the detail's failure reason and Home's numbers.

use super::org::{loaded, org_entry, UTC_NOW};
use super::tx::{on, queued_entry};
use super::*;
use crate::agenda::model::{Agenda, MemoRecord, ProjectId, Source, Task, TaskBody};
use crate::organise::answer::OrgReason;
use crate::organise::queue::{Entry as OrgEntry, StateFile as OrgFile};
use crate::transcribe::queue::Entry;
use crate::transcribe::session::GlyphState;
use crate::transcribe::state::StateFile;
use crate::view::{Mark, Preview, ViewModel};

fn done_entry(n: u32) -> Entry {
    Entry {
        id: id(n),
        state_file: StateFile::Absent,
        has_transcript: true,
    }
}

fn org_failed(n: u32, reason: OrgReason) -> OrgEntry {
    OrgEntry {
        id: id(n),
        file: OrgFile::Failed(reason),
        has_transcript: true,
    }
}

fn org_committed(n: u32) -> OrgEntry {
    OrgEntry {
        id: id(n),
        file: OrgFile::Absent,
        has_transcript: true,
    }
}

/// A device on Home with memos 3, 2, 1 listed and the card's transcription and organising states
/// as given; the agenda is asked for but not here yet (the organise states count from its load).
fn rig(tx: Vec<Entry>, org: Vec<OrgEntry>) -> Rig {
    let mut rig = Rig::new(boot());
    rig.app.set_transcription(on());
    rig.app.set_utc(Some(UnixSecs::new(UTC_NOW)));
    rig.start(0);
    rig.store(400, StoreEvent::TxStates(tx));
    rig.store(410, StoreEvent::OrgStates(org));
    rig.load(500, 3);
    rig
}

/// The memo `n` with a result of `tasks` tasks (and a title) in an agenda.
fn agenda_with(n: u32, title: &str, tasks: u32) -> Agenda {
    let mut agenda = Agenda::new();
    let rec = id(n);
    let ids: Vec<_> = (0..tasks)
        .map(|k| {
            let text = agenda.add_text(&format!("Task {k}")).unwrap();
            let body = TaskBody::new(text, ProjectId::INBOX);
            agenda
                .add_task(|tid| Task::new(tid, body, Source::Memo(rec), UnixSecs::new(1)))
                .unwrap()
        })
        .collect();
    let record = MemoRecord {
        memo: rec,
        title: agenda.add_text(title).unwrap(),
        summary: agenda.add_texts(&["A point"]).unwrap(),
        tags: Default::default(),
        people: Default::default(),
        projects: Default::default(),
        tasks: agenda.add_ids(&ids).unwrap(),
        events: Default::default(),
        changes: Default::default(),
        notes: Default::default(),
        model: agenda.intern_model("m").unwrap(),
        schema: 1,
        at: UnixSecs::new(1),
        usage: None,
    };
    agenda.add_memo(record).unwrap();
    agenda
}

fn memos(rig: &Rig) -> crate::view::MemosView {
    rig.app.memos_view()
}

fn glyph(rig: &Rig) -> crate::transcribe::session::Glyph {
    rig.view().glyph().expect("Home has a header")
}

// --- the glyph ------------------------------------------------------------------

/// A memo that waits for transcription and for organising at once is one memo; a memo that waits
/// only for organising is another; a waiting question lights nothing.
#[test]
fn the_glyph_counts_a_memo_once_for_transcribing_and_organising() {
    let mut rig_one = rig(vec![queued_entry(3)], vec![org_entry(3)]);
    rig_one.store(4_000, loaded(Agenda::new()));
    assert_eq!(glyph(&rig_one).count, 1, "memo 3 waits for both: one");
    assert_ne!(glyph(&rig_one).state, GlyphState::Absent);
    let mut rig_two = rig(vec![queued_entry(3)], vec![org_entry(2)]);
    rig_two.store(4_000, loaded(Agenda::new()));
    assert_eq!(glyph(&rig_two).count, 2, "two memos, each once");
    let mut only_org = rig(vec![], vec![org_entry(2), org_entry(1)]);
    only_org.store(4_000, loaded(Agenda::new()));
    assert_eq!(
        glyph(&only_org).count,
        2,
        "a memo waiting only for organising counts once"
    );
    assert_ne!(
        glyph(&only_org).state,
        GlyphState::Absent,
        "waiting for organising alone lights the glyph"
    );
}

#[test]
fn a_failed_organising_and_a_finished_memo_do_not_count() {
    let mut failed = rig(
        vec![done_entry(3)],
        vec![org_failed(2, OrgReason::BadAnswer), org_committed(1)],
    );
    failed.store(4_000, loaded(agenda_with(1, "Done", 0)));
    assert_eq!(glyph(&failed).state, GlyphState::Absent);
}

// --- the memo list --------------------------------------------------------------

#[test]
fn a_row_shows_the_generated_title_once_the_agenda_is_loaded_and_memo_048_before() {
    let mut rig = rig(vec![done_entry(2)], vec![org_committed(2)]);
    assert_eq!(
        memos(&rig).rows[1].title,
        "Memo 002",
        "no result is known yet"
    );
    rig.store(4_000, loaded(agenda_with(2, "Dentist and lunch", 1)));
    let rows = memos(&rig).rows;
    assert_eq!(rows[1].title, "Dentist and lunch");
    assert_eq!(
        rows[0].title, "Memo 003",
        "a memo without a result keeps its number"
    );
}

#[test]
fn a_row_cuts_a_title_longer_than_the_limit_at_a_word() {
    let mut rig = rig(vec![done_entry(2)], vec![org_committed(2)]);
    let title = "Verarbeitungsstatus auf der Weboberfläche anzeigen";
    rig.store(4_000, loaded(agenda_with(2, title, 1)));
    assert_eq!(
        memos(&rig).rows[1].title,
        "Verarbeitungsstatus auf der\u{2026}"
    );
}

#[test]
fn a_result_without_a_title_keeps_the_number_in_the_row() {
    let mut rig = rig(vec![done_entry(2)], vec![org_committed(2)]);
    rig.store(4_000, loaded(agenda_with(2, "", 1)));
    assert_eq!(memos(&rig).rows[1].title, "Memo 002");
}

#[test]
fn the_square_is_hatched_for_organising_and_failed_for_an_organising_failure() {
    let mut rig = rig(
        vec![done_entry(3), done_entry(2), done_entry(1)],
        vec![
            org_entry(3),
            org_failed(2, OrgReason::Refused),
            org_committed(1),
        ],
    );
    rig.store(4_000, loaded(agenda_with(1, "Done one", 0)));
    let marks: Vec<_> = memos(&rig).rows.iter().map(|r| r.mark).collect();
    assert_eq!(marks, [Mark::Pending, Mark::Failed, Mark::None]);
}

#[test]
fn the_list_is_drawn_again_when_a_title_arrives() {
    let mut rig = rig(vec![done_entry(2)], vec![org_committed(2)]);
    rig.long(Button::B, 1_000);
    rig.long(Button::B, 2_000);
    assert_eq!(rig.app.screen(), Screen::Memos);
    let fx = rig.store(4_000, loaded(agenda_with(2, "Dentist", 0)));
    assert!(Rig::renders(&fx) > 0, "the title is a change on show");
}

// --- the memo detail says why the organising failed ----------------------------------

#[test]
fn the_detail_says_why_the_organising_failed_and_only_then() {
    let mut rig = rig(
        vec![done_entry(3), done_entry(2), done_entry(1)],
        vec![
            org_entry(3),
            org_failed(2, OrgReason::AgendaFull),
            org_committed(1),
        ],
    );
    rig.store(4_000, loaded(agenda_with(1, "One", 2)));
    assert_eq!(
        rig.app.tx_preview_of(id(2)),
        Preview::OrganiseFailed(OrgReason::AgendaFull)
    );
    for n in [3, 1] {
        assert!(
            matches!(rig.app.tx_preview_of(id(n)), Preview::State(_)),
            "memo {n}: queued or organised says nothing of a failure"
        );
    }
}

// --- Home and Standby, from the index and the agenda ----------------------------

#[test]
fn home_shows_numbers_only_once_the_agenda_or_the_index_is_here() {
    let mut rig = rig(vec![], vec![]);
    let ViewModel::Home(before) = rig.view() else {
        panic!("Home")
    };
    assert_eq!(before.stats, None, "nothing is known: no hatched sample");
    rig.store(4_000, loaded(agenda_with(1, "x", 2)));
    let ViewModel::Home(after) = rig.view() else {
        panic!("Home")
    };
    let stats = after.stats.expect("the agenda is here");
    assert_eq!((stats.tasks, stats.events), (0, 0));
}
