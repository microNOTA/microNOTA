// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the device API asks of the device: the
//! queries of the agenda's lists and the page of records that answers one. The records are
//! `outlet::wire`'s, so the API shows the shapes the events carry.
//!
//! The words in a query are the caller's own filter text: `Debug` prints the type and the counts,
//! never the names.
//!
//! `WebBackend::{api_tasks, api_events, api_questions, api_projects, api_tags}`; `None` is 503.

use std::fmt;

use nota_core::date::CivilDate;
use nota_core::outlet::wire::RefusalClass;
use nota_core::params::P_API_PAGE;

/// Which tasks `GET /api/v1/tasks?state=` lists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TaskState {
    /// Not done (the default).
    #[default]
    Open,
    Done,
    All,
}

/// `GET /api/v1/tasks`: the tasks in their numbers' order, `P_API_PAGE` to a page.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiTasks {
    pub state: TaskState,
    /// A project name, matched by `normalise::key`.
    pub project: Option<String>,
    pub tag: Option<String>,
    /// From 1.
    pub page: usize,
}

impl Default for ApiTasks {
    fn default() -> Self {
        ApiTasks {
            state: TaskState::default(),
            project: None,
            tag: None,
            page: 1,
        }
    }
}

impl fmt::Debug for ApiTasks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiTasks")
            .field("state", &self.state)
            .field("page", &self.page)
            .finish_non_exhaustive()
    }
}

/// `GET /api/v1/events`: the events on the days `from..=to` (an open bound takes all), by the day
/// and time they begin, undated ones last, `P_API_PAGE` to a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiEvents {
    pub from: Option<CivilDate>,
    pub to: Option<CivilDate>,
    /// From 1.
    pub page: usize,
}

impl Default for ApiEvents {
    fn default() -> Self {
        ApiEvents {
            from: None,
            to: None,
            page: 1,
        }
    }
}

/// One page of a list and the number of the next, `None` on the last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiPage<T> {
    pub items: Vec<T>,
    pub next: Option<usize>,
}

impl<T> ApiPage<T> {
    /// The page `page` (from 1) of `all`, `P_API_PAGE` to a page; the items before and after it
    /// are not built (`make` is called for the page's own only).
    pub fn of<I>(all: &[I], page: usize, mut make: impl FnMut(&I) -> Option<T>) -> ApiPage<T> {
        let start = page.saturating_sub(1).saturating_mul(P_API_PAGE);
        let end = start.saturating_add(P_API_PAGE).min(all.len());
        let items = all
            .get(start..end)
            .unwrap_or_default()
            .iter()
            .filter_map(&mut make)
            .collect();
        ApiPage {
            items,
            next: (end < all.len()).then(|| page.saturating_add(1)),
        }
    }

    pub fn empty() -> ApiPage<T> {
        ApiPage {
            items: Vec::new(),
            next: None,
        }
    }
}

/// What a write of a task or an event came to (`WebBackend::api_write_item`).
#[derive(Clone, PartialEq, Eq)]
pub enum ApiWrite {
    /// Done: the item's record as JSON, `None` after a delete.
    Done(Option<Vec<u8>>),
    /// The item changed since the caller read it: nothing changed, and this is the item now.
    Stale(Vec<u8>),
    /// The command or the device's rules refused it.
    Refused(RefusalClass),
    /// The agenda is not in memory, the card refused or nobody answered.
    Unavailable,
}

impl fmt::Debug for ApiWrite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiWrite::Done(_) => f.write_str("Done"),
            ApiWrite::Stale(_) => f.write_str("Stale"),
            ApiWrite::Refused(class) => write!(f, "Refused({class:?})"),
            ApiWrite::Unavailable => f.write_str("Unavailable"),
        }
    }
}
