// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fake device's agenda for the device API: a real [`Agenda`] a test puts
//! in, read through the same pure functions as the firmware's (`device::api`, `device::projects`),
//! so the API's filters, order and paging are the device's own code. Without one the fake says
//! the agenda is not in memory (503).
//!
//! `FakeBackend::set_api_agenda`.

use std::sync::Mutex;

use nota_core::agenda::model::Agenda;
use nota_core::connect::Remind;
use nota_core::organise::queue::OrgQueue;
use nota_core::outlet::wire::{EventRecord, QuestionRecord, TaskRecord};
use nota_core::time::UnixSecs;
use nota_core::tz::UTC;
use nota_core::usage::Months;

use super::FakeBackend;
use crate::backend::{ApiEvents, ApiPage, ApiTasks, ProjectCard, TagChip};
use crate::device::{api, projects, Read};

/// The agenda a test put in and the time its reads use.
#[derive(Debug, Default)]
pub(super) struct ApiFake {
    world: Mutex<Option<(Agenda, Option<UnixSecs>)>>,
    /// The usage months `STATS.JSN` would hold.
    pub(super) usage: Mutex<Months>,
}

impl ApiFake {
    pub(super) fn read<T>(&self, read: impl FnOnce(&Read<'_>) -> T) -> Option<T> {
        let world = self.world.lock().unwrap_or_else(|e| e.into_inner());
        let (agenda, now) = world.as_ref()?;
        let org = OrgQueue::new();
        Some(read(&Read {
            agenda,
            org: &org,
            rule: &UTC,
            now: *now,
            answers: &[],
            remind: Remind::OFF,
        }))
    }
}

impl ApiFake {
    /// The agenda itself and the time, for a read that needs more than the device's `Read`.
    pub(super) fn read_agenda<T>(
        &self,
        read: impl FnOnce(&Agenda, Option<UnixSecs>) -> T,
    ) -> Option<T> {
        let world = self.world.lock().unwrap_or_else(|e| e.into_inner());
        let (agenda, now) = world.as_ref()?;
        Some(read(agenda, *now))
    }
}

impl FakeBackend {
    /// The agenda the API reads (a zone of UTC); `None` takes it away again.
    pub fn set_api_agenda(&self, agenda: Option<Agenda>, now: Option<UnixSecs>) {
        *self.api.world.lock().unwrap_or_else(|e| e.into_inner()) = agenda.map(|a| (a, now));
    }

    pub(super) fn api_tasks_page(&self, query: &ApiTasks) -> Option<ApiPage<TaskRecord>> {
        self.api.read(|r| api::tasks(r, query))
    }

    pub(super) fn api_events_page(&self, query: &ApiEvents) -> Option<ApiPage<EventRecord>> {
        self.api.read(|r| api::events(r, query))
    }

    pub(super) fn api_questions_list(&self) -> Option<Vec<QuestionRecord>> {
        self.api.read(api::questions)
    }

    pub(super) fn api_projects_list(&self) -> Option<Vec<ProjectCard>> {
        self.api.read(projects::cards)
    }

    pub(super) fn api_tags_list(&self) -> Option<Vec<TagChip>> {
        self.api.read(projects::chips)
    }
}
