// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The open copy of a memo's result, `R0000123.ORG`: pretty JSON of
//! what the agenda holds for one memo, made from the agenda alone so a lost file is rewritten.
//! It is the **organise-time record**: written once, when the memo is
//! organised, and not rewritten when an item changes; its reminder states are those of that
//! moment, the live ones are the agenda's. Pure: `nota-storage` writes the file.

use serde::Serialize;

use super::wire::{ChangeRow, EventRow, MemoRow, QuestionRow, TaskRow, UsageRow};
use crate::agenda::model::Agenda;
use crate::recording::RecordingId;

/// Never read back by the firmware; every field is there for the person who opens the file.
#[derive(Serialize)]
struct ResultFile {
    memo: u32,
    title: String,
    summary: Vec<String>,
    tags: Vec<String>,
    people: Vec<String>,
    projects: Vec<String>,
    tasks: Vec<TaskRow>,
    events: Vec<EventRow>,
    changes: Vec<ChangeRow>,
    questions: Vec<QuestionRow>,
    notes: Vec<String>,
    model: String,
    schema: u32,
    at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<UsageRow>,
}

/// The memo's result as pretty JSON with a final newline, or `None` when the agenda has no such
/// memo. Tags and projects by name; the tasks, events and changes it made as their journal rows
/// (titles, dates, ids); its open questions. Items deleted since are left out.
pub fn result_json(a: &Agenda, memo: RecordingId) -> Option<String> {
    let m = a.memo(memo)?;
    let row = MemoRow::of(a, m);
    let file = ResultFile {
        memo: row.memo,
        title: row.title,
        summary: row.summary,
        tags: a
            .ids(m.tags)
            .filter_map(|id| a.tag(id))
            .map(|t| a.text(t.name).to_owned())
            .collect(),
        people: row.people,
        projects: a
            .ids(m.projects)
            .filter_map(|id| a.project(id))
            .map(|p| a.text(p.title).to_owned())
            .collect(),
        tasks: a
            .ids(m.tasks)
            .filter_map(|id| a.task(id))
            .map(|t| TaskRow::of(a, t))
            .collect(),
        events: a
            .ids(m.events)
            .filter_map(|id| a.event(id))
            .map(|e| EventRow::of(a, e))
            .collect(),
        changes: a
            .ids(m.changes)
            .filter_map(|id| a.change(id))
            .map(|c| ChangeRow::of(a, c))
            .collect(),
        questions: a
            .questions()
            .filter(|q| q.memo == memo)
            .map(|q| QuestionRow::of(a, q))
            .collect(),
        notes: row.notes,
        model: row.model,
        schema: row.schema,
        at: row.at,
        usage: row.usage,
    };
    let mut text = serde_json::to_string_pretty(&file).ok()?;
    text.push('\n');
    Some(text)
}
