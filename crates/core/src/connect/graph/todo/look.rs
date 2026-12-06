// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Looking for what a create may already have made. To Do does not know the same create twice (a task made twice is two
//! tasks, a list made twice two lists), so a create whose outcome is unknown (the connection broke, the answer was a `5xx` or
//! could not be read) and a move (which makes its copy before it removes the original, in a session that may be cut between)
//! first look: a task of the list that carries the marker as the `externalId` of a linked resource, or a list with the
//! name. What is found is the create's answer; only when nothing is found is the create sent (again).
//!
//! The look reads the list in pages of `K_CONN_PAGE`, at most [`PAGES_MAX`]; a list longer than that is not looked through
//! to its end and the create goes out (the cost of a list with more than a thousand tasks).

use serde::Deserialize;

use super::super::wire::{segment, Api, Page, Text};
use super::task::{self, RawTask};
use crate::connect::conv::{RemoteRef, Request, RequestError};
use crate::params::K_CONN_PAGE;

/// Pages looked through at most.
const PAGES_MAX: usize = 20;

/// What is looked for.
pub(super) enum Target {
    /// A task of `list` linked to `marker`.
    Task { list: String, marker: String },
    /// A list named `name`.
    List { name: String },
}

/// What a page of the look says.
pub(super) enum Seen {
    Found(RemoteRef),
    /// Not on this page; the next page.
    Next(Request),
    /// Not found, and nothing more to look at.
    Nothing,
}

pub(super) struct Look {
    target: Target,
    pages: usize,
}

#[derive(Deserialize)]
struct RawList<'a> {
    #[serde(borrow, default)]
    id: Text<'a>,
    #[serde(rename = "displayName", borrow, default)]
    name: Text<'a>,
}

impl Look {
    pub fn new(target: Target) -> Look {
        Look { target, pages: 0 }
    }

    /// The request that starts the look.
    pub fn first(&self, api: &Api) -> Result<Request, RequestError> {
        match &self.target {
            Target::Task { list, .. } => api.get(&format!(
                "/todo/lists/{}/tasks?$expand=linkedResources&$top={K_CONN_PAGE}",
                segment(list)
            )),
            Target::List { .. } => api.get("/todo/lists"),
        }
    }

    /// One page of the look; `Err` when the answer is not a page.
    pub fn page(&mut self, api: &Api, body: &[u8]) -> Result<Seen, ()> {
        self.pages += 1;
        let next = match &self.target {
            Target::Task { list, marker } => {
                let page = serde_json::from_slice::<Page<'_, RawTask<'_>>>(body).map_err(drop)?;
                let found = page
                    .value
                    .iter()
                    .filter(|raw| raw.has_marker(marker))
                    .find_map(|raw| task::link_of(raw, list));
                if let Some(link) = found {
                    return Ok(Seen::Found(link));
                }
                page.next.map(|n| n.as_str().to_owned())
            }
            Target::List { name } => {
                let page = serde_json::from_slice::<Page<'_, RawList<'_>>>(body).map_err(drop)?;
                let found = page.value.iter().find(|raw| {
                    raw.name.as_str().trim() == name.trim() && !raw.id.as_str().is_empty()
                });
                if let Some(raw) = found {
                    return Ok(Seen::Found(RemoteRef::new(raw.id.as_str(), "1")));
                }
                page.next.map(|n| n.as_str().to_owned())
            }
        };
        match next {
            Some(link) if self.pages < PAGES_MAX => api.link(&link).map(Seen::Next).map_err(drop),
            _ => Ok(Seen::Nothing),
        }
    }
}
